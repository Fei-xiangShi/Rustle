use rodio::Source;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, RwLock};

use super::analyzer::{AnalyzingSource, AudioAnalysisData};
use super::equalizer::{Equalizer, EqualizerParams};
use super::fade::{FadeControl, FadeEnvelope};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransitionPhase {
    #[default]
    Idle,
    Scheduled,
    Switching,
    Crossfade,
    Automix,
    Releasing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EffectSnapshot {
    pub phase: TransitionPhase,
    pub fallback: Option<super::automix::TransitionFallback>,
    pub pausing: bool,
    pub normalizing: bool,
    pub gain_db: f32,
    pub track_gain_db: f32,
    pub rate: Option<f32>,
    pub bass_swap: bool,
    pub revision: u32,
    pub automix_enabled: bool,
}

pub(crate) struct MasterBus {
    paused: Arc<AtomicBool>,
    pub mixer: rodio::mixer::Mixer,
    pub transport: FadeControl,
    pub volume: FadeControl,
    pub analysis: AudioAnalysisData,
}

impl MasterBus {
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    pub fn seek_sink(
        &self,
        sink: &rodio::Player,
        position: std::time::Duration,
    ) -> Result<(), rodio::source::SeekError> {
        let restore = self.paused.swap(false, Ordering::AcqRel);
        let result = sink.try_seek(position);
        self.set_paused(restore);
        result
    }
}

struct MasterOutput<S> {
    source: S,
    paused: Arc<AtomicBool>,
    channels: u32,
    remaining: u32,
    silent_samples: u32,
    drain_samples: u32,
    draining: bool,
    sleeping: bool,
}

impl<S: Source> Iterator for MasterOutput<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        if self.remaining == 0 {
            self.draining = self.paused.load(Ordering::Acquire);
            if !self.draining {
                self.silent_samples = 0;
            }
            self.sleeping = self.silent_samples >= self.drain_samples;
            self.remaining = if self.sleeping {
                self.channels
            } else {
                self.channels * 64
            };
        }
        self.remaining -= 1;
        if self.sleeping {
            return Some(0.0);
        }
        let sample = self.source.next()?;
        if self.draining {
            if sample == 0.0 {
                self.silent_samples += 1;
            } else {
                self.silent_samples = 0;
            }
        }
        Some(sample)
    }
}

impl<S: Source> Source for MasterOutput<S> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        self.source.channels()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.source.sample_rate()
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

struct ContinuousMixer(rodio::mixer::MixerSource);

impl Iterator for ContinuousMixer {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        Some(self.0.next().unwrap_or(0.0))
    }
}

impl Source for ContinuousMixer {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.0.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.0.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

struct AudioProcessingChainShared {
    normalize: AtomicBool,
    automix_revision: AtomicU32,
    snapshot: RwLock<EffectSnapshot>,
    preamp_linear_bits: Arc<AtomicU32>,
    eq_params: EqualizerParams,
    analysis_enabled: AtomicBool,
    analysis_decay_bits: AtomicU32,
    active_analysis: RwLock<AudioAnalysisData>,
    idle_analysis: AudioAnalysisData,
}

#[derive(Clone)]
pub struct AudioProcessingChain {
    shared: Arc<AudioProcessingChainShared>,
}

#[derive(Clone)]
pub struct PlaybackProcessingRuntime {
    fade_control: FadeControl,
    automix_gain_bits: Arc<AtomicU32>,
    bass_control: BassAutomationControl,
    natural_end: Arc<AtomicBool>,
    normalized_automix_gain_bits: Arc<AtomicU32>,
    starvation: super::streaming::StarvationStats,
}

#[derive(Clone)]
struct BassAutomationControl {
    target_bits: Arc<AtomicU32>,
    delay_ms: Arc<AtomicU32>,
    duration_ms: Arc<AtomicU32>,
    generation: Arc<AtomicU32>,
}

impl AudioProcessingChain {
    /// Create a new audio processing chain
    pub fn new() -> Self {
        let idle_analysis = AudioAnalysisData::new();
        idle_analysis.set_enabled(false);

        Self {
            shared: Arc::new(AudioProcessingChainShared {
                normalize: AtomicBool::new(false),
                automix_revision: AtomicU32::new(0),
                snapshot: RwLock::new(EffectSnapshot::default()),
                preamp_linear_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
                eq_params: EqualizerParams::new(),
                analysis_enabled: AtomicBool::new(false),
                analysis_decay_bits: AtomicU32::new(0.85_f32.to_bits()),
                active_analysis: RwLock::new(idle_analysis.clone()),
                idle_analysis,
            }),
        }
    }

