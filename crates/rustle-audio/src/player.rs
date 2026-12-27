//! Audio player - playback control and audio output
//!
//! Provides:
//! - Play/pause/seek/volume control
//! - Streaming buffer playback
//! - Audio processing chain integration
//! - Pre-decoded Sink creation for seamless track switching

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rodio::{Decoder, MixerDeviceSink as OutputStream, Player as Sink, Source};

use super::automix::{TransitionDirective, TransitionFallback, TransitionKind};
use super::chain::{
    AudioProcessingChain, EffectSnapshot, MasterBus, PlaybackProcessingRuntime, TransitionPhase,
};
use super::device::{AudioDevice, OutputFailureCallback, open_output};
use super::streaming::{
    DecoderStarvationGate, SharedBuffer, StarvationStats, StreamingBuffer,
    StreamingReaderCancellation,
};

pub type PlaybackResult<T> = Result<T, PlaybackError>;

/// Local-file decoder probed off the control actor.
pub(crate) type PreparedLocalSource = rustle_decode::LocalSource;

pub(crate) fn process_local_source(
    chain: &AudioProcessingChain,
    mut source: PreparedLocalSource,
    track_gain: f32,
    runtime: &PlaybackProcessingRuntime,
) -> impl Source + Send + use<> {
    use rustle_decode::BufferEvent;
    let stats = runtime.starvation_stats();
    stats.reset();
    source.observe_buffering(Box::new(move |event| match event {
        BufferEvent::Silence(duration) => {
            stats.set_engaged(true);
            stats.add_gated_nanos(duration.as_nanos() as u64);
        }
        BufferEvent::Resumed => stats.clear_engaged(),
        BufferEvent::Seek => stats.reset(),
    }));
    let source: Box<dyn Source + Send> = source;
    chain.apply(source, track_gain, runtime.clone())
}

/// Open and probe a local file. Runs on preparation workers for preloads so
/// disk latency never stalls the control actor's maintenance.
pub(crate) fn decode_local_source(path: &Path) -> PlaybackResult<PreparedLocalSource> {
    rustle_decode::open(path).map_err(|error| match error {
        rustle_decode::DecodeError::Input(error)
            if error.kind() == std::io::ErrorKind::NotFound =>
        {
            PlaybackError::FileNotFound(path.display().to_string())
        }
        rustle_decode::DecodeError::Input(error) => PlaybackError::IoError(error.to_string()),
        other => PlaybackError::DecodeError(other.to_string()),
    })
}

/// Streaming decoder guarded against blocking inside the output callback.
///
/// Rodio pulls every playing source from the device callback. When playback
/// catches up with the download, the gate emits whole silent frames instead
/// of letting the decoder block in `SharedBuffer::read_at`; the control actor
/// observes the engaged flag and enters `Buffering`. Silent time is reported
/// through `StarvationStats` so the user-visible position does not drift.
pub(crate) struct PreparedStreamingSource {
    decoder: Decoder<StreamingBuffer>,
    gate: DecoderStarvationGate,
    silence_remaining: u16,
    frame_position: u16,
}

impl PreparedStreamingSource {
    fn new(decoder: Decoder<StreamingBuffer>, gate: DecoderStarvationGate) -> Self {
        Self {
            decoder,
            gate,
            silence_remaining: 0,
            frame_position: 0,
        }
    }

    /// Publish gate telemetry into the playback runtime that owns this source.
    pub(crate) fn with_starvation_stats(mut self, stats: StarvationStats) -> Self {
        self.gate.bind_stats(stats);
        self
    }
}

impl Iterator for PreparedStreamingSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.silence_remaining > 0 {
            self.silence_remaining -= 1;
            return Some(0.0);
        }
        let channels = self.decoder.channels().get();
        if self.frame_position == 0 && self.gate.should_gate() {
            // Emit a whole frame so interleaving and span accounting stay
            // aligned for the downstream channel/sample-rate converters.
            self.gate
                .record_gated_frame(self.decoder.sample_rate().get());
            self.silence_remaining = channels.saturating_sub(1);
            return Some(0.0);
        }
        let sample = self.decoder.next()?;
        self.frame_position += 1;
        if self.frame_position >= channels {
            self.frame_position = 0;
        }
        Some(sample)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.decoder.size_hint()
    }
}

impl Source for PreparedStreamingSource {
    fn current_span_len(&self) -> Option<usize> {
        self.decoder.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.decoder.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.decoder.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.decoder.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        self.decoder.try_seek(pos)?;
        self.silence_remaining = 0;
        self.frame_position = 0;
        self.gate.reset();
        Ok(())
    }
}

/// Build the decoder outside the audio control actor.
///
/// Streaming producers must complete the strict Range probe and startup
/// high-watermark contract before submitting preparation. Decoder probing can
/// still call `Read + Seek`, so callers run this function on a preparation
/// worker rather than blocking lifecycle commands.
pub(crate) fn prepare_streaming_source(
    buffer: StreamingBuffer,
) -> PlaybackResult<PreparedStreamingSource> {
    let shared = buffer.shared();
    let byte_len = shared.total_size();
    if byte_len == 0 {
        return Err(PlaybackError::UnsupportedStreaming(
            "source preparation requires a validated total size".to_string(),
        ));
    }
    if shared.is_cancelled() {
        return Err(PlaybackError::Cancelled(
            "streaming source preparation was cancelled".to_string(),
        ));
    }
    if let Some(error) = shared.error_message() {
        return Err(error);
    }

    let gate = DecoderStarvationGate::new(&buffer);
    Decoder::builder()
        .with_data(buffer)
        .with_byte_len(byte_len)
        .with_seekable(true)
        .build()
        .map(|decoder| PreparedStreamingSource::new(decoder, gate))
        .map_err(|error| PlaybackError::DecodeError(error.to_string()))
}

/// Playback status
#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackStatus {
    Stopped,
    Playing,
    Paused,
    /// Buffering - waiting for more data before playback can continue.
    /// Used when playback catches up with download, or when seeking to unbuffered position.
    Buffering {
        position: Duration,
    },
}

/// Current playback info
#[derive(Debug, Clone)]
pub struct PlaybackInfo {
    pub status: PlaybackStatus,
    pub position: Duration,
    pub duration: Duration,
    pub volume: f32,
}

impl Default for PlaybackInfo {
    fn default() -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            position: Duration::ZERO,
            duration: Duration::ZERO,
            volume: 1.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransportState {
    Stopped,
    Playing,
    Paused(Duration),
}

struct PlayerState {
    transport: TransportState,
    duration: Duration,
    volume: f32,
    current_track_gain: f32,
    selected_device_id: Option<String>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            transport: TransportState::Stopped,
            duration: Duration::ZERO,
            volume: 1.0,
            current_track_gain: 1.0,
            selected_device_id: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransportRamp {
    Idle,
    Pausing,
    Switching,
    ResumeAfterBuffer { fade_in: bool },
    ResumeAfterSeek { fade_in: bool },
}

struct OutgoingTransition {
    sink: Sink,
    runtime: PlaybackProcessingRuntime,
    reader_cancellation: Option<StreamingReaderCancellation>,
    shared_buffer: Option<SharedBuffer>,
    _group: super::automix::ScheduleGroup,
    phase: TransitionPhase,
    bass_swap: bool,
    fallback: Option<TransitionFallback>,
}

impl OutgoingTransition {
    fn retire(self) {
        self.runtime.set_fade_volume(0.0);
        if let Some(cancellation) = self.reader_cancellation {
            cancellation.cancel();
        }
        if let Some(buffer) = self.shared_buffer {
            buffer.clear_buffer_callback();
        }
        self.sink.stop();
    }
}

pub(crate) struct DetachedStreamingPlayback {
    pub sink: Sink,
    pub duration: Duration,
    pub cache_path: Option<PathBuf>,
    pub track_gain: f32,
}

fn prepare_transition_for_handoff<F>(
    transition: TransitionDirective,
    current_position: Duration,
    mut try_seek_entry: F,
) -> TransitionDirective
where
    F: FnMut(Duration) -> bool,
{
    if transition.kind != TransitionKind::Automix {
        return transition;
    }
    let scheduler_late = transition.expected_exit.is_some_and(|expected| {
        current_position
            > expected.saturating_add(Duration::from_millis(super::automix::SCHEDULER_HORIZON_MS))
    });
    if scheduler_late {
        return transition.downgrade(TransitionFallback::Late);
    }
    if transition.entry > Duration::ZERO && !try_seek_entry(transition.entry) {
        return transition.downgrade(TransitionFallback::EntryUnavailable);
    }
    transition
}

/// Audio player - simplified, focused on playback control
/// Preloading is managed externally by PreloadManager
pub struct AudioPlayer {
    _stream: Option<OutputStream>,
    bus: MasterBus,
    effect_revision: u32,
    active_device: AudioDevice,
    current_sink: Option<Sink>,
    current_path: Option<PathBuf>,
    state: PlayerState,
    chain: AudioProcessingChain,
    current_runtime: Option<PlaybackProcessingRuntime>,
    current_reader_cancellation: Option<StreamingReaderCancellation>,
    is_streaming: bool,
    detached_seek_position: Option<Duration>,
    position_offset: Duration,
    ramp: TransportRamp,
    outgoing_transition: Option<OutgoingTransition>,
    last_transition_group: Option<super::automix::ScheduleGroup>,
}

impl AudioPlayer {
    const FADE_DURATION: Duration = Duration::from_millis(300);

