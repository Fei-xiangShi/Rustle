//! Real-time audio spectrum analyzer
//!
//! Provides FFT-based frequency spectrum analysis with:
//! - 8192-point bass FFT below ~300 Hz and 4096-point FFT above it
//! - Logarithmic frequency scale (20Hz - 20kHz)
//! - dB scale with decay smoothing
//! - RMS level metering
//!
//! ## Threading
//!
//! The output callback only copies left/right samples into a fixed,
//! preallocated ring of atomics: no locks, no allocation, no FFT. The FFT,
//! windowing and smoothing run lazily on the reader (UI) side when a value is
//! requested, averaging at most 60 updates per second of continuous audio.

use parking_lot::Mutex;
use rodio::Source;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

/// FFT size - 4096 gives ~11.7Hz resolution at 48kHz
pub const FFT_SIZE: usize = 4096;
const BASS_SIZE: usize = FFT_SIZE * 2;
const BASS_BARS: usize = 50;

/// Number of spectrum bars for visualization
pub const SPECTRUM_BARS: usize = 128;

/// Minimum frequency (Hz)
const MIN_FREQ: f32 = 20.0;

/// Maximum frequency (Hz)
const MAX_FREQ: f32 = 20000.0;

/// Frames retained by the lock-free capture ring. Twice the FFT window so the
/// writer can never lap the window the reader is copying.
const RING_FRAMES: usize = BASS_SIZE * 2;

/// Audio frames that correspond to one smoothing step. The original analyzer
/// smoothed once per 50%-overlap FFT hop; smoothing is normalized to this
/// hop so the visual decay speed does not depend on the UI refresh rate.
const SMOOTHING_HOP_FRAMES: f32 = (FFT_SIZE / 2) as f32;

/// Minimum post-reset frames before a spectrum is computed.
const MIN_ANALYSIS_FRAMES: u64 = (FFT_SIZE / 4) as u64;

const ANALYSIS_HZ: u64 = 60;

static HANN: LazyLock<[f32; BASS_SIZE]> = LazyLock::new(|| {
    std::array::from_fn(|index| {
        let phase = std::f32::consts::TAU * index as f32 / BASS_SIZE as f32;
        0.5 * (1.0 - phase.cos())
    })
});

#[derive(Clone, Copy)]
enum Band {
    Peak { start: usize, end: usize },
    Interpolate { upper: usize, weight: f32 },
    Silent,
}

impl Band {
    fn plan<const COUNT: usize>(sample_rate: u32, size: usize) -> [Self; COUNT] {
        let spacing = sample_rate as f32 / size as f32;
        let boundary = |freq: f32| ((freq / spacing).ceil() as usize).clamp(1, size / 2);
        let first = boundary(MIN_FREQ);
        let mut start = first;
        let mut low = MIN_FREQ;
        std::array::from_fn(|index| {
            let fraction = (index + 1) as f32 / SPECTRUM_BARS as f32;
            let high = MIN_FREQ * (MAX_FREQ / MIN_FREQ).powf(fraction);
            let end = boundary(high);
            let band = if start < end {
                Self::Peak { start, end }
            } else if start == size / 2 || start as f32 * spacing > MAX_FREQ {
                Self::Silent
            } else if start == first {
                Self::Peak {
                    start,
                    end: start + 1,
                }
            } else {
                let center = (low * high).sqrt();
                let weight = center / spacing - (start - 1) as f32;
                Self::Interpolate {
                    upper: start,
                    weight,
                }
            };
            start = end;
            low = high;
            band
        })
    }

    fn magnitude(self, bins: &[microfft::Complex32]) -> f32 {
        let peak = match self {
            Self::Peak { start, end } => bins[start..end]
                .iter()
                .map(|bin| bin.norm_sqr())
                .fold(0.0, f32::max)
                .sqrt(),
            Self::Interpolate { upper, weight } => {
                let lower = bins[upper - 1].norm_sqr().sqrt();
                lower + weight * (bins[upper].norm_sqr().sqrt() - lower)
            }
            Self::Silent => 0.0,
        };
        peak / (FFT_SIZE as f32).sqrt()
    }
}