    // Preamp controls
    // ========================================================================

    /// Set preamp gain in dB (-12 to +12)
    pub fn set_preamp(&self, db: f32) {
        let db = db.clamp(-12.0, 12.0);
        let linear = if db.abs() < 0.01 {
            1.0
        } else {
            10.0_f32.powf(db / 20.0)
        };
        self.shared
            .preamp_linear_bits
            .store(linear.to_bits(), Ordering::Release);
    }

    // ========================================================================
    // Equalizer controls
    // ========================================================================

    /// Enable or disable the equalizer
    pub fn set_equalizer_enabled(&self, enabled: bool) {
        self.shared.eq_params.set_enabled(enabled);
    }

    /// Set all 10 band gains at once (in dB, typically -12 to +12)
    pub fn set_equalizer_gains(&self, gains: [f32; 10]) {
        self.shared.eq_params.set_gains(gains);
    }

    // ========================================================================
    // Analysis data access
    // ========================================================================

    /// Get audio analysis data for visualization
    pub fn analysis(&self) -> AudioAnalysisData {
        self.shared
            .active_analysis
            .read()
            .map(|analysis| analysis.clone())
            .unwrap_or_else(|_| self.shared.idle_analysis.clone())
    }

    pub fn set_analysis_enabled(&self, enabled: bool) {
        self.shared
            .analysis_enabled
            .store(enabled, Ordering::Release);
        self.analysis().set_enabled(enabled);
    }

    pub fn set_analysis_decay(&self, decay: f32) {
        let decay = decay.clamp(0.0, 0.99);
        self.shared
            .analysis_decay_bits
            .store(decay.to_bits(), Ordering::Release);
        self.analysis().set_decay(decay);
    }

    /// Force EQ coefficients refresh
    /// This marks the EQ parameters as dirty, forcing a recalculation
    /// on the next audio sample. Useful when switching tracks to ensure
    /// the audio processing chain is properly initialized.
    pub fn refresh_eq_coefficients(&self) {
        self.shared.eq_params.mark_dirty();
    }

    // ========================================================================
    // Chain configuration
    // ========================================================================

    // ========================================================================
    // Runtime lifecycle
    // ========================================================================

    pub fn create_runtime(&self) -> PlaybackProcessingRuntime {
        PlaybackProcessingRuntime::new()
    }

    pub fn set_normalization(&self, enabled: bool) {
        self.shared.normalize.store(enabled, Ordering::Release);
    }

    pub fn normalization_enabled(&self) -> bool {
        self.shared.normalize.load(Ordering::Acquire)
    }

    pub fn set_automix(&self, enabled: bool) {
        let mut revision = self.automix_revision();
        while (revision & 1 != 0) != enabled {
            match self.shared.automix_revision.compare_exchange_weak(
                revision,
                revision.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(current) => revision = current,
            }
        }
    }

    pub fn automix_revision(&self) -> u32 {
        self.shared.automix_revision.load(Ordering::Acquire)
    }

    pub fn effects(&self) -> EffectSnapshot {
        self.shared
            .snapshot
            .read()
            .map(|value| *value)
            .unwrap_or_default()
    }

    pub(crate) fn publish(&self, snapshot: EffectSnapshot) {
        if let Ok(mut value) = self.shared.snapshot.write() {
            *value = snapshot;
        }
    }

    pub(crate) fn master(
        &self,
        channels: rodio::ChannelCount,
        rate: rodio::SampleRate,
    ) -> (MasterBus, impl Source<Item = f32> + Send + use<>) {
        let (mixer, mixed) = rodio::mixer::mixer(channels, rate);
        let bus = MasterBus {
            paused: Arc::new(AtomicBool::new(false)),
            mixer,
            transport: FadeControl::new(1.0),
            volume: FadeControl::new(1.0),
            analysis: AudioAnalysisData::new(),
        };
        bus.analysis.set_enabled(false);
        let preamp = GainSource::new(ContinuousMixer(mixed), Gain::Preamp(self.shared.clone()));
        let eq = Equalizer::new(preamp, self.shared.eq_params.clone());
        let transport = FadeEnvelope::new(eq, bus.transport.clone());
        let volume = FadeEnvelope::new(transport, bus.volume.clone());
        let output = AnalyzingSource::new(SoftClipSource::new(volume), bus.analysis.clone());
        let channels = u32::from(channels.get());
        let output = MasterOutput {
            source: output,
            paused: bus.paused.clone(),
            channels,
            remaining: 0,
            silent_samples: 0,
            drain_samples: (rate.get() / 4).max(1).saturating_mul(channels),
            draining: false,
            sleeping: false,
        };
        (bus, output)
    }