    fn set_transport(&mut self, transport: TransportState) {
        self.bus
            .set_paused(matches!(transport, TransportState::Paused(_)));
        self.state.transport = transport;
    }

    fn install(&mut self, transport: TransportState, duration: Duration, track_gain: f32) {
        self.set_transport(transport);
        self.state.duration = duration;
        self.state.current_track_gain = track_gain;
    }

    pub(crate) fn with_device_observer(
        device_name: Option<&str>,
        chain: AudioProcessingChain,
        output_failure_callback: OutputFailureCallback,
    ) -> PlaybackResult<Self> {
        let opened = open_output(device_name, Arc::clone(&output_failure_callback))?;

        let state = PlayerState {
            selected_device_id: opened.resolved_selection,
            ..PlayerState::default()
        };

        let config = opened.stream.config();
        let (bus, output) = chain.master(config.channel_count(), config.sample_rate());
        opened.stream.mixer().add(output);
        Ok(Self::from_master(
            chain,
            bus,
            Some(opened.stream),
            opened.active_device,
            state,
        ))
    }

    fn from_master(
        chain: AudioProcessingChain,
        bus: MasterBus,
        stream: Option<OutputStream>,
        active_device: AudioDevice,
        state: PlayerState,
    ) -> Self {
        Self {
            bus,
            effect_revision: chain.automix_revision(),
            _stream: stream,
            active_device,
            current_sink: None,
            current_path: None,
            state,
            chain,
            current_runtime: None,
            current_reader_cancellation: None,
            is_streaming: false,
            detached_seek_position: None,
            position_offset: Duration::ZERO,
            ramp: TransportRamp::Idle,
            outgoing_transition: None,
            last_transition_group: None,
        }
    }

    pub(crate) fn selected_device_id(&self) -> Option<String> {
        self.state.selected_device_id.clone()
    }

    pub(crate) fn active_device(&self) -> &AudioDevice {
        &self.active_device
    }

    pub(crate) fn processing_chain(&self) -> AudioProcessingChain {
        self.chain.clone()
    }

    pub(crate) fn current_path(&self) -> Option<PathBuf> {
        self.current_path.clone()
    }

    pub(crate) fn current_track_gain(&self) -> f32 {
        self.state.current_track_gain
    }

    pub(crate) fn is_streaming(&self) -> bool {
        self.is_streaming
    }

    pub(crate) fn has_current_sink(&self) -> bool {
        self.current_sink.is_some()
    }

    pub(crate) fn begin_switch_fade(&mut self) -> bool {
        if self.current_sink.is_none()
            || self.is_finished()
            || self.ramp != TransportRamp::Idle
            || self.state.transport != TransportState::Playing
        {
            return false;
        }
        self.ramp = TransportRamp::Switching;
        self.bus.transport.fade_to(0.0, Self::FADE_DURATION);
        true
    }

    pub(crate) fn switching(&self) -> bool {
        self.ramp == TransportRamp::Switching
    }

    pub(crate) fn switch_fade_complete(&self) -> bool {
        self.bus.transport.is_complete() || self.is_finished()
    }

    pub(crate) fn undo_switch_fade(&mut self) {
        if self.switching() {
            self.ramp = TransportRamp::Idle;
            self.bus.transport.fade_to(1.0, Self::FADE_DURATION);
        }
    }

    fn start_transport(&self, fade_in: bool) {
        if fade_in {
            self.bus
                .transport
                .fade_from_to(0.0, 1.0, Self::FADE_DURATION);
        } else {
            self.bus.transport.set_volume(1.0);
        }
    }

    pub(crate) fn anchors(&self) -> (u32, [f32; 2]) {
        let gains = self.current_runtime.as_ref().map_or([0.0; 2], |runtime| {
            [
                runtime.automix_gain_db(false),
                runtime.automix_gain_db(true),
            ]
        });
        (self.effect_revision, gains)
    }

    pub(crate) fn restore_anchors(&self, (revision, gains): (u32, [f32; 2])) {
        if revision == self.chain.automix_revision()
            && revision & 1 != 0
            && let Some(runtime) = &self.current_runtime
        {
            runtime.set_automix_gains(gains);
        }
    }

    pub(crate) fn sync_effects(&mut self, scheduled: Option<&TransitionDirective>) {
        let revision = self.chain.automix_revision();
        if revision != self.effect_revision {
            self.effect_revision = revision;
            let release = Duration::from_millis(80);
            if let Some(runtime) = &self.current_runtime {
                runtime.set_automix_gains([0.0; 2]);
                runtime.automate_bass_mix(1.0, release);
                if let Some(old) = &mut self.outgoing_transition {
                    old.runtime.fade_to(0.0, release);
                    runtime.fade_to(1.0, release);
                    old.phase = TransitionPhase::Releasing;
                }
            }
            if let Some(sink) = &self.current_sink {
                sink.set_speed(1.0);
            }
        }
        let normalizing = self.chain.normalization_enabled();
        let phase = match &self.outgoing_transition {
            _ if self.switching() => TransitionPhase::Switching,
            Some(old) => old.phase,
            None if scheduled.is_some() => TransitionPhase::Scheduled,
            None => TransitionPhase::Idle,
        };
        let fallback = self.outgoing_transition.as_ref().map_or_else(
            || scheduled.and_then(|plan| plan.fallback),
            |old| old.fallback,
        );
        let raw = self.current_track_gain();
        let track_gain_db = if normalizing && raw.is_finite() && raw > 0.0 {
            20.0 * raw.log10()
        } else {
            0.0
        };
        self.chain.publish(EffectSnapshot {
            track_gain_db,
            rate: self.current_sink.as_ref().map(Sink::speed),
            bass_swap: self
                .outgoing_transition
                .as_ref()
                .is_some_and(|old| old.bass_swap && old.phase == TransitionPhase::Automix),
            fallback,
            phase,
            pausing: self.has_pending_pause(),
            normalizing,
            automix_enabled: revision & 1 != 0,
            revision,
            gain_db: self
                .current_runtime
                .as_ref()
                .map_or(0.0, |runtime| runtime.automix_gain_db(normalizing)),
        });
    }

    pub(crate) fn seek_sink(
        &self,
        sink: &Sink,
        position: Duration,
    ) -> Result<(), rodio::source::SeekError> {
        self.bus.seek_sink(sink, position)
    }

    fn try_seek_on_start(&self, sink: &Sink, position: Duration) -> Option<PlaybackError> {
        if position.is_zero() {
            return None;
        }

        if let Err(err) = self.seek_sink(sink, position) {
            tracing::warn!(
                position_ms = position.as_millis(),
                error = %err,
                "Failed to seek while starting an audio source"
            );
            return Some(PlaybackError::SeekUnsupported(
                "seek is not supported for this format".to_string(),
            ));
        }

        None
    }