/// Audio analysis data shared between audio thread and UI
#[derive(Clone)]
pub struct AudioAnalysisData {
    capture: Arc<CaptureRing>,
    reader: Arc<Mutex<AnalysisReader>>,
    enabled: Arc<AtomicBool>,
    sample_rate: Arc<AtomicU32>,
    decay_bits: Arc<AtomicU32>,
    reset_generation: Arc<AtomicU32>,
    /// Capture position at the latest reset; earlier frames are stale.
    reset_floor: Arc<AtomicU64>,
}

/// Single-producer capture of the most recent left/right frames.
struct CaptureRing {
    left: Box<[AtomicU32]>,
    right: Box<[AtomicU32]>,
    /// Total frames written; the next frame lands at `frames % RING_FRAMES`.
    frames: AtomicU64,
}

impl CaptureRing {
    fn new() -> Self {
        let slots = || {
            (0..RING_FRAMES)
                .map(|_| AtomicU32::new(0.0_f32.to_bits()))
                .collect::<Vec<_>>()
                .into_boxed_slice()
        };
        Self {
            left: slots(),
            right: slots(),
            frames: AtomicU64::new(0),
        }
    }

    /// Real-time safe: two relaxed stores and one release store per frame.
    fn push_frame(&self, left: f32, right: f32) {
        let frame = self.frames.load(Ordering::Relaxed);
        let slot = (frame % RING_FRAMES as u64) as usize;
        self.left[slot].store(left.to_bits(), Ordering::Relaxed);
        self.right[slot].store(right.to_bits(), Ordering::Relaxed);
        self.frames.store(frame + 1, Ordering::Release);
    }

    fn frames(&self) -> u64 {
        self.frames.load(Ordering::Acquire)
    }

    /// Copy the `count` frames that end at `end` (exclusive).
    fn copy_window(&self, end: u64, count: usize, left: &mut Vec<f32>, right: &mut Vec<f32>) {
        left.clear();
        right.clear();
        let start = end.saturating_sub(count as u64);
        for frame in start..end {
            let slot = (frame % RING_FRAMES as u64) as usize;
            left.push(f32::from_bits(self.left[slot].load(Ordering::Relaxed)));
            right.push(f32::from_bits(self.right[slot].load(Ordering::Relaxed)));
        }
    }
}

/// Reader-side analysis state. Only ever locked by consumers, never by the
/// output callback.
struct AnalysisReader {
    left_rms: f32,
    right_rms: f32,
    spectrum_db: [f32; SPECTRUM_BARS],
    /// Capture position consumed by the last computation.
    analyzed_frames: u64,
    analysis_phase: u64,
    /// Frames written before the last observed reset are ignored.
    floor_frames: u64,
    reset_generation: u32,
    left_scratch: Vec<f32>,
    right_scratch: Vec<f32>,
    fft: Box<[f32; FFT_SIZE]>,
    bass_fft: Box<[f32; BASS_SIZE]>,
    bass_bands: [Band; BASS_BARS],
    bands: [Band; SPECTRUM_BARS],
    planned_rate: u32,
}

impl AnalysisReader {
    fn new() -> Self {
        Self {
            left_rms: 0.0,
            right_rms: 0.0,
            spectrum_db: [-60.0; SPECTRUM_BARS],
            analyzed_frames: 0,
            analysis_phase: 0,
            floor_frames: 0,
            reset_generation: 0,
            left_scratch: Vec::with_capacity(BASS_SIZE),
            right_scratch: Vec::with_capacity(BASS_SIZE),
            fft: Box::new([0.0; FFT_SIZE]),
            bass_fft: Box::new([0.0; BASS_SIZE]),
            bass_bands: [Band::Silent; BASS_BARS],
            bands: [Band::Silent; SPECTRUM_BARS],
            planned_rate: 0,
        }
    }

    fn clear(&mut self) {
        self.analysis_phase = 0;
        self.left_rms = 0.0;
        self.right_rms = 0.0;
        self.spectrum_db.fill(-60.0);
    }
}