    pub(crate) fn activate_master(&self, bus: Option<&MasterBus>) {
        let analysis = if let Some(bus) = bus {
            bus.analysis.set_decay(self.analysis_decay());
            bus.analysis.reset();
            bus.analysis.set_enabled(self.analysis_enabled());
            bus.analysis.clone()
        } else {
            self.shared.idle_analysis.reset();
            self.shared.idle_analysis.set_enabled(false);
            self.shared.idle_analysis.clone()
        };

        if let Ok(mut active_analysis) = self.shared.active_analysis.write() {
            *active_analysis = analysis;
        }
    }

    fn analysis_enabled(&self) -> bool {
        self.shared.analysis_enabled.load(Ordering::Acquire)
    }

    fn analysis_decay(&self) -> f32 {
        f32::from_bits(self.shared.analysis_decay_bits.load(Ordering::Acquire))
    }

    // ========================================================================
    // Source processing
    // ========================================================================

    /// Apply the processing chain to an audio source using the provided
    /// per-playback runtime state.
    pub fn apply<S>(
        &self,
        source: S,
        track_gain: f32,
        runtime: PlaybackProcessingRuntime,
    ) -> ProcessedSource<S>
    where
        S: Source<Item = f32>,
    {
        ProcessedSource::new(source, self.shared.clone(), runtime, track_gain)
    }
}

impl Default for AudioProcessingChain {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybackProcessingRuntime {
    fn new() -> Self {
        Self {
            normalized_automix_gain_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            fade_control: FadeControl::new(1.0),
            automix_gain_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            bass_control: BassAutomationControl::new(1.0),
            natural_end: Arc::new(AtomicBool::new(false)),
            starvation: super::streaming::StarvationStats::default(),
        }
    }

    pub(crate) fn starvation_stats(&self) -> super::streaming::StarvationStats {
        self.starvation.clone()
    }

    /// The streaming decoder gate is currently emitting silence because the
    /// retained window ran dry.
    pub(crate) fn starvation_engaged(&self) -> bool {
        self.starvation.is_engaged()
    }

    pub(crate) fn clear_starvation_engaged(&self) {
        self.starvation.clear_engaged();
    }

    /// Silence inserted by the decoder gate, excluded from playback position.
    pub(crate) fn starvation_gated_duration(&self) -> std::time::Duration {
        self.starvation.gated_duration()
    }

    pub fn fade_to(&self, volume: f32, duration: std::time::Duration) {
        self.fade_control.fade_to(volume, duration);
    }

    pub(crate) fn crossfade_to(&self, volume: f32, duration: std::time::Duration) {
        self.fade_control.fade_to_equal_power(volume, duration);
    }

    pub(crate) fn crossfade_from_to(&self, from: f32, volume: f32, duration: std::time::Duration) {
        self.fade_control
            .fade_from_to_equal_power(from, volume, duration);
    }

    pub fn set_fade_volume(&self, volume: f32) {
        self.fade_control.set_volume(volume);
    }

    pub(crate) fn fade_complete(&self) -> bool {
        self.fade_control.is_complete()
    }

    pub(crate) fn set_automix_gains(&self, gains: [f32; 2]) {
        for (bits, db) in [&self.automix_gain_bits, &self.normalized_automix_gain_bits]
            .into_iter()
            .zip(gains)
        {
            let db = if db.is_finite() {
                db.clamp(-9.0, 9.0)
            } else {
                0.0
            };
            bits.store(10.0_f32.powf(db / 20.0).to_bits(), Ordering::Release);
        }
    }

    pub(crate) fn automix_gain_db(&self, normalized: bool) -> f32 {
        let bits = if normalized {
            &self.normalized_automix_gain_bits
        } else {
            &self.automix_gain_bits
        };
        20.0 * f32::from_bits(bits.load(Ordering::Acquire)).log10()
    }