    /// Play a file with fade in option
    pub fn play_with_fade(
        &mut self,
        path: PathBuf,
        fade_in: bool,
        track_gain: f32,
    ) -> PlaybackResult<()> {
        self.stop();
        self.chain.refresh_eq_coefficients();
        let runtime = self.chain.create_runtime();
        self.chain.activate_master(Some(&self.bus));

        let source = decode_local_source(&path)?;
        let duration = source.total_duration().unwrap_or(Duration::ZERO);

        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let sink = Sink::connect_new(&self.bus.mixer);
        self.start_transport(fade_in);
        sink.append(processed);

        self.install(TransportState::Playing, duration, track_gain);

        self.current_sink = Some(sink);
        self.current_path = Some(path.clone());
        self.current_runtime = Some(runtime);
        self.is_streaming = false;
        self.position_offset = Duration::ZERO;

        tracing::info!("Playing audio, duration: {:?}", duration);
        Ok(())
    }

    /// Create a paused preload sink from a local decoder probed off the
    /// control actor. Returns (Sink, Duration, runtime).
    pub(crate) fn create_preload_sink_prepared_local(
        &self,
        source: PreparedLocalSource,
        track_gain: f32,
    ) -> PlaybackResult<(Sink, Duration, PlaybackProcessingRuntime)> {
        let duration = source.total_duration().unwrap_or(Duration::ZERO);

        let runtime = self.chain.create_runtime();
        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let sink = self.paused_sink();
        sink.append(processed);

        Ok((sink, duration, runtime))
    }

    /// Load a local file into paused state at a target position.
    pub fn load_paused(
        &mut self,
        path: PathBuf,
        position: Duration,
        track_gain: f32,
    ) -> PlaybackResult<()> {
        self.load_paused_internal(path, position, track_gain, false, true)
    }

    pub(crate) fn prepare_local_recovery_paused(
        &mut self,
        path: PathBuf,
        position: Duration,
        track_gain: f32,
    ) -> PlaybackResult<()> {
        self.load_paused_internal(path, position, track_gain, true, false)
    }

    fn load_paused_internal(
        &mut self,
        path: PathBuf,
        position: Duration,
        track_gain: f32,
        strict_seek: bool,
        activate_chain: bool,
    ) -> PlaybackResult<()> {
        self.stop_internal(activate_chain);
        self.chain.refresh_eq_coefficients();
        let runtime = self.chain.create_runtime();
        if activate_chain {
            self.chain.activate_master(Some(&self.bus));
        }

        let source = decode_local_source(&path)?;
        let duration = source.total_duration().unwrap_or(Duration::ZERO);
        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let sink = self.paused_sink();
        sink.append(processed);

        if let Some(error) = self.try_seek_on_start(&sink, position)
            && strict_seek
        {
            sink.stop();
            return Err(error);
        }

        let paused_position = sink.get_pos();
        self.install(
            TransportState::Paused(paused_position),
            duration,
            track_gain,
        );

        self.current_sink = Some(sink);
        self.current_path = Some(path.clone());
        self.current_runtime = Some(runtime);
        self.is_streaming = false;
        self.position_offset = Duration::ZERO;

        tracing::info!(
            "Loaded paused audio at {:?}, duration: {:?}",
            paused_position,
            duration
        );
        Ok(())
    }

    /// Load a streaming source into paused state at a target position.
    pub(crate) fn load_prepared_streaming_paused(
        &mut self,
        source: PreparedStreamingSource,
        reader_cancellation: StreamingReaderCancellation,
        duration: Duration,
        cache_path: Option<PathBuf>,
        position: Duration,
        track_gain: f32,
    ) -> PlaybackResult<Option<PlaybackError>> {
        self.load_prepared_streaming_paused_internal(
            source,
            reader_cancellation,
            duration,
            cache_path,
            position,
            track_gain,
            true,
        )
    }

    pub(crate) fn prepare_streaming_recovery_paused(
        &mut self,
        source: PreparedStreamingSource,
        reader_cancellation: StreamingReaderCancellation,
        duration: Duration,
        cache_path: Option<PathBuf>,
        position: Duration,
        track_gain: f32,
    ) -> PlaybackResult<()> {
        self.load_prepared_streaming_paused_internal(
            source,
            reader_cancellation,
            duration,
            cache_path,
            position,
            track_gain,
            false,
        )?;
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "recovery preparation shares the paused streaming install contract"
    )]
    fn load_prepared_streaming_paused_internal(
        &mut self,
        source: PreparedStreamingSource,
        reader_cancellation: StreamingReaderCancellation,
        duration: Duration,
        cache_path: Option<PathBuf>,
        position: Duration,
        track_gain: f32,
        activate_chain: bool,
    ) -> PlaybackResult<Option<PlaybackError>> {
        self.stop_internal(activate_chain);
        if !reader_cancellation.activate() {
            return Err(PlaybackError::InvariantViolation(
                "streaming reader demand lease is owned by another decoder".to_string(),
            ));
        }
        self.chain.refresh_eq_coefficients();
        let runtime = self.chain.create_runtime();
        if activate_chain {
            self.chain.activate_master(Some(&self.bus));
        }

        tracing::info!(
            has_cache_path = cache_path.is_some(),
            "Prepared a paused streaming source"
        );

        let source = source.with_starvation_stats(runtime.starvation_stats());
        let processed = self.chain.apply(source, track_gain, runtime.clone());

        let sink = self.paused_sink();
        sink.append(processed);

        // The preparation worker already sought the decoder. Issuing a Rodio
        // Sink seek here would synchronously wait for the mixer on the control
        // actor and can deadlock behind a blocked streaming read.
        let paused_position = position;
        self.install(
            TransportState::Paused(paused_position),
            duration,
            track_gain,
        );

        self.current_sink = Some(sink);
        self.current_path = cache_path;
        self.current_runtime = Some(runtime);
        self.current_reader_cancellation = Some(reader_cancellation);
        self.is_streaming = true;
        self.position_offset = position;

        tracing::info!(
            "Loaded paused streaming audio at {:?}, duration: {:?}",
            paused_position,
            duration
        );
        Ok(None)
    }

    /// Play a local file from a target position.
    ///
    /// Returns `Ok(Some(error))` when playback started but the initial seek failed.
    pub fn play_from_position_with_fade(
        &mut self,
        path: PathBuf,
        position: Duration,
        fade_in: bool,
        track_gain: f32,
    ) -> PlaybackResult<Option<PlaybackError>> {
        self.stop();
        self.chain.refresh_eq_coefficients();
        let runtime = self.chain.create_runtime();
        self.chain.activate_master(Some(&self.bus));

        let source = decode_local_source(&path)?;
        let duration = source.total_duration().unwrap_or(Duration::ZERO);
        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let sink = Sink::connect_new(&self.bus.mixer);
        self.start_transport(fade_in);
        sink.append(processed);

        let seek_error = self.try_seek_on_start(&sink, position);

        self.install(TransportState::Playing, duration, track_gain);

        self.current_sink = Some(sink);
        self.current_path = Some(path.clone());
        self.current_runtime = Some(runtime);
        self.is_streaming = false;
        self.position_offset = Duration::ZERO;

        tracing::info!(
            "Playing audio from position {:?}, duration: {:?}",
            position,
            duration
        );
        Ok(seek_error)
    }

    /// Create a preload sink from a decoder prepared off the control actor.
    ///
    /// Returns (Sink, Duration) - sink is paused and ready for playback
    pub(crate) fn create_preload_sink_prepared_streaming(
        &self,
        source: PreparedStreamingSource,
        duration: Duration,
        track_gain: f32,
    ) -> PlaybackResult<(Sink, Duration, PlaybackProcessingRuntime)> {
        // Use provided duration since streaming buffer may not know total duration
        let actual_duration = source.total_duration().unwrap_or(duration);

        let runtime = self.chain.create_runtime();
        let source = source.with_starvation_stats(runtime.starvation_stats());
        let processed = self.chain.apply(source, track_gain, runtime.clone());

        let sink = self.paused_sink();
        sink.append(processed);

        Ok((sink, actual_duration, runtime))
    }