impl AudioAnalysisData {
    /// Create new audio analysis data
    pub fn new() -> Self {
        Self {
            capture: Arc::new(CaptureRing::new()),
            reader: Arc::new(Mutex::new(AnalysisReader::new())),
            enabled: Arc::new(AtomicBool::new(false)),
            sample_rate: Arc::new(AtomicU32::new(48000)),
            decay_bits: Arc::new(AtomicU32::new(0.85_f32.to_bits())),
            reset_generation: Arc::new(AtomicU32::new(0)),
            reset_floor: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn visualization_snapshot(&self) -> ([f32; 2], [f32; SPECTRUM_BARS]) {
        self.refreshed(|reader| ([reader.left_rms, reader.right_rms], reader.spectrum_db))
    }

    /// Get left channel RMS level (0.0 to 1.0)
    pub fn left_rms(&self) -> f32 {
        self.refreshed(|reader| reader.left_rms)
    }

    /// Get right channel RMS level (0.0 to 1.0)
    pub fn right_rms(&self) -> f32 {
        self.refreshed(|reader| reader.right_rms)
    }

    /// Get spectrum data in dB (SPECTRUM_BARS values, -60 to +12 dB range)
    pub fn spectrum_db(&self) -> [f32; SPECTRUM_BARS] {
        self.refreshed(|reader| reader.spectrum_db)
    }

    /// Get sample rate
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate.load(Ordering::Acquire)
    }

    /// Set decay factor (0.0 = instant, 0.99 = very slow)
    pub fn set_decay(&self, decay: f32) {
        self.decay_bits
            .store(decay.clamp(0.0, 0.99).to_bits(), Ordering::Release);
    }

    /// Enable or disable sample capture in the audio callback.
    pub fn set_enabled(&self, enabled: bool) {
        let was_enabled = self.enabled.swap(enabled, Ordering::AcqRel);
        if was_enabled != enabled {
            self.reset();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    /// Reset analysis data (call when playback stops or seeks).
    ///
    /// Lock-free: safe to call from the output callback. The reader drops
    /// its smoothing state and every frame captured before it observes the
    /// new generation.
    pub fn reset(&self) {
        self.reset_floor
            .store(self.capture.frames(), Ordering::Release);
        self.reset_generation.fetch_add(1, Ordering::AcqRel);
    }

    fn decay(&self) -> f32 {
        f32::from_bits(self.decay_bits.load(Ordering::Acquire))
    }

    /// Bring the reader up to date with captured audio, then project a value.
    fn refreshed<T>(&self, project: impl FnOnce(&AnalysisReader) -> T) -> T {
        let mut reader = self.reader.lock();
        let generation = self.reset_generation.load(Ordering::Acquire);
        let end = self.capture.frames();
        if reader.reset_generation != generation {
            let floor = self.reset_floor.load(Ordering::Acquire).min(end);
            reader.reset_generation = generation;
            reader.floor_frames = floor;
            reader.analyzed_frames = floor;
            reader.clear();
        }
        if !self.is_enabled() {
            reader.clear();
            reader.analyzed_frames = end;
            return project(&reader);
        }
        let available = end.saturating_sub(reader.floor_frames);
        let advanced = end.saturating_sub(reader.analyzed_frames);
        let rate = self.sample_rate();
        let first = reader.analyzed_frames == reader.floor_frames || reader.planned_rate != rate;
        let phase = reader.analysis_phase + advanced * ANALYSIS_HZ;
        if available >= MIN_ANALYSIS_FRAMES && advanced > 0 && (first || phase >= u64::from(rate)) {
            reader.analysis_phase = if first { 0 } else { phase % u64::from(rate) };
            if reader.planned_rate != rate {
                reader.bands = Band::plan(rate, FFT_SIZE);
                reader.bass_bands = Band::plan(rate, BASS_SIZE);
                reader.planned_rate = rate;
            }
            let window = (available.min(BASS_SIZE as u64)) as usize;
            self.analyze(&mut reader, end, window, advanced);
        }
        project(&reader)
    }

    fn analyze(&self, reader: &mut AnalysisReader, end: u64, window: usize, advanced: u64) {
        let mut left = std::mem::take(&mut reader.left_scratch);
        let mut right = std::mem::take(&mut reader.right_scratch);
        self.capture.copy_window(end, window, &mut left, &mut right);
        reader.analyzed_frames = end;

        // Normalize per-hop smoothing to the amount of new audio.
        let steps = (advanced as f32 / SMOOTHING_HOP_FRAMES).max(0.0);
        let rms_keep = 0.7_f32.powf(steps);
        let rms_frames = left.len().clamp(1, FFT_SIZE / 2);
        let rms = |samples: &[f32]| {
            let tail = &samples[samples.len().saturating_sub(rms_frames)..];
            let sum_sq: f32 = tail.iter().map(|sample| sample * sample).sum();
            (sum_sq / tail.len().max(1) as f32).sqrt().min(1.0)
        };
        reader.left_rms = reader.left_rms * rms_keep + rms(&left) * (1.0 - rms_keep);
        reader.right_rms = reader.right_rms * rms_keep + rms(&right) * (1.0 - rms_keep);

        let start = window.saturating_sub(FFT_SIZE);
        let offset = FFT_SIZE.saturating_sub(window);
        reader.fft[..offset].fill(0.0);
        let hann = &*HANN;
        for (index, (&left, &right)) in left[start..].iter().zip(&right[start..]).enumerate() {
            reader.fft[offset + index] =
                (left + right) * 0.5 * hann[(offset + index) * (BASS_SIZE / FFT_SIZE)];
        }
        let bins = microfft::real::rfft_4096(&mut reader.fft);
        let bass_mix = window.saturating_sub(BASS_SIZE / 2) as f32 / (BASS_SIZE / 2) as f32;
        let bass = (bass_mix > 0.0).then(|| {
            let offset = BASS_SIZE - window;
            reader.bass_fft[..offset].fill(0.0);
            for (index, (&left, &right)) in left.iter().zip(&right).enumerate() {
                reader.bass_fft[offset + index] = (left + right) * 0.5 * hann[offset + index];
            }
            microfft::real::rfft_8192(&mut reader.bass_fft)
        });
        let decay = self.decay().powf(steps);
        let attack_keep = 0.3_f32.powf(steps.min(1.0));
        for (index, bar) in reader.spectrum_db.iter_mut().enumerate() {
            let magnitude = if let Some(bass) = bass.as_deref()
                && index < BASS_BARS
            {
                let long =
                    reader.bass_bands[index].magnitude(bass) * (FFT_SIZE as f32 / BASS_SIZE as f32);
                if bass_mix < 1.0 {
                    long * bass_mix + reader.bands[index].magnitude(bins) * (1.0 - bass_mix)
                } else {
                    long
                }
            } else {
                reader.bands[index].magnitude(bins)
            };
            let db = if magnitude > 0.0 {
                (20.0 * magnitude.log10()).clamp(-60.0, 12.0)
            } else {
                -60.0
            };
            let keep = if db > *bar { attack_keep } else { decay };
            *bar = *bar * keep + db * (1.0 - keep);
        }

        reader.left_scratch = left;
        reader.right_scratch = right;
    }
}

impl Default for AudioAnalysisData {
    fn default() -> Self {
        Self::new()
    }
}

/// Audio analyzer source wrapper
pub struct AnalyzingSource<S>
where
    S: Source<Item = f32>,
{
    source: S,
    analysis: AudioAnalysisData,
    /// Channel index of the next interleaved sample.
    current_channel: u16,
    frame_channels: u16,
    /// Left sample of the frame being assembled.
    pending_left: f32,
}

impl<S> AnalyzingSource<S>
where
    S: Source<Item = f32>,
{
    /// Create a new analyzing source
    pub fn new(source: S, analysis: AudioAnalysisData) -> Self {
        analysis
            .sample_rate
            .store(source.sample_rate().get(), Ordering::Release);
        Self {
            frame_channels: source.channels().get(),
            source,
            analysis,
            current_channel: 0,
            pending_left: 0.0,
        }
    }

    fn capture(&mut self, sample: f32) {
        match self.current_channel {
            0 if self.frame_channels == 1 => self.analysis.capture.push_frame(sample, sample),
            0 => self.pending_left = sample,
            1 => self.analysis.capture.push_frame(self.pending_left, sample),
            _ => {}
        }
    }
}

impl<S> Iterator for AnalyzingSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let sample = self.source.next()?;
        if self.current_channel == 0 {
            self.frame_channels = self.source.channels().get();
        }
        if self.analysis.is_enabled() {
            self.capture(sample);
        }
        self.current_channel += 1;
        if self.current_channel == self.frame_channels {
            self.current_channel = 0;
        }
        Some(sample)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.source.size_hint()
    }
}

impl<S> Source for AnalyzingSource<S>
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
        // Seeking starts a new frame boundary and invalidates captured audio.
        self.analysis.reset();
        self.current_channel = 0;
        self.source.try_seek(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Sine {
        frame: u64,
        channel: u16,
        channels: u16,
        sample_rate: u32,
        frequency: f32,
        frames: u64,
    }

    impl Iterator for Sine {
        type Item = f32;

        fn next(&mut self) -> Option<f32> {
            if self.frame >= self.frames {
                return None;
            }
            let t = self.frame as f32 / self.sample_rate as f32;
            let value = (std::f32::consts::TAU * self.frequency * t).sin() * 0.5;
            self.channel += 1;
            if self.channel == self.channels {
                self.channel = 0;
                self.frame += 1;
            }
            Some(value)
        }
    }

    impl Source for Sine {
        fn current_span_len(&self) -> Option<usize> {
            None
        }

        fn channels(&self) -> rodio::ChannelCount {
            rodio::ChannelCount::new(self.channels).expect("non-zero channels")
        }

        fn sample_rate(&self) -> rodio::SampleRate {
            rodio::SampleRate::new(self.sample_rate).expect("non-zero rate")
        }

        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }

    fn sine(frames: u64) -> Sine {
        Sine {
            frame: 0,
            channel: 0,
            channels: 2,
            sample_rate: 48_000,
            frequency: 1_000.0,
            frames,
        }
    }

    #[test]
    fn capture_feeds_reader_side_spectrum_and_rms() {
        let analysis = AudioAnalysisData::new();
        analysis.set_enabled(true);
        let source = AnalyzingSource::new(sine(FFT_SIZE as u64 * 2), analysis.clone());
        let samples: Vec<f32> = source.collect();
        assert_eq!(samples.len(), FFT_SIZE * 4);

        let ([left, right], spectrum) = analysis.visualization_snapshot();
        assert!(left > 0.05);
        assert!(right > 0.05);
        assert_eq!(spectrum, analysis.spectrum_db());
        let peak = spectrum
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(index, _)| index)
            .expect("bars");
        // 1 kHz sits in the middle of the 20 Hz..20 kHz log scale.
        let t = (1_000.0_f32 / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln();
        let expected = (t * SPECTRUM_BARS as f32) as usize;
        assert!(
            peak.abs_diff(expected) <= 2,
            "peak bar {peak}, expected ~{expected}"
        );
    }

    #[test]
    fn snapshots_reuse_analysis_until_the_next_audio_hop() {
        let analysis = AudioAnalysisData::new();
        analysis.set_enabled(true);
        let feed = |frames| {
            for _ in 0..frames {
                analysis.capture.push_frame(0.5, 0.5);
            }
            analysis.visualization_snapshot()
        };
        let first = feed(MIN_ANALYSIS_FRAMES);
        assert!(first.0[0] > 0.0);
        assert_eq!(feed(799), first);
        assert!(feed(1).0[0] > first.0[0]);
        analysis.reset();
        assert_eq!(feed(MIN_ANALYSIS_FRAMES - 1).0, [0.0; 2]);
        assert_eq!(feed(1), first);
    }

    #[test]
    fn analysis_keeps_sixty_updates_across_display_refresh_rates() {
        for refresh in [60, 90, 120, 144] {
            let analysis = AudioAnalysisData::new();
            analysis.set_enabled(true);
            for _ in 0..MIN_ANALYSIS_FRAMES {
                analysis.capture.push_frame(0.0, 0.0);
            }
            let position = || analysis.refreshed(|reader| reader.analyzed_frames);
            let mut previous = position();
            let mut updates = 0;
            for tick in 1..=refresh {
                for _ in (tick - 1) * 48_000 / refresh..tick * 48_000 / refresh {
                    analysis.capture.push_frame(0.0, 0.0);
                }
                let current = position();
                if current != previous {
                    updates += 1;
                    previous = current;
                }
            }
            assert_eq!(updates, 60, "display refresh: {refresh} Hz");
        }
    }

    #[test]
    fn reset_rebuilds_frequency_mapping_for_a_new_sample_rate() {
        let analysis = AudioAnalysisData::new();
        analysis.set_enabled(true);
        let peak = |sample_rate| {
            analysis.reset();
            let mut source = sine(FFT_SIZE as u64);
            source.sample_rate = sample_rate;
            AnalyzingSource::new(source, analysis.clone()).for_each(drop);
            analysis
                .spectrum_db()
                .into_iter()
                .enumerate()
                .max_by(|left, right| left.1.total_cmp(&right.1))
                .expect("spectrum bars")
                .0
        };
        assert!(peak(48_000).abs_diff(peak(96_000)) <= 1);
    }

    #[test]
    fn bass_separates_nearby_tones_without_filling_the_valley() {
        let analysis = AudioAnalysisData::new();
        analysis.set_enabled(true);
        for frame in 0..BASS_SIZE {
            let phase = std::f32::consts::TAU * frame as f32 / BASS_SIZE as f32;
            let sample = 0.1 * ((10.0 * phase).sin() + (14.0 * phase).sin());
            analysis.capture.push_frame(sample, sample);
        }
        let spectrum = analysis.spectrum_db();
        let level = |bin: f32| {
            let frequency = bin * 48_000.0 / BASS_SIZE as f32;
            let fraction = (frequency / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln();
            spectrum[(fraction * SPECTRUM_BARS as f32) as usize]
        };
        assert!(level(12.0) + 20.0 < level(10.0).min(level(14.0)));
    }

    #[test]
    fn broadband_impulse_has_no_gaps_in_bass_bars() {
        for sample_rate in [44_100, 48_000, 96_000] {
            let analysis = AudioAnalysisData::new();
            analysis.set_enabled(true);
            analysis.sample_rate.store(sample_rate, Ordering::Release);
            for frame in 0..FFT_SIZE {
                let sample = if frame == FFT_SIZE / 2 { 1.0 } else { 0.0 };
                analysis.capture.push_frame(sample, sample);
            }
            let spectrum = analysis.spectrum_db();
            let bass = &spectrum[..SPECTRUM_BARS.div_ceil(3)];
            assert!(bass[0] > -60.0);
            assert!(bass.iter().all(|db| (db - bass[0]).abs() < 0.01));
        }
    }

    #[test]
    fn spectrum_stays_silent_when_sample_rate_is_below_analysis_range() {
        let analysis = AudioAnalysisData::new();
        analysis.set_enabled(true);
        let mut source = sine(FFT_SIZE as u64);
        source.sample_rate = 32;
        source.frequency = 4.0;
        AnalyzingSource::new(source, analysis.clone()).for_each(drop);
        assert!(analysis.left_rms() > 0.0);
        assert!(analysis.spectrum_db().iter().all(|db| *db == -60.0));
    }

    #[test]
    fn reset_and_disable_return_silence_without_touching_the_callback_path() {
        let analysis = AudioAnalysisData::new();
        analysis.set_enabled(true);
        let _: Vec<f32> = AnalyzingSource::new(sine(FFT_SIZE as u64), analysis.clone()).collect();
        assert!(analysis.left_rms() > 0.0);

        analysis.reset();
        assert_eq!(analysis.left_rms(), 0.0);
        assert!(analysis.spectrum_db().iter().all(|db| *db == -60.0));

        let _: Vec<f32> = AnalyzingSource::new(sine(FFT_SIZE as u64), analysis.clone()).collect();
        analysis.set_enabled(false);
        assert_eq!(analysis.right_rms(), 0.0);
    }
}