    pub(crate) fn set_bass_mix(&self, mix: f32) {
        self.bass_control.set(mix, std::time::Duration::ZERO);
    }

    pub(crate) fn automate_bass_mix(&self, mix: f32, duration: std::time::Duration) {
        self.bass_control.set(mix, duration);
    }

    pub(crate) fn automate_bass_mix_after(
        &self,
        mix: f32,
        delay: std::time::Duration,
        duration: std::time::Duration,
    ) {
        self.bass_control.set_after(mix, delay, duration);
    }

    pub(crate) fn reset_automix(&self) {
        self.set_automix_gains([0.0; 2]);
        self.reset_automix_transition();
    }

    /// Clear transition-only Bass Swap state while retaining the per-track
    /// Automix loudness anchor.
    pub(crate) fn reset_automix_transition(&self) {
        self.set_bass_mix(1.0);
    }

    pub(crate) fn natural_end_reached(&self) -> bool {
        self.natural_end.load(Ordering::Acquire)
    }

    pub(crate) fn reset_natural_end(&self) {
        self.natural_end.store(false, Ordering::Release);
    }
}

impl BassAutomationControl {
    fn new(initial: f32) -> Self {
        Self {
            target_bits: Arc::new(AtomicU32::new(initial.clamp(0.0, 1.0).to_bits())),
            delay_ms: Arc::new(AtomicU32::new(0)),
            duration_ms: Arc::new(AtomicU32::new(0)),
            generation: Arc::new(AtomicU32::new(0)),
        }
    }

    fn set(&self, target: f32, duration: std::time::Duration) {
        self.set_after(target, std::time::Duration::ZERO, duration);
    }