    /// Play a preloaded sink (from PreloadManager)
    ///
    pub(crate) fn preloaded_will_overlap(
        &self,
        transition: &TransitionDirective,
    ) -> PlaybackResult<bool> {
        if transition.kind == TransitionKind::Manual {
            return Ok(false);
        }
        if !transition.authorized(self.chain.automix_revision()) {
            return Err(PlaybackError::Cancelled(
                "obsolete transition policy".into(),
            ));
        }
        if self.last_transition_group == Some(transition.group) {
            return Err(PlaybackError::Cancelled(format!(
                "stale Automix transition group {}",
                transition.group.0
            )));
        }
        // A source that already reached its natural end has nothing left to
        // crossfade; promote with a clean start instead of fading in against
        // silence.
        Ok(self.current_sink.is_some()
            && !self.is_finished()
            && self.state.transport == TransportState::Playing)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "method mirrors the immutable preload and transition handoff contract; remove when PreloadedHandoff owns the payload"
    )]
    pub fn play_preloaded_sink(
        &mut self,
        sink: Sink,
        duration: Duration,
        path: PathBuf,
        is_streaming: bool,
        fade_in: bool,
        track_gain: f32,
        runtime: PlaybackProcessingRuntime,
        reader_cancellation: Option<StreamingReaderCancellation>,
        outgoing_shared_buffer: Option<SharedBuffer>,
        mut transition: TransitionDirective,
        preseeked_entry: Option<Duration>,
    ) -> PlaybackResult<()> {
        let can_overlap = self.preloaded_will_overlap(&transition)?;
        self.ramp = TransportRamp::Idle;
        // Where the paused local preload decoder currently sits. Automix may
        // have moved it to the planned entry when the transition was scheduled.
        let mut sink_entry = preseeked_entry.unwrap_or(Duration::ZERO);

        if can_overlap {
            if is_streaming
                && !reader_cancellation
                    .as_ref()
                    .is_some_and(StreamingReaderCancellation::activate)
            {
                return Err(PlaybackError::InvariantViolation(
                    "streaming preload shares an active retained-window lease".to_string(),
                ));
            }
            self.last_transition_group = Some(transition.group);
            if let Some(previous) = self.outgoing_transition.take() {
                previous.retire();
            }
            let old_sink = self.current_sink.take().expect("current sink exists");
            let old_runtime = self
                .current_runtime
                .take()
                .unwrap_or_else(|| self.chain.create_runtime());
            let old_reader_cancellation = self.current_reader_cancellation.take();
            let outgoing_track_gain = self.state.current_track_gain;

            transition = prepare_transition_for_handoff(
                transition,
                self.position_offset
                    .saturating_add(old_sink.get_pos())
                    .saturating_sub(old_runtime.starvation_gated_duration()),
                |entry| {
                    if is_streaming {
                        return false;
                    }
                    if sink_entry == entry {
                        return true;
                    }
                    let seeked = self.seek_sink(&sink, entry).is_ok();
                    if seeked {
                        sink_entry = entry;
                    }
                    seeked
                },
            );
            // A late or manual fallback starts from the beginning even when
            // the scheduled Automix entry was applied ahead of time.
            if !is_streaming && sink_entry != transition.entry {
                let _ = self.seek_sink(&sink, transition.entry);
            }
            let crossfade = transition.duration;
            let advanced = transition.kind == TransitionKind::Automix;
            let rate = if advanced {
                transition.automation.rate
            } else {
                1.0
            };
            old_sink.set_speed(1.0);
            old_runtime.reset_automix_transition();
            runtime.reset_automix();
            if advanced {
                sink.set_speed(rate);
                runtime.set_automix_gains([false, true].map(|normalized| {
                    super::automix::effective_automix_gain_db(
                        transition.automation.gain_db,
                        if normalized { outgoing_track_gain } else { 1.0 },
                        old_runtime.automix_gain_db(normalized),
                        if normalized { track_gain } else { 1.0 },
                    )
                }));
                if transition.automation.bass_swap {
                    let midpoint = crossfade.mul_f32(0.5);
                    let release = Duration::from_millis(600).min(crossfade.mul_f32(0.25));
                    old_runtime.set_bass_mix(1.0);
                    old_runtime.automate_bass_mix(0.0, midpoint);
                    runtime.set_bass_mix(0.0);
                    runtime.automate_bass_mix_after(
                        1.0,
                        midpoint.mul_f32(rate),
                        release.mul_f32(rate),
                    );
                }
            }
            old_runtime.crossfade_to(0.0, crossfade);
            runtime.crossfade_from_to(0.0, 1.0, crossfade.mul_f32(rate));
            sink.play();
            self.outgoing_transition = Some(OutgoingTransition {
                sink: old_sink,
                runtime: old_runtime,
                reader_cancellation: old_reader_cancellation,
                shared_buffer: outgoing_shared_buffer,
                _group: transition.group,
                phase: if advanced {
                    TransitionPhase::Automix
                } else {
                    TransitionPhase::Crossfade
                },
                bass_swap: advanced && transition.automation.bass_swap,
                fallback: transition.fallback,
            });
        } else {
            if let Some(buffer) = outgoing_shared_buffer {
                buffer.clear_buffer_callback();
            }
            self.stop();
            if !is_streaming && !sink_entry.is_zero() {
                // Without an overlap there is no Automix entry to honor.
                let _ = self.seek_sink(&sink, Duration::ZERO);
            }
            if is_streaming
                && !reader_cancellation
                    .as_ref()
                    .is_some_and(StreamingReaderCancellation::activate)
            {
                return Err(PlaybackError::InvariantViolation(
                    "streaming preload could not acquire retained-window demand".to_string(),
                ));
            }
            self.start_transport(fade_in);
            sink.play();
        }
        self.chain.activate_master(Some(&self.bus));

        self.install(TransportState::Playing, duration, track_gain);

        self.current_sink = Some(sink);
        self.current_path = Some(path.clone());
        self.current_runtime = Some(runtime);
        self.current_reader_cancellation = reader_cancellation;
        self.is_streaming = is_streaming;
        self.position_offset = Duration::ZERO;

        tracing::info!(
            "Playing preloaded audio, duration: {:?}, streaming: {}",
            duration,
            is_streaming
        );
        Ok(())
    }

    /// Play a streaming source whose decoder was prepared off the control actor.
    pub(crate) fn play_prepared_streaming(
        &mut self,
        source: PreparedStreamingSource,
        reader_cancellation: StreamingReaderCancellation,
        duration: Duration,
        cache_path: Option<PathBuf>,
        fade_in: bool,
        track_gain: f32,
    ) -> PlaybackResult<()> {
        self.stop();
        if !reader_cancellation.activate() {
            return Err(PlaybackError::InvariantViolation(
                "streaming reader demand lease is owned by another decoder".to_string(),
            ));
        }
        self.chain.refresh_eq_coefficients();
        let runtime = self.chain.create_runtime();
        self.chain.activate_master(Some(&self.bus));

        tracing::info!(
            has_cache_path = cache_path.is_some(),
            "Prepared a streaming source for playback"
        );

        let source = source.with_starvation_stats(runtime.starvation_stats());
        let processed = self.chain.apply(source, track_gain, runtime.clone());

        let sink = Sink::connect_new(&self.bus.mixer);
        self.start_transport(fade_in);
        sink.append(processed);

        self.install(TransportState::Playing, duration, track_gain);

        self.current_sink = Some(sink);
        // Store cache path for seek fallback (when streaming seek fails, we can reload from file)
        self.current_path = cache_path;
        self.current_runtime = Some(runtime);
        self.current_reader_cancellation = Some(reader_cancellation);
        self.is_streaming = true;
        self.position_offset = Duration::ZERO;

        tracing::info!("Playing streaming audio, duration: {:?}", duration);
        Ok(())
    }

    /// Pause playback
    pub fn pause(&mut self) {
        self.pause_with_fade(false);
    }

    /// Pause playback with optional fade out
    pub fn pause_with_fade(&mut self, fade_out: bool) {
        if fade_out
            && self
                .current_sink
                .as_ref()
                .is_some_and(|sink| !sink.is_paused())
            && self.state.transport == TransportState::Playing
        {
            if !self.has_pending_pause() {
                self.bus.transport.fade_to(0.0, Self::FADE_DURATION);
                self.ramp = TransportRamp::Pausing;
            }
            return;
        }
        self.finish_pause();
    }

    fn finish_pause(&mut self) {
        self.ramp = TransportRamp::Idle;
        if self.state.transport == TransportState::Stopped {
            return;
        }
        let position = self.get_info().position;
        self.pause_sinks();
        self.set_transport(TransportState::Paused(position));
    }

    /// Complete a requested fade-out once the sample-driven envelope reaches
    /// zero. The audio thread polls this without sleeping.
    pub fn poll_pending_pause(&mut self) -> bool {
        if !self.has_pending_pause() {
            return false;
        }
        if !self.bus.transport.is_complete() {
            return false;
        }
        self.finish_pause();
        true
    }

    pub fn poll_transition(&mut self) -> bool {
        let complete = self.outgoing_transition.as_ref().is_some_and(|transition| {
            transition.runtime.fade_complete()
                || transition.runtime.natural_end_reached()
                || transition.sink.empty()
        });
        if complete && let Some(transition) = self.outgoing_transition.take() {
            let advanced = transition.phase == TransitionPhase::Automix;
            transition.retire();
            if advanced {
                if let Some(sink) = self.current_sink.as_ref() {
                    sink.set_speed(1.0);
                }
                if let Some(runtime) = self.current_runtime.as_ref() {
                    runtime.reset_automix_transition();
                }
            }
        }
        complete
    }

    /// Resume playback
    pub fn resume(&mut self) {
        self.resume_with_fade(false);
    }

    /// Resume playback with optional fade in
    pub fn resume_with_fade(&mut self, fade_in: bool) {
        if self.detached_seek_position.is_some() {
            self.set_transport(TransportState::Playing);
            self.ramp = TransportRamp::ResumeAfterSeek { fade_in };
            return;
        }
        if self.current_sink.is_none() {
            return;
        }
        if self.has_pending_pause() && fade_in {
            self.bus.transport.fade_to(1.0, Self::FADE_DURATION);
        } else {
            self.start_transport(fade_in);
        }
        self.ramp = TransportRamp::Idle;
        self.start_sinks();
    }

    fn paused_sink(&self) -> Sink {
        let sink = Sink::connect_new(&self.bus.mixer);
        sink.pause();
        sink
    }

    pub(crate) fn pause_sinks(&self) {
        if let Some(old) = &self.outgoing_transition {
            old.sink.pause();
        }
        if let Some(sink) = &self.current_sink {
            sink.pause();
        }
    }

    pub(crate) fn defer_resume(&mut self, fade_in: bool) {
        self.ramp = TransportRamp::ResumeAfterBuffer { fade_in };
    }

    pub(crate) fn waiting_for_buffer(&self) -> bool {
        matches!(self.ramp, TransportRamp::ResumeAfterBuffer { .. })
    }

    pub(crate) fn resume_after_buffer(&mut self) -> bool {
        if let TransportRamp::ResumeAfterBuffer { fade_in } = self.ramp {
            self.resume_with_fade(fade_in);
        } else if self.state.transport == TransportState::Playing {
            self.start_sinks();
        }
        self.state.transport == TransportState::Playing && self.current_sink.is_some()
    }

    fn start_sinks(&mut self) {
        if let Some(old) = &self.outgoing_transition {
            old.sink.play();
        }
        if let Some(runtime) = self.current_runtime.as_ref() {
            // The paused sink was not pulled, so the gate could not clear the
            // flag itself; it republishes it on the next starved frame.
            runtime.clear_starvation_engaged();
        }
        if let Some(sink) = &self.current_sink {
            sink.play();
            self.set_transport(TransportState::Playing);
        }
    }

    /// Stop playback
    pub fn stop(&mut self) {
        self.stop_internal(true);
    }

    fn stop_internal(&mut self, activate_idle_runtime: bool) {
        self.ramp = TransportRamp::Idle;
        self.bus.transport.set_volume(1.0);
        self.last_transition_group = None;
        if let Some(transition) = self.outgoing_transition.take() {
            transition.retire();
        }
        if let Some(cancellation) = self.current_reader_cancellation.take() {
            cancellation.cancel();
        }
        if let Some(runtime) = &self.current_runtime {
            runtime.set_fade_volume(0.0);
        }
        if let Some(sink) = self.current_sink.take() {
            sink.set_speed(1.0);
            sink.stop();
        }
        self.current_runtime = None;
        self.current_path = None;
        self.is_streaming = false;
        self.detached_seek_position = None;
        self.position_offset = Duration::ZERO;
        if activate_idle_runtime {
            self.chain.activate_master(None);
        }
        self.set_transport(TransportState::Stopped);
        self.state.current_track_gain = 1.0;
    }

    /// Dispose a stale candidate without changing the process-wide active
    /// analyzer projection owned by another committed player.
    pub(crate) fn discard(mut self) {
        self.stop_internal(false);
    }

    pub(crate) fn activate_current_runtime(&self) {
        self.chain
            .activate_master(self.current_runtime.as_ref().map(|_| &self.bus));
    }

    /// Set volume (0.0 to 1.0)
    pub fn set_volume(&mut self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        self.state.volume = volume;

        self.bus.volume.set_volume(volume);
    }

    fn prepare_seek(&mut self) {
        if self.has_pending_pause() {
            self.finish_pause();
        }
        if !self.waiting_for_buffer() {
            self.ramp = TransportRamp::Idle;
        }
        self.bus.transport.set_volume(1.0);
        self.last_transition_group = None;
        if let Some(transition) = self.outgoing_transition.take() {
            transition.retire();
        }
        if let Some(runtime) = self.current_runtime.as_ref() {
            runtime.set_fade_volume(1.0);
            runtime.reset_automix_transition();
            runtime.reset_natural_end();
        }
    }

    pub fn seek(&mut self, position: Duration) -> PlaybackResult<()> {
        self.prepare_seek();
        if let Some(sink) = &mut self.current_sink {
            sink.set_speed(1.0);
            match self.bus.seek_sink(sink, position) {
                Ok(_) => {
                    self.position_offset = Duration::ZERO;
                    let new_position = sink.get_pos();
                    if let TransportState::Paused(saved) = &mut self.state.transport {
                        *saved = new_position;
                    }
                    tracing::debug!("Seek to {:?} successful", position);
                    return Ok(());
                }
                Err(e) => {
                    tracing::debug!("Direct seek failed: {:?}, will try reload", e);
                }
            }
        } else {
            return Err(PlaybackError::SourceUnavailable(
                "no audio is loaded".to_string(),
            ));
        }

        // Direct seek failed, try reloading the file
        let path = match self.current_path.clone() {
            Some(p) => p,
            None => {
                return Err(PlaybackError::SeekUnsupported(
                    "the streaming source reached end of stream".to_string(),
                ));
            }
        };

        tracing::info!("Attempting reload workaround for seek to {:?}", position);
        let was_playing = self.state.transport == TransportState::Playing;
        let track_gain = self.state.current_track_gain;

        // Decode before tearing down the old sink so a failed reload keeps the
        // current playback alive instead of leaving a sink-less "Playing" state.
        let source = decode_local_source(&path)?;

        if let Some(old_sink) = self.current_sink.take() {
            old_sink.stop();
        }
        let duration = source.total_duration();

        let runtime = self
            .current_runtime
            .clone()
            .unwrap_or_else(|| self.chain.create_runtime());
        self.chain.activate_master(Some(&self.bus));
        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let new_sink = self.paused_sink();
        new_sink.append(processed);

        let seek_failed = if let Err(seek_err) = self.seek_sink(&new_sink, position) {
            tracing::warn!("Seek after reload also failed: {:?}", seek_err);
            true
        } else {
            false
        };

        if was_playing {
            new_sink.play();
        }

        let new_position = new_sink.get_pos();

        self.state.duration = duration.unwrap_or(Duration::ZERO);
        if !was_playing {
            self.set_transport(TransportState::Paused(new_position));
        }

        self.current_sink = Some(new_sink);
        self.current_runtime = Some(runtime);
        self.position_offset = Duration::ZERO;

        if seek_failed {
            Err(PlaybackError::SeekUnsupported(
                "seek is not supported for this format".to_string(),
            ))
        } else {
            Ok(())
        }
    }