    fn set_after(&self, target: f32, delay: std::time::Duration, duration: std::time::Duration) {
        self.target_bits
            .store(target.clamp(0.0, 1.0).to_bits(), Ordering::Release);
        self.delay_ms.store(
            delay.as_millis().min(u128::from(u32::MAX)) as u32,
            Ordering::Release,
        );
        self.duration_ms.store(
            duration.as_millis().min(u128::from(u32::MAX)) as u32,
            Ordering::Release,
        );
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

type ProcessingPipeline<S> = CompletionSource<FadeEnvelope<BassSwapSource<GainSource<S>>>>;

pub struct ProcessedSource<S>
where
    S: Source<Item = f32>,
{
    /// Inner source with full processing chain applied
    inner: ProcessingPipeline<S>,
}

impl<S> ProcessedSource<S>
where
    S: Source<Item = f32>,
{
    fn new(
        source: S,
        shared: Arc<AudioProcessingChainShared>,
        runtime: PlaybackProcessingRuntime,
        track_gain: f32,
    ) -> Self {
        let gain = Gain::Track {
            shared,
            raw: if track_gain.is_finite() && track_gain > 0.0 {
                track_gain
            } else {
                1.0
            },
            anchors: [
                runtime.automix_gain_bits,
                runtime.normalized_automix_gain_bits,
            ],
        };
        let bass = BassSwapSource::new(GainSource::new(source, gain), runtime.bass_control);
        let fade = FadeEnvelope::new(bass, runtime.fade_control);
        let completed = CompletionSource::new(fade, runtime.natural_end);
        Self { inner: completed }
    }
}

impl<S> Iterator for ProcessedSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<S> Source for ProcessedSource<S>
where
    S: Source<Item = f32>,
{
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: std::time::Duration) -> Result<(), rodio::source::SeekError> {
        self.inner.try_seek(pos)
    }
}

enum Gain {
    Preamp(Arc<AudioProcessingChainShared>),
    Track {
        shared: Arc<AudioProcessingChainShared>,
        raw: f32,
        anchors: [Arc<AtomicU32>; 2],
    },
}

impl Gain {
    fn target(&self) -> f32 {
        match self {
            Self::Preamp(shared) if shared.eq_params.is_enabled() => {
                f32::from_bits(shared.preamp_linear_bits.load(Ordering::Acquire))
            }
            Self::Preamp(_) => 1.0,
            Self::Track {
                shared,
                raw,
                anchors,
            } => {
                let normalize = shared.normalize.load(Ordering::Acquire);
                let anchor =
                    f32::from_bits(anchors[usize::from(normalize)].load(Ordering::Acquire));
                anchor * if normalize { *raw } else { 1.0 }
            }
        }
    }
}

struct GainSource<S> {
    source: S,
    gain: Gain,
    current: f32,
    target: f32,
    remaining: u32,
    samples_left_in_frame: u16,
}

impl<S: Source> GainSource<S> {
    fn new(source: S, gain: Gain) -> Self {
        Self {
            source,
            gain,
            current: f32::NAN,
            target: f32::NAN,
            remaining: 0,
            samples_left_in_frame: 0,
        }
    }
}

impl<S: Source> Iterator for GainSource<S> {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let sample = self.source.next()?;
        if self.samples_left_in_frame == 0 {
            self.samples_left_in_frame = self.source.channels().get();
            let target = self.gain.target();
            if self.target != target {
                self.target = target;
                if !self.current.is_finite() {
                    self.current = target;
                }
                self.remaining = (self.source.sample_rate().get() / 50).max(1);
            }
            if self.remaining > 0 {
                self.current += (self.target - self.current) / self.remaining as f32;
                self.remaining -= 1;
            }
        }
        self.samples_left_in_frame -= 1;
        Some(sample * self.current)
    }
}

impl<S> Source for GainSource<S>
where
    S: Source<Item = f32>,
{
    fn current_span_len(&self) -> Option<usize> {
        self.source.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.source.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.source.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.source.total_duration()
    }

    fn try_seek(&mut self, pos: std::time::Duration) -> Result<(), rodio::source::SeekError> {
        self.source.try_seek(pos)
    }
}

struct BassSwapSource<S>
where
    S: Source<Item = f32>,
{
    source: S,
    control: BassAutomationControl,
    low_pass: Vec<f32>,
    channel: usize,
    current_mix: f32,
    start_mix: f32,
    target_mix: f32,
    remaining: u64,
    delay_remaining: u64,
    total: u64,
    generation: u32,
    alpha: f32,
}

impl<S> BassSwapSource<S>
where
    S: Source<Item = f32>,
{
    fn new(source: S, control: BassAutomationControl) -> Self {
        let channels = source.channels().get() as usize;
        let sample_rate = source.sample_rate().get() as f32;
        let alpha = 1.0 - (-std::f32::consts::TAU * 400.0 / sample_rate).exp();
        let generation = control.generation.load(Ordering::Acquire);
        let current_mix = f32::from_bits(control.target_bits.load(Ordering::Acquire));
        Self {
            source,
            control,
            low_pass: vec![0.0; channels],
            channel: 0,
            current_mix,
            start_mix: current_mix,
            target_mix: current_mix,
            remaining: 0,
            delay_remaining: 0,
            total: 0,
            generation,
            alpha,
        }
    }

    fn update_automation(&mut self) {
        let generation = self.control.generation.load(Ordering::Acquire);
        if generation != self.generation {
            self.generation = generation;
            self.start_mix = self.current_mix;
            self.target_mix = f32::from_bits(self.control.target_bits.load(Ordering::Acquire));
            let duration_ms = self.control.duration_ms.load(Ordering::Acquire) as u64;
            let samples_per_second = u64::from(self.source.sample_rate().get())
                .saturating_mul(u64::from(self.source.channels().get()));
            self.delay_remaining = samples_per_second
                .saturating_mul(self.control.delay_ms.load(Ordering::Acquire) as u64)
                .saturating_div(1_000);
            self.total = samples_per_second
                .saturating_mul(duration_ms)
                .saturating_div(1_000);
            self.remaining = self.total;
        }
        if self.delay_remaining > 0 {
            self.delay_remaining -= 1;
        } else if self.remaining > 0 {
            let progress = 1.0 - self.remaining as f32 / self.total as f32;
            self.current_mix = self.start_mix + (self.target_mix - self.start_mix) * progress;
            self.remaining -= 1;
        } else {
            self.current_mix = self.target_mix;
        }
    }
}

impl<S> Iterator for BassSwapSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        self.update_automation();
        let sample = self.source.next()?;
        let previous = &mut self.low_pass[self.channel];
        let low = *previous + self.alpha * (sample - *previous);
        *previous = low;
        self.channel += 1;
        if self.channel == self.low_pass.len() {
            self.channel = 0;
        }
        Some((sample - low) + low * self.current_mix)
    }
}