    /// Transfer a streaming Sink to the bounded seek worker. No Rodio seek
    /// order is issued on the control actor.
    pub(crate) fn take_streaming_sink_for_seek(
        &mut self,
        position: Duration,
    ) -> PlaybackResult<DetachedStreamingPlayback> {
        if !self.is_streaming {
            return Err(PlaybackError::InvariantViolation(
                "current source is not streaming".to_string(),
            ));
        }
        if self.detached_seek_position.is_some() {
            self.detached_seek_position = Some(position);
            return Err(PlaybackError::Cancelled(
                "streaming seek is already pending".to_string(),
            ));
        }
        self.prepare_seek();
        let sink = self.current_sink.take().ok_or_else(|| {
            PlaybackError::Cancelled("streaming seek is already pending".to_string())
        })?;
        sink.set_speed(1.0);
        self.detached_seek_position = Some(position);
        Ok(DetachedStreamingPlayback {
            sink,
            duration: self.state.duration,
            cache_path: self.current_path.clone(),
            track_gain: self.state.current_track_gain,
        })
    }

    /// Wake the currently installed streaming decoder before its detached
    /// Sink is stopped or replaced.
    pub(crate) fn cancel_current_streaming_reader(&mut self) {
        if let Some(cancellation) = self.current_reader_cancellation.take() {
            cancellation.cancel();
        }
    }

    pub(crate) fn install_preseeked_streaming_source(
        &mut self,
        source: PreparedStreamingSource,
        reader_cancellation: StreamingReaderCancellation,
        duration: Duration,
        cache_path: Option<PathBuf>,
        position: Duration,
        track_gain: f32,
    ) -> PlaybackResult<()> {
        let anchors = self.anchors();
        let ramp = self.ramp;
        let paused =
            matches!(self.state.transport, TransportState::Paused(_)) || self.waiting_for_buffer();
        self.stop();
        if !reader_cancellation.activate() {
            return Err(PlaybackError::InvariantViolation(
                "streaming seek reader could not acquire retained-window demand".to_string(),
            ));
        }
        self.chain.refresh_eq_coefficients();
        let runtime = self.chain.create_runtime();
        if anchors.0 == self.chain.automix_revision() {
            runtime.set_automix_gains(anchors.1);
        }
        self.chain.activate_master(Some(&self.bus));
        let source = source.with_starvation_stats(runtime.starvation_stats());
        let processed = self.chain.apply(source, track_gain, runtime.clone());
        let sink = if paused {
            if let TransportRamp::ResumeAfterBuffer { fade_in } = ramp {
                self.defer_resume(fade_in);
            }
            self.paused_sink()
        } else {
            if let TransportRamp::ResumeAfterSeek { fade_in } = ramp {
                self.start_transport(fade_in);
            }
            Sink::connect_new(&self.bus.mixer)
        };
        sink.append(processed);
        let transport = if paused {
            TransportState::Paused(position)
        } else {
            TransportState::Playing
        };
        self.install(transport, duration, track_gain);
        self.current_sink = Some(sink);
        self.current_path = cache_path;
        self.current_runtime = Some(runtime);
        self.current_reader_cancellation = Some(reader_cancellation);
        self.is_streaming = true;
        self.detached_seek_position = None;
        self.position_offset = position;
        Ok(())
    }

    /// Get current playback info
    pub fn get_info(&self) -> PlaybackInfo {
        let (status, position) = match self.state.transport {
            TransportState::Stopped => (PlaybackStatus::Stopped, Duration::ZERO),
            TransportState::Playing => (
                PlaybackStatus::Playing,
                self.current_sink
                    .as_ref()
                    .map_or(Duration::ZERO, |sink| self.sink_position(sink)),
            ),
            TransportState::Paused(position) => (PlaybackStatus::Paused, position),
        };
        PlaybackInfo {
            status,
            position: self.detached_seek_position.unwrap_or(position),
            duration: self.state.duration,
            volume: self.state.volume,
        }
    }

    /// Whether the current source has been fully decoded.
    ///
    /// Only the sample-driven end signal counts. Metadata duration is never
    /// used here: it can be shorter than the real audio (which would cut the
    /// tail) and a longer value is already covered by the end signal.
    pub fn is_finished(&self) -> bool {
        self.current_sink.is_some()
            && self
                .current_runtime
                .as_ref()
                .is_some_and(PlaybackProcessingRuntime::natural_end_reached)
    }

    /// A fade-out pause is still ramping and has not paused the sink yet.
    pub(crate) fn has_pending_pause(&self) -> bool {
        self.ramp == TransportRamp::Pausing
    }

    /// The streaming decoder gate is emitting silence for the current sink.
    pub(crate) fn starvation_engaged(&self) -> bool {
        self.current_sink.is_some()
            && self
                .current_runtime
                .as_ref()
                .is_some_and(PlaybackProcessingRuntime::starvation_engaged)
    }