impl<S> Source for BassSwapSource<S>
where
    S: Source<Item = f32>,
{
    fn current_span_len(&self) -> Option<usize> {
        self.source.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.source.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.source.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.source.total_duration()
    }

    fn try_seek(&mut self, pos: std::time::Duration) -> Result<(), rodio::source::SeekError> {
        let result = self.source.try_seek(pos);
        if result.is_ok() {
            self.low_pass.fill(0.0);
            self.channel = 0;
        }
        result
    }
}

struct CompletionSource<S>
where
    S: Source<Item = f32>,
{
    source: S,
    ended: Arc<AtomicBool>,
}

impl<S> CompletionSource<S>
where
    S: Source<Item = f32>,
{
    fn new(source: S, ended: Arc<AtomicBool>) -> Self {
        ended.store(false, Ordering::Release);
        Self { source, ended }
    }
}

impl<S> Iterator for CompletionSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let sample = self.source.next();
        if sample.is_none() {
            self.ended.store(true, Ordering::Release);
        }
        sample
    }
}

impl<S> Source for CompletionSource<S>
where
    S: Source<Item = f32>,
{
    fn current_span_len(&self) -> Option<usize> {
        self.source.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.source.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.source.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.source.total_duration()
    }

    fn try_seek(&mut self, pos: std::time::Duration) -> Result<(), rodio::source::SeekError> {
        let result = self.source.try_seek(pos);
        if result.is_ok() {
            self.ended.store(false, Ordering::Release);
        }
        result
    }
}

/// Final soft-clip stage applied once after gain and EQ.
struct SoftClipSource<S>
where
    S: Source<Item = f32>,
{
    source: S,
}

impl<S> SoftClipSource<S>
where
    S: Source<Item = f32>,
{
    fn new(source: S) -> Self {
        Self { source }
    }
}

impl<S> Iterator for SoftClipSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let sample = self.source.next()?;
        if sample.abs() < 0.9 {
            Some(sample)
        } else {
            Some(soft_clip(sample))
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.source.size_hint()
    }
}

impl<S> Source for SoftClipSource<S>
where
    S: Source<Item = f32>,
{
    fn current_span_len(&self) -> Option<usize> {
        self.source.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.source.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.source.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.source.total_duration()
    }

    fn try_seek(&mut self, pos: std::time::Duration) -> Result<(), rodio::source::SeekError> {
        self.source.try_seek(pos)
    }
}

/// Soft clipping function to prevent harsh digital clipping
fn soft_clip(x: f32) -> f32 {
    if x.abs() < 0.9 {
        x
    } else if x > 0.0 {
        0.9 + 0.1 * ((x - 0.9) / 0.1).tanh()
    } else {
        -0.9 - 0.1 * ((-x - 0.9) / 0.1).tanh()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_mixer_matches_silent_source_during_overlap_and_gaps() {
        let channels = rodio::ChannelCount::new(2).unwrap();
        let rate = rodio::SampleRate::new(48000).unwrap();
        let (reference_bus, mut reference) = rodio::mixer::mixer(channels, rate);
        reference_bus.add(rodio::source::Zero::new(channels, rate));
        let (bus, source) = rodio::mixer::mixer(channels, rate);
        let mut output = ContinuousMixer(source);
        for index in 0..64 {
            if matches!(index, 1 | 4 | 23 | 24 | 38) {
                for mixer in [&reference_bus, &bus] {
                    mixer.add(rodio::buffer::SamplesBuffer::new(
                        channels,
                        rate,
                        vec![0.3, -0.2, 0.1, 0.4, -0.6, 0.5],
                    ));
                }
            }
            assert_eq!(
                output.next().unwrap().to_bits(),
                reference.next().unwrap().to_bits()
            );
        }
    }

    #[test]
    fn sleeping_master_preserves_interleaving_and_does_not_consume_input() {
        let channels = rodio::ChannelCount::new(2).unwrap();
        let rate = rodio::SampleRate::new(48000).unwrap();
        let (bus, mut output) = AudioProcessingChain::new().master(channels, rate);
        bus.set_paused(true);
        output.nth(25999);
        bus.mixer.add(rodio::buffer::SamplesBuffer::new(
            channels,
            rate,
            vec![0.25, -0.5, 0.375, -0.125],
        ));
        assert!(output.by_ref().take(1001).all(|sample| sample == 0.0));
        bus.set_paused(false);
        assert_eq!(output.next(), Some(0.0));
        assert_eq!(
            output.take(4).collect::<Vec<_>>(),
            [0.25, -0.5, 0.375, -0.125]
        );
    }

    #[test]
    fn seek_wakes_a_sleeping_master_without_resuming_playback() {
        use std::time::Duration;
        let channels = rodio::ChannelCount::new(1).unwrap();
        let rate = rodio::SampleRate::new(48000).unwrap();
        let (bus, mut output) = AudioProcessingChain::new().master(channels, rate);
        let sink = rodio::Player::connect_new(&bus.mixer);
        sink.pause();
        sink.append(rodio::buffer::SamplesBuffer::new(
            channels,
            rate,
            vec![0.25; 96000],
        ));
        bus.set_paused(true);
        output.nth(16000);
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            bus.seek_sink(&sink, Duration::from_secs(1)).unwrap();
            sender.send((bus, sink)).unwrap();
        });
        let started = std::time::Instant::now();
        let (bus, sink) = loop {
            assert!(started.elapsed() < Duration::from_secs(2));
            assert!(output.by_ref().take(256).all(|sample| sample == 0.0));
            if let Ok(result) = receiver.try_recv() {
                break result;
            }
            std::thread::yield_now();
        };
        worker.join().unwrap();
        assert!(sink.is_paused());
        assert!(bus.paused.load(Ordering::Acquire));
        assert_eq!(sink.get_pos(), Duration::from_secs(1));
        sink.play();
        bus.set_paused(false);
        assert_eq!(output.nth(1000), Some(0.25));
    }

    #[test]
    fn master_survives_empty_intervals_and_starts_each_input_on_the_left_channel() {
        let channels = rodio::ChannelCount::new(2).unwrap();
        let rate = rodio::SampleRate::new(48000).unwrap();
        let (bus, mut output) = AudioProcessingChain::new().master(channels, rate);
        for level in [0.125, 0.375] {
            assert_eq!(output.next(), Some(0.0));
            bus.mixer.add(rodio::buffer::SamplesBuffer::new(
                channels,
                rate,
                vec![level, -level, level, -level],
            ));
            assert_eq!(output.next(), Some(0.0));
            assert_eq!(
                output.by_ref().take(4).collect::<Vec<_>>(),
                [level, -level, level, -level]
            );
            assert!(output.by_ref().take(100).all(|sample| sample == 0.0));
        }
    }

    #[test]
    fn normalization_changes_apply_to_running_and_prepared_tracks() {
        let chain = AudioProcessingChain::new();
        let make = || {
            let runtime = chain.create_runtime();
            runtime.set_automix_gains([0.0, 6.0]);
            let source = rodio::buffer::SamplesBuffer::new(
                rodio::ChannelCount::new(2).unwrap(),
                rodio::SampleRate::new(1000).unwrap(),
                vec![0.25; 200],
            );
            chain.apply(source, 0.25, runtime)
        };
        let mut playing = make();
        let mut prepared = make();
        assert_eq!(playing.nth(1), Some(0.25));
        chain.set_normalization(true);
        let normalized = 0.25 * 0.25 * 10.0_f32.powf(0.3);
        assert_eq!(prepared.next(), Some(normalized));
        let first = playing.next().unwrap();
        assert!(first > normalized && first < 0.25);
        assert_eq!(playing.next(), Some(first));
        assert_eq!(playing.nth(39), Some(normalized));
        chain.set_normalization(false);
        assert_eq!(playing.nth(41), Some(0.25));
    }

    #[test]
    fn disabling_and_reenabling_invalidates_scheduled_policy_without_eq_churn() {
        use crate::automix::{ScheduleGroup, TransitionDirective};
        let chain = AudioProcessingChain::new();
        let mut plan = TransitionDirective::baseline_natural(ScheduleGroup(1));
        assert!(!plan.authorized(chain.automix_revision()));
        chain.set_automix(true);
        plan.revision = chain.automix_revision();
        chain.set_equalizer_enabled(true);
        chain.set_normalization(true);
        chain.set_automix(true);
        assert!(plan.authorized(chain.automix_revision()));
        chain.set_automix(false);
        assert!(!plan.authorized(chain.automix_revision()));
        chain.set_automix(true);
        assert!(!plan.authorized(chain.automix_revision()));
    }

    #[test]
    fn completion_signal_is_set_by_source_exhaustion() {
        let chain = AudioProcessingChain::new();
        let runtime = chain.create_runtime();
        let source = rodio::buffer::SamplesBuffer::new(
            rodio::ChannelCount::new(1).unwrap(),
            rodio::SampleRate::new(1_000).unwrap(),
            vec![0.1, 0.2],
        );
        let mut processed = chain.apply(source, 1.0, runtime.clone());
        assert!(!runtime.natural_end_reached());
        assert!(processed.next().is_some());
        assert!(processed.next().is_some());
        assert!(processed.next().is_none());
        assert!(runtime.natural_end_reached());
    }

    #[test]
    fn invalid_track_gain_is_treated_as_unity() {
        for gain in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let source = rodio::buffer::SamplesBuffer::new(
                rodio::ChannelCount::new(1).unwrap(),
                rodio::SampleRate::new(1_000).unwrap(),
                vec![0.25],
            );
            let chain = AudioProcessingChain::new();
            chain.set_normalization(true);
            let mut gained = chain.apply(source, gain, chain.create_runtime());
            assert_eq!(gained.next(), Some(0.25));
        }
    }

    #[test]
    fn bass_swap_automation_is_per_runtime_and_resettable() {
        let chain = AudioProcessingChain::new();
        let runtime = chain.create_runtime();
        runtime.set_bass_mix(0.0);
        runtime.set_automix_gains([-6.0; 2]);
        let source = rodio::buffer::SamplesBuffer::new(
            rodio::ChannelCount::new(1).unwrap(),
            rodio::SampleRate::new(1_000).unwrap(),
            vec![0.5; 120],
        );
        let mut processed = chain.apply(source, 1.0, runtime.clone());
        runtime.automate_bass_mix(1.0, std::time::Duration::from_millis(100));
        let output: Vec<_> = processed.by_ref().collect();
        assert!(output[0].abs() < output[100].abs());
        runtime.reset_automix_transition();
        assert!((runtime.automix_gain_db(false) + 6.0).abs() < 1e-4);
        assert_eq!(
            f32::from_bits(runtime.bass_control.target_bits.load(Ordering::Acquire)),
            1.0
        );
        runtime.reset_automix();
        assert!(runtime.automix_gain_db(false).abs() < 1e-5);
        assert_eq!(
            f32::from_bits(runtime.bass_control.target_bits.load(Ordering::Acquire)),
            1.0
        );
    }

    #[test]
    fn bass_swap_retargets_after_a_stereo_frame_without_channel_bleed() {
        let control = BassAutomationControl::new(0.0);
        let source = rodio::buffer::SamplesBuffer::new(
            rodio::ChannelCount::new(2).unwrap(),
            rodio::SampleRate::new(1_000).unwrap(),
            [0.5, 0.0].repeat(4),
        );
        let mut bass = BassSwapSource::new(source, control.clone());
        control.set(1.0, std::time::Duration::from_millis(2));
        bass.next().unwrap();
        assert_eq!(bass.next(), Some(0.0));
        assert_eq!(bass.current_mix, 0.25);

        control.set_after(
            0.75,
            std::time::Duration::from_millis(1),
            std::time::Duration::ZERO,
        );
        bass.next().unwrap();
        assert_eq!(bass.next(), Some(0.0));
        assert_eq!(bass.current_mix, 0.25);
        bass.next().unwrap();
        assert_eq!(bass.current_mix, 0.75);
        assert_eq!(bass.next(), Some(0.0));
    }

    #[test]
    fn bass_swap_holds_incoming_bass_until_midpoint_then_releases() {
        let control = BassAutomationControl::new(0.0);
        let source = rodio::buffer::SamplesBuffer::new(
            rodio::ChannelCount::new(1).unwrap(),
            rodio::SampleRate::new(1_000).unwrap(),
            vec![0.5; 140],
        );
        let mut bass = BassSwapSource::new(source, control.clone());
        control.set_after(
            1.0,
            std::time::Duration::from_millis(50),
            std::time::Duration::from_millis(50),
        );

        for _ in 0..50 {
            bass.next().unwrap();
            assert_eq!(bass.current_mix, 0.0);
        }
        for _ in 0..25 {
            bass.next().unwrap();
        }
        assert!(bass.current_mix > 0.0 && bass.current_mix < 1.0);
        for _ in 0..30 {
            bass.next().unwrap();
        }
        assert_eq!(bass.current_mix, 1.0);
    }
}