    /// User-visible position of `sink`, excluding silence the streaming gate
    /// inserted while the retained window was empty.
    fn sink_position(&self, sink: &Sink) -> Duration {
        let gated = self.current_runtime.as_ref().map_or(
            Duration::ZERO,
            PlaybackProcessingRuntime::starvation_gated_duration,
        );
        self.position_offset
            .saturating_add(sink.get_pos())
            .saturating_sub(gated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automix::{AdvancedAutomation, ScheduleGroup};

    fn headless() -> (AudioPlayer, impl Source<Item = f32>) {
        let chain = AudioProcessingChain::new();
        let (bus, output) = chain.master(
            rodio::ChannelCount::new(1).unwrap(),
            rodio::SampleRate::new(48000).unwrap(),
        );
        let device = AudioDevice {
            id: String::new(),
            name: String::new(),
            is_default: true,
        };
        (
            AudioPlayer::from_master(chain, bus, None, device, PlayerState::default()),
            output,
        )
    }

    fn promote(player: &mut AudioPlayer, level: f32, transition: TransitionDirective) {
        let runtime = player.chain.create_runtime();
        let source = rodio::buffer::SamplesBuffer::new(
            rodio::ChannelCount::new(1).unwrap(),
            rodio::SampleRate::new(48000).unwrap(),
            vec![level; 48000 * 6],
        );
        let sink = player.paused_sink();
        sink.append(player.chain.apply(source, 1.0, runtime.clone()));
        player
            .play_preloaded_sink(
                sink,
                Duration::from_secs(6),
                PathBuf::new(),
                false,
                false,
                1.0,
                runtime,
                None,
                None,
                transition,
                None,
            )
            .unwrap();
    }

    #[test]
    fn manual_preload_never_overlaps_even_when_automix_is_enabled() {
        for enabled in [false, true] {
            let (mut player, mut output) = headless();
            player.chain.set_automix(enabled);
            promote(
                &mut player,
                0.25,
                TransitionDirective::manual(ScheduleGroup(1)),
            );
            assert_eq!(output.nth(1000), Some(0.25));
            promote(
                &mut player,
                -0.5,
                TransitionDirective::manual(ScheduleGroup(2)),
            );
            assert!(player.outgoing_transition.is_none());
            assert_eq!(output.nth(1000), Some(-0.5));
        }
    }

    #[test]
    fn repeated_pause_does_not_restart_fade_or_move_the_frozen_clock() {
        let (mut player, mut output) = headless();
        promote(
            &mut player,
            0.25,
            TransitionDirective::manual(ScheduleGroup(1)),
        );
        output.nth(1000);
        player.pause_with_fade(true);
        output.nth(8000);
        player.pause_with_fade(true);
        output.nth(7000);
        assert!(player.poll_pending_pause());
        let frozen = player.get_info().position;
        player.pause_with_fade(true);
        assert!(!player.has_pending_pause());
        assert!(!player.resume_after_buffer());
        assert_eq!(output.nth(1000), Some(0.0));
        assert_eq!(player.get_info().position, frozen);
        assert_eq!(player.get_info().status, PlaybackStatus::Paused);
    }

    #[test]
    fn pause_while_buffering_cancels_both_automatic_and_requested_resume() {
        for deferred in [false, true] {
            let (mut player, mut output) = headless();
            promote(
                &mut player,
                0.25,
                TransitionDirective::manual(ScheduleGroup(1)),
            );
            output.nth(1000);
            player.pause_sinks();
            if deferred {
                player.defer_resume(true);
            }
            player.pause_with_fade(true);
            assert!(!player.has_pending_pause());
            assert!(!player.resume_after_buffer());
            assert_eq!(output.nth(1000), Some(0.0));
            assert_eq!(player.get_info().status, PlaybackStatus::Paused);
        }
    }

    #[test]
    fn detached_seek_uses_latest_transport_instead_of_worker_snapshot() {
        for resume in [false, true] {
            let (mut player, mut output) = headless();
            promote(
                &mut player,
                0.25,
                TransitionDirective::manual(ScheduleGroup(1)),
            );
            player.is_streaming = true;
            output.nth(1000);
            if resume {
                player.pause_with_fade(true);
            }
            let detached = player
                .take_streaming_sink_for_seek(Duration::from_secs(1))
                .unwrap();
            detached.sink.stop();
            assert_eq!(player.get_info().status == PlaybackStatus::Paused, resume);
            let target = Duration::from_secs(2);
            assert!(player.take_streaming_sink_for_seek(target).is_err());
            if resume {
                player.resume_with_fade(true);
            } else {
                player.pause_with_fade(true);
            }
            assert_eq!(player.get_info().position, target);
            let mut wav = b"RIFF\x24\x20\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x80\xbb\x00\x00\x00\x77\x01\x00\x02\x00\x10\x00data\x00\x20\x00\x00".to_vec();
            wav.resize(44 + 8192, 0);
            let shared = SharedBuffer::new(wav.len() as u64);
            shared.append(&wav);
            shared.mark_complete();
            let buffer = StreamingBuffer::new(shared);
            let cancellation = buffer.reader_cancellation();
            let source = prepare_streaming_source(buffer).unwrap();
            player
                .install_preseeked_streaming_source(
                    source,
                    cancellation,
                    detached.duration,
                    detached.cache_path,
                    target,
                    detached.track_gain,
                )
                .unwrap();
            assert_eq!(player.current_sink.as_ref().unwrap().is_paused(), !resume);
            assert_eq!(player.get_info().status == PlaybackStatus::Playing, resume);
            assert_eq!(player.get_info().position, target);
        }
    }

    #[test]
    fn pause_freezes_both_sinks_and_resume_preserves_transition_envelopes() {
        let (mut player, mut output) = headless();
        player.chain.set_automix(true);
        player.sync_effects(None);
        promote(
            &mut player,
            0.4,
            TransitionDirective::manual(ScheduleGroup(1)),
        );
        output.nth(1000);
        let mut plan = TransitionDirective::baseline_natural(ScheduleGroup(2));
        plan.revision = player.chain.automix_revision();
        promote(&mut player, 0.2, plan);
        output.nth(24000);
        player.pause_with_fade(true);
        assert_eq!(output.nth(15000), Some(0.0));
        assert!(player.poll_pending_pause());
        assert!(player.current_sink.as_ref().unwrap().is_paused());
        assert!(
            player
                .outgoing_transition
                .as_ref()
                .unwrap()
                .sink
                .is_paused()
        );
        let frozen = player.get_info().position;
        assert_eq!(output.nth(48000), Some(0.0));
        assert_eq!(player.get_info().position, frozen);
        player.resume_with_fade(false);
        let mixed = output.nth(1000).unwrap();
        assert!(mixed > 0.4 && mixed < 0.45, "{mixed}");
        player.chain.set_automix(false);
        player.sync_effects(None);
        assert_eq!(player.chain.effects().phase, TransitionPhase::Releasing);
        output.nth(4800);
        assert!(player.poll_transition());
        assert_eq!(output.nth(500), Some(0.2));
    }

    #[test]
    fn active_automix_releases_speed_bass_and_both_gain_targets_when_disabled() {
        let (mut player, mut output) = headless();
        player.chain.set_automix(true);
        player.sync_effects(None);
        promote(
            &mut player,
            0.2,
            TransitionDirective::manual(ScheduleGroup(1)),
        );
        output.nth(1000);
        let mut plan = TransitionDirective::baseline_natural(ScheduleGroup(2));
        plan.kind = TransitionKind::Automix;
        plan.revision = player.chain.automix_revision();
        plan.automation = AdvancedAutomation {
            rate: 1.02,
            gain_db: -4.0,
            bass_swap: true,
        };
        promote(&mut player, 0.3, plan);
        player.sync_effects(None);
        let effects = player.chain.effects();
        assert_eq!(effects.phase, TransitionPhase::Automix);
        assert_eq!(effects.rate, Some(1.02));
        assert!(effects.bass_swap);
        assert!((effects.gain_db + 4.0).abs() < 1e-4);
        player.chain.set_automix(false);
        player.sync_effects(None);
        output.nth(6000);
        assert!(player.poll_transition());
        player.sync_effects(None);
        let effects = player.chain.effects();
        assert_eq!(effects.phase, TransitionPhase::Idle);
        assert_eq!(effects.rate, Some(1.0));
        assert!(!effects.bass_swap);
        assert_eq!(player.anchors().1, [0.0; 2]);
    }

    #[test]
    fn buffered_resume_reopens_the_master_after_a_completed_pause() {
        for fade_in in [false, true] {
            let (mut player, mut output) = headless();
            promote(
                &mut player,
                0.25,
                TransitionDirective::manual(ScheduleGroup(1)),
            );
            output.nth(1000);
            player.pause_with_fade(true);
            output.nth(15000);
            assert!(player.poll_pending_pause());
            player.defer_resume(fade_in);
            assert_eq!(output.nth(1000), Some(0.0));
            assert!(player.resume_after_buffer());
            let early = output.nth(1000).unwrap();
            assert_eq!(early < 0.25, fade_in);
            assert_eq!(output.nth(15000), Some(0.25));
        }
    }

    #[test]
    fn interrupted_manual_fade_recovers_without_touching_track_gain() {
        let (mut player, mut output) = headless();
        promote(
            &mut player,
            0.4,
            TransitionDirective::manual(ScheduleGroup(1)),
        );
        output.nth(1000);
        assert!(player.begin_switch_fade());
        assert!(!player.begin_switch_fade());
        assert!(output.nth(7200).unwrap() < 0.1);
        assert!(!player.switch_fade_complete());
        player.undo_switch_fade();
        assert!(!player.switching());
        assert_eq!(output.nth(14500), Some(0.4));
        assert!(player.begin_switch_fade());
        assert_eq!(output.nth(14500), Some(0.0));
        assert!(player.switch_fade_complete());
        promote(
            &mut player,
            -0.2,
            TransitionDirective::manual(ScheduleGroup(2)),
        );
        assert_eq!(output.nth(500), Some(-0.2));
    }

    #[test]
    fn recovered_loudness_anchors_require_the_same_policy_revision() {
        let (mut player, _output) = headless();
        player.chain.set_automix(true);
        player.sync_effects(None);
        promote(
            &mut player,
            0.4,
            TransitionDirective::manual(ScheduleGroup(1)),
        );
        let snapshot = (player.chain.automix_revision(), [-3.0, 2.0]);
        player.restore_anchors(snapshot);
        let (_, gains) = player.anchors();
        assert!((gains[0] + 3.0).abs() < 1e-4 && (gains[1] - 2.0).abs() < 1e-4);
        player.chain.set_automix(false);
        player.chain.set_automix(true);
        player.sync_effects(None);
        player.restore_anchors(snapshot);
        assert_eq!(player.anchors().1, [0.0; 2]);
    }

    #[test]
    fn master_volume_and_peak_protection_apply_to_the_sum() {
        let (mut player, mut output) = headless();
        assert_eq!(output.next(), Some(0.0));
        for _ in 0..2 {
            player.bus.mixer.add(rodio::buffer::SamplesBuffer::new(
                rodio::ChannelCount::new(1).unwrap(),
                rodio::SampleRate::new(48000).unwrap(),
                vec![0.75; 5000],
            ));
        }
        let peak = output.nth(500).unwrap();
        assert!(peak > 0.9 && peak <= 1.0);
        player.set_volume(0.5);
        assert_eq!(output.nth(500), Some(0.75));
        player.set_volume(0.0);
        assert_eq!(output.nth(500), Some(0.0));
    }

    #[test]
    fn eq_bypass_includes_preamp_without_forgetting_its_setting() {
        let (player, mut output) = headless();
        player.chain.set_preamp(6.0);
        player.bus.mixer.add(rodio::buffer::SamplesBuffer::new(
            rodio::ChannelCount::new(1).unwrap(),
            rodio::SampleRate::new(48000).unwrap(),
            vec![0.25; 10000],
        ));
        assert_eq!(output.nth(1000), Some(0.25));
        for enabled in [true, false, true] {
            player.chain.set_equalizer_enabled(enabled);
            let actual = output.nth(1500).unwrap();
            let expected = if enabled {
                0.25 * 10.0_f32.powf(0.3)
            } else {
                0.25
            };
            assert!((actual - expected).abs() < 1e-5);
        }
    }

    #[test]
    fn streaming_preparation_rejects_missing_validated_length_without_waiting() {
        let shared = crate::streaming::SharedBuffer::new(0);
        let started = std::time::Instant::now();
        let error = match prepare_streaming_source(StreamingBuffer::new(shared)) {
            Ok(_) => panic!("source without validated length must be rejected"),
            Err(error) => error,
        };

        assert!(matches!(error, PlaybackError::UnsupportedStreaming(_)));
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn scheduler_late_fallback_does_not_seek_the_automix_entry() {
        let group = ScheduleGroup(9);
        let transition = TransitionDirective {
            revision: 1,
            fallback: None,
            kind: TransitionKind::Automix,
            duration: Duration::from_secs(3),
            entry: Duration::from_secs(12),
            expected_exit: Some(Duration::from_secs(20)),
            group,
            automation: AdvancedAutomation {
                rate: 1.02,
                gain_db: 3.0,
                bass_swap: true,
            },
        };
        let mut seek_calls = 0;
        let resolved =
            prepare_transition_for_handoff(transition, Duration::from_millis(21_501), |_| {
                seek_calls += 1;
                true
            });

        assert_eq!(seek_calls, 0);
        assert_eq!(resolved.fallback, Some(TransitionFallback::Late));
        assert_eq!(resolved.kind, TransitionKind::BaselineNatural);
    }

    #[test]
    fn entry_seek_failure_falls_back_before_advanced_automation() {
        let group = ScheduleGroup(10);
        let transition = TransitionDirective {
            revision: 1,
            fallback: None,
            kind: TransitionKind::Automix,
            duration: Duration::from_secs(3),
            entry: Duration::from_secs(12),
            expected_exit: Some(Duration::from_secs(20)),
            group,
            automation: AdvancedAutomation {
                rate: 1.02,
                gain_db: 3.0,
                bass_swap: true,
            },
        };
        let resolved =
            prepare_transition_for_handoff(transition, Duration::from_secs(20), |_| false);

        assert_eq!(
            resolved.fallback,
            Some(TransitionFallback::EntryUnavailable)
        );
        assert_eq!(resolved.kind, TransitionKind::BaselineNatural);
    }
}

/// Classified playback error types for UI display
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackError {
    Cancelled(String),
    FileNotFound(String),
    UnsupportedStreaming(String),
    UnhealthyPreload(String),
    UnsupportedFormat(String),
    NetworkError(String),
    IoError(String),
    DecodeError(String),
    StreamingFailed(String),
    DeviceUnavailable(String),
    ControlUnavailable(String),
    SourceUnavailable(String),
    SeekUnsupported(String),
    InvariantViolation(String),
}

impl std::fmt::Display for PlaybackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlaybackError::Cancelled(m) => write!(f, "Playback cancelled: {}", m),
            PlaybackError::FileNotFound(m) => write!(f, "File not found: {}", m),
            PlaybackError::UnsupportedStreaming(m) => write!(f, "Unsupported streaming: {}", m),
            PlaybackError::UnhealthyPreload(m) => write!(f, "Unhealthy preload: {}", m),
            PlaybackError::UnsupportedFormat(m) => write!(f, "Unsupported format: {}", m),
            PlaybackError::NetworkError(m) => write!(f, "Network error: {}", m),
            PlaybackError::IoError(m) => write!(f, "IO error: {}", m),
            PlaybackError::DecodeError(m) => write!(f, "Decode error: {}", m),
            PlaybackError::StreamingFailed(m) => write!(f, "Streaming failed: {}", m),
            PlaybackError::DeviceUnavailable(m) => write!(f, "Audio device unavailable: {}", m),
            PlaybackError::ControlUnavailable(m) => write!(f, "Audio control unavailable: {}", m),
            PlaybackError::SourceUnavailable(m) => write!(f, "Audio source unavailable: {}", m),
            PlaybackError::SeekUnsupported(m) => write!(f, "Seek unsupported: {}", m),
            PlaybackError::InvariantViolation(m) => write!(f, "Audio invariant violated: {}", m),
        }
    }
}

impl std::error::Error for PlaybackError {}

impl PlaybackError {
    pub const fn code(&self) -> rustle_application::error::ErrorCode {
        match self {
            Self::Cancelled(_) => rustle_application::error::ErrorCode::OperationCancelled,
            Self::FileNotFound(_) | Self::SourceUnavailable(_) | Self::UnhealthyPreload(_) => {
                rustle_application::error::ErrorCode::AudioSourceUnavailable
            }
            Self::UnsupportedStreaming(_) => {
                rustle_application::error::ErrorCode::ProtocolUnsupported
            }
            Self::UnsupportedFormat(_) | Self::SeekUnsupported(_) => {
                rustle_application::error::ErrorCode::MediaUnsupportedFormat
            }
            Self::NetworkError(_) => rustle_application::error::ErrorCode::NetworkRequestFailed,
            Self::IoError(_) => rustle_application::error::ErrorCode::MediaReadFailed,
            Self::DecodeError(_) => rustle_application::error::ErrorCode::AudioDecodeFailed,
            Self::StreamingFailed(_) => rustle_application::error::ErrorCode::AudioStreamingFailed,
            Self::DeviceUnavailable(_) => {
                rustle_application::error::ErrorCode::AudioDeviceUnavailable
            }
            Self::ControlUnavailable(_) => {
                rustle_application::error::ErrorCode::AudioControlUnavailable
            }
            Self::InvariantViolation(_) => rustle_application::error::ErrorCode::InvariantViolation,
        }
    }
}

impl From<PlaybackError> for rustle_application::error::AppError {
    fn from(error: PlaybackError) -> Self {
        let code = error.code();
        rustle_application::error::AppError::with_source(code, code.default_summary(), error)
    }
}

#[cfg(test)]
mod error_tests {
    use super::*;

    #[test]
    fn every_playback_error_variant_has_a_stable_application_code() {
        use rustle_application::error::ErrorCode;

        let cases = [
            (
                PlaybackError::Cancelled("cancelled".into()),
                ErrorCode::OperationCancelled,
            ),
            (
                PlaybackError::FileNotFound("missing".into()),
                ErrorCode::AudioSourceUnavailable,
            ),
            (
                PlaybackError::UnsupportedStreaming("range".into()),
                ErrorCode::ProtocolUnsupported,
            ),
            (
                PlaybackError::UnhealthyPreload("preload".into()),
                ErrorCode::AudioSourceUnavailable,
            ),
            (
                PlaybackError::UnsupportedFormat("codec".into()),
                ErrorCode::MediaUnsupportedFormat,
            ),
            (
                PlaybackError::NetworkError("timeout".into()),
                ErrorCode::NetworkRequestFailed,
            ),
            (
                PlaybackError::IoError("cache".into()),
                ErrorCode::MediaReadFailed,
            ),
            (
                PlaybackError::DecodeError("packet".into()),
                ErrorCode::AudioDecodeFailed,
            ),
            (
                PlaybackError::StreamingFailed("stream".into()),
                ErrorCode::AudioStreamingFailed,
            ),
            (
                PlaybackError::DeviceUnavailable("device".into()),
                ErrorCode::AudioDeviceUnavailable,
            ),
            (
                PlaybackError::ControlUnavailable("queue".into()),
                ErrorCode::AudioControlUnavailable,
            ),
            (
                PlaybackError::SourceUnavailable("source".into()),
                ErrorCode::AudioSourceUnavailable,
            ),
            (
                PlaybackError::SeekUnsupported("seek".into()),
                ErrorCode::MediaUnsupportedFormat,
            ),
            (
                PlaybackError::InvariantViolation("state".into()),
                ErrorCode::InvariantViolation,
            ),
        ];

        for (error, expected) in cases {
            assert_eq!(error.code(), expected, "unexpected mapping for {error:?}");
        }
    }
}
