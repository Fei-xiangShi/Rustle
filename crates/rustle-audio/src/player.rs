//! Audio player - playback control and audio output
//!
//! Provides:
//! - Play/pause/seek/volume control
//! - Streaming buffer playback
//! - Audio processing chain integration
//! - Pre-decoded Sink creation for seamless track switching

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rodio::{Decoder, MixerDeviceSink as OutputStream, Player as Sink, Source};

use super::automix::{TransitionDirective, TransitionKind};
use super::chain::{AudioProcessingChain, PlaybackProcessingRuntime};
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

/// Audio player state (shared between threads)
struct PlayerState {
    status: PlaybackStatus,
    duration: Duration,
    volume: f32,
    paused_position: Option<Duration>,
    current_track_gain: f32,
    selected_device_id: Option<String>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            duration: Duration::ZERO,
            volume: 1.0,
            paused_position: None,
            current_track_gain: 1.0,
            selected_device_id: None,
        }
    }
}

struct OutgoingTransition {
    sink: Sink,
    runtime: PlaybackProcessingRuntime,
    reader_cancellation: Option<StreamingReaderCancellation>,
    shared_buffer: Option<SharedBuffer>,
    _group: super::automix::ScheduleGroup,
    advanced: bool,
}

pub(crate) struct DetachedStreamingPlayback {
    pub sink: Sink,
    pub duration: Duration,
    pub cache_path: Option<PathBuf>,
    pub track_gain: f32,
    pub was_paused: bool,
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
        return TransitionDirective::baseline_natural(transition.group);
    }
    if transition.entry > Duration::ZERO && !try_seek_entry(transition.entry) {
        return TransitionDirective::baseline_natural(transition.group);
    }
    transition
}

/// Audio player - simplified, focused on playback control
/// Preloading is managed externally by PreloadManager
pub struct AudioPlayer {
    _stream: OutputStream,
    active_device: AudioDevice,
    current_sink: Option<Sink>,
    current_path: Option<PathBuf>,
    state: Arc<Mutex<PlayerState>>,
    chain: AudioProcessingChain,
    current_runtime: Option<PlaybackProcessingRuntime>,
    current_reader_cancellation: Option<StreamingReaderCancellation>,
    is_streaming: bool,
    detached_seek_position: Option<Duration>,
    position_offset: Duration,
    pending_pause_fade: bool,
    outgoing_transition: Option<OutgoingTransition>,
    last_transition_group: Option<super::automix::ScheduleGroup>,
}

impl AudioPlayer {
    const FADE_DURATION: Duration = Duration::from_millis(300);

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

        Ok(Self {
            _stream: opened.stream,
            active_device: opened.active_device,
            current_sink: None,
            current_path: None,
            state: Arc::new(Mutex::new(state)),
            chain,
            current_runtime: None,
            current_reader_cancellation: None,
            is_streaming: false,
            detached_seek_position: None,
            position_offset: Duration::ZERO,
            pending_pause_fade: false,
            outgoing_transition: None,
            last_transition_group: None,
        })
    }

    pub(crate) fn selected_device_id(&self) -> Option<String> {
        self.state.lock().unwrap().selected_device_id.clone()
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
        self.state
            .lock()
            .map(|state| state.current_track_gain)
            .unwrap_or(1.0)
    }

    pub(crate) fn is_streaming(&self) -> bool {
        self.is_streaming
    }

    pub(crate) fn has_current_sink(&self) -> bool {
        self.current_sink.is_some()
    }

    /// Get current sink volume controlled by the user setting.
    fn get_sink_volume(&self) -> f32 {
        self.state.lock().unwrap().volume
    }

    fn prepare_runtime(&self, fade_in: bool) -> PlaybackProcessingRuntime {
        let runtime = self.chain.create_runtime();
        runtime.set_fade_volume(if fade_in { 0.0 } else { 1.0 });
        runtime
    }

    fn try_seek_on_start(sink: &Sink, position: Duration) -> Option<PlaybackError> {
        if position.is_zero() {
            return None;
        }

        if let Err(err) = sink.try_seek(position) {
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
        let runtime = self.prepare_runtime(fade_in);
        self.chain.activate_runtime(Some(&runtime));

        let source = decode_local_source(&path)?;
        let duration = source.total_duration().unwrap_or(Duration::ZERO);

        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let sink = Sink::connect_new(self._stream.mixer());
        sink.append(processed);

        let volume = self.get_sink_volume();
        sink.set_volume(volume);

        if fade_in {
            runtime.fade_to(1.0, Self::FADE_DURATION);
        }

        {
            let mut state = self.state.lock().unwrap();
            state.status = PlaybackStatus::Playing;
            state.duration = duration;
            state.paused_position = None;
            state.current_track_gain = track_gain;
        }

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

        let runtime = self.prepare_runtime(false);
        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let sink = Sink::connect_new(self._stream.mixer());
        sink.append(processed);
        sink.set_volume(self.get_sink_volume());
        sink.pause(); // Start paused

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
        let runtime = self.prepare_runtime(false);
        if activate_chain {
            self.chain.activate_runtime(Some(&runtime));
        }

        let source = decode_local_source(&path)?;
        let duration = source.total_duration().unwrap_or(Duration::ZERO);
        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let sink = Sink::connect_new(self._stream.mixer());
        sink.append(processed);
        sink.set_volume(self.get_sink_volume());
        sink.pause();

        if let Some(error) = Self::try_seek_on_start(&sink, position)
            && strict_seek
        {
            sink.stop();
            return Err(error);
        }

        let paused_position = sink.get_pos();

        {
            let mut state = self.state.lock().unwrap();
            state.status = PlaybackStatus::Paused;
            state.duration = duration;
            state.paused_position = Some(paused_position);
            state.current_track_gain = track_gain;
        }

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
        let runtime = self.prepare_runtime(false);
        if activate_chain {
            self.chain.activate_runtime(Some(&runtime));
        }

        tracing::info!(
            has_cache_path = cache_path.is_some(),
            "Prepared a paused streaming source"
        );

        let source = source.with_starvation_stats(runtime.starvation_stats());
        let processed = self.chain.apply(source, track_gain, runtime.clone());

        let sink = Sink::connect_new(self._stream.mixer());
        sink.append(processed);
        sink.set_volume(self.get_sink_volume());
        sink.pause();

        // The preparation worker already sought the decoder. Issuing a Rodio
        // Sink seek here would synchronously wait for the mixer on the control
        // actor and can deadlock behind a blocked streaming read.
        let paused_position = position;

        {
            let mut state = self.state.lock().unwrap();
            state.status = PlaybackStatus::Paused;
            state.duration = duration;
            state.paused_position = Some(paused_position);
            state.current_track_gain = track_gain;
        }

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
        let runtime = self.prepare_runtime(fade_in);
        self.chain.activate_runtime(Some(&runtime));

        let source = decode_local_source(&path)?;
        let duration = source.total_duration().unwrap_or(Duration::ZERO);
        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let sink = Sink::connect_new(self._stream.mixer());
        sink.append(processed);

        let volume = self.get_sink_volume();
        sink.set_volume(volume);
        let seek_error = Self::try_seek_on_start(&sink, position);

        if fade_in {
            runtime.fade_to(1.0, Self::FADE_DURATION);
        }

        {
            let mut state = self.state.lock().unwrap();
            state.status = PlaybackStatus::Playing;
            state.duration = duration;
            state.paused_position = None;
            state.current_track_gain = track_gain;
        }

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

        let runtime = self.prepare_runtime(false);
        let source = source.with_starvation_stats(runtime.starvation_stats());
        let processed = self.chain.apply(source, track_gain, runtime.clone());

        let sink = Sink::connect_new(self._stream.mixer());
        sink.append(processed);
        sink.set_volume(self.get_sink_volume());
        sink.pause(); // Start paused

        Ok((sink, actual_duration, runtime))
    }

    /// Play a preloaded sink (from PreloadManager)
    ///
    pub(crate) fn preloaded_will_overlap(
        &self,
        transition: &TransitionDirective,
    ) -> PlaybackResult<bool> {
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
            && self
                .state
                .lock()
                .map(|state| state.status == PlaybackStatus::Playing)
                .unwrap_or(false))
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
        self.pending_pause_fade = false;
        let can_overlap = self.preloaded_will_overlap(&transition)?;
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
                if let Some(cancellation) = previous.reader_cancellation {
                    cancellation.cancel();
                }
                if let Some(buffer) = previous.shared_buffer {
                    buffer.clear_buffer_callback();
                }
                previous.sink.stop();
            }
            let old_sink = self.current_sink.take().expect("current sink exists");
            let old_runtime = self
                .current_runtime
                .take()
                .unwrap_or_else(|| self.prepare_runtime(false));
            let old_reader_cancellation = self.current_reader_cancellation.take();
            let outgoing_track_gain = self
                .state
                .lock()
                .map(|state| state.current_track_gain)
                .unwrap_or(1.0);
            let outgoing_automix_gain_db = old_runtime.automix_gain_db();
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
                    let seeked = sink.try_seek(entry).is_ok();
                    if seeked {
                        sink_entry = entry;
                    }
                    seeked
                },
            );
            // A late or manual fallback starts from the beginning even when
            // the scheduled Automix entry was applied ahead of time.
            if !is_streaming && sink_entry != transition.entry {
                let _ = sink.try_seek(transition.entry);
            }
            let crossfade = transition.duration;
            let advanced = transition.kind == TransitionKind::Automix;
            old_sink.set_speed(1.0);
            old_runtime.reset_automix_transition();
            runtime.reset_automix();
            if advanced {
                sink.set_speed(transition.automation.rate);
                runtime.set_automix_gain_db(super::automix::effective_automix_gain_db(
                    transition.automation.gain_db,
                    outgoing_track_gain,
                    outgoing_automix_gain_db,
                    track_gain,
                ));
                if transition.automation.bass_swap {
                    let midpoint = crossfade.mul_f32(0.5);
                    let release = Duration::from_millis(600).min(crossfade.mul_f32(0.25));
                    old_runtime.set_bass_mix(1.0);
                    old_runtime.automate_bass_mix(0.0, midpoint);
                    runtime.set_bass_mix(0.0);
                    runtime.automate_bass_mix_after(1.0, midpoint, release);
                }
            }
            old_runtime.crossfade_to(0.0, crossfade);
            sink.set_volume(self.get_sink_volume());
            sink.play();
            // A paused preload may not process the preceding control command
            // before playback starts. Carry the zero anchor in the ramp itself
            // so latest-value command coalescing cannot turn this into a
            // full-volume handoff.
            runtime.crossfade_from_to(0.0, 1.0, crossfade);
            self.outgoing_transition = Some(OutgoingTransition {
                sink: old_sink,
                runtime: old_runtime,
                reader_cancellation: old_reader_cancellation,
                shared_buffer: outgoing_shared_buffer,
                _group: transition.group,
                advanced,
            });
        } else {
            if let Some(buffer) = outgoing_shared_buffer {
                buffer.clear_buffer_callback();
            }
            self.stop();
            if !is_streaming && !sink_entry.is_zero() {
                // Without an overlap there is no Automix entry to honor.
                let _ = sink.try_seek(Duration::ZERO);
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
            sink.set_volume(self.get_sink_volume());
            if fade_in {
                runtime.set_fade_volume(0.0);
                sink.play();
                runtime.fade_to(1.0, Self::FADE_DURATION);
            } else {
                runtime.set_fade_volume(1.0);
                sink.play();
            }
        }
        self.chain.activate_runtime(Some(&runtime));

        {
            let mut state = self.state.lock().unwrap();
            state.status = PlaybackStatus::Playing;
            state.duration = duration;
            state.paused_position = None;
            state.current_track_gain = track_gain;
        }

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
        let runtime = self.prepare_runtime(fade_in);
        self.chain.activate_runtime(Some(&runtime));

        tracing::info!(
            has_cache_path = cache_path.is_some(),
            "Prepared a streaming source for playback"
        );

        let source = source.with_starvation_stats(runtime.starvation_stats());
        let processed = self.chain.apply(source, track_gain, runtime.clone());

        let sink = Sink::connect_new(self._stream.mixer());
        sink.append(processed);

        let volume = self.get_sink_volume();
        sink.set_volume(volume);

        if fade_in {
            runtime.fade_to(1.0, Self::FADE_DURATION);
        }

        {
            let mut state = self.state.lock().unwrap();
            state.status = PlaybackStatus::Playing;
            state.duration = duration;
            state.paused_position = None;
            state.current_track_gain = track_gain;
        }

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
        if let Some(sink) = self.current_sink.as_ref() {
            if fade_out && let Some(runtime) = self.current_runtime.as_ref() {
                runtime.fade_to(0.0, Self::FADE_DURATION);
                self.pending_pause_fade = true;
                return;
            }

            let current_pos = self.sink_position(sink);
            sink.pause();
            sink.set_volume(self.get_sink_volume());

            let mut state = self.state.lock().unwrap();
            state.status = PlaybackStatus::Paused;
            state.paused_position = Some(current_pos);
            self.pending_pause_fade = false;
        }
    }

    /// Complete a requested fade-out once the sample-driven envelope reaches
    /// zero. The audio thread polls this without sleeping.
    pub fn poll_pending_pause(&mut self) -> bool {
        if !self.pending_pause_fade {
            return false;
        }
        let Some(runtime) = self.current_runtime.as_ref() else {
            self.pending_pause_fade = false;
            return false;
        };
        if !runtime.fade_complete() {
            return false;
        }
        if let Some(sink) = self.current_sink.as_ref() {
            let current_pos = self.sink_position(sink);
            sink.pause();
            sink.set_volume(self.get_sink_volume());
            if let Ok(mut state) = self.state.lock() {
                state.status = PlaybackStatus::Paused;
                state.paused_position = Some(current_pos);
            }
        }
        self.pending_pause_fade = false;
        true
    }

    pub fn poll_transition(&mut self) -> bool {
        let complete = self.outgoing_transition.as_ref().is_some_and(|transition| {
            transition.runtime.fade_complete()
                || transition.runtime.natural_end_reached()
                || transition.sink.empty()
        });
        if complete && let Some(transition) = self.outgoing_transition.take() {
            if let Some(cancellation) = transition.reader_cancellation {
                cancellation.cancel();
            }
            if let Some(buffer) = transition.shared_buffer {
                buffer.clear_buffer_callback();
            }
            transition.sink.stop();
            if transition.advanced {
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
        if let Some(sink) = &self.current_sink {
            if let Some(runtime) = self.current_runtime.as_ref() {
                // A paused sink is not pulled, so a starvation flag from
                // before the pause is stale; the gate republishes it if needed.
                runtime.clear_starvation_engaged();
            }
            let interrupted_pause_fade = self.pending_pause_fade;
            self.pending_pause_fade = false;
            let target_volume = self.get_sink_volume();

            if fade_in {
                // User volume remains on the Sink. Fade is owned exclusively
                // by the sample-driven DSP envelope so later volume mailbox
                // updates cannot bypass or cancel the ramp.
                sink.set_volume(target_volume);
                sink.play();
                if let Some(runtime) = self.current_runtime.as_ref() {
                    if interrupted_pause_fade {
                        runtime.fade_to(1.0, Self::FADE_DURATION);
                    } else {
                        runtime.fade_from_to(0.0, 1.0, Self::FADE_DURATION);
                    }
                }
            } else {
                if let Some(runtime) = self.current_runtime.as_ref() {
                    runtime.set_fade_volume(1.0);
                }
                sink.set_volume(target_volume);
                sink.play();
            }

            {
                let mut state = self.state.lock().unwrap();
                state.status = PlaybackStatus::Playing;
                state.paused_position = None;
            }
        }
    }

    pub fn pause_sink(&self) {
        if let Some(sink) = &self.current_sink {
            sink.pause();
        }
    }

    pub fn play_sink(&self) {
        if let Some(runtime) = self.current_runtime.as_ref() {
            // The paused sink was not pulled, so the gate could not clear the
            // flag itself; it republishes it on the next starved frame.
            runtime.clear_starvation_engaged();
        }
        if let Some(sink) = &self.current_sink {
            sink.play();
            if let Ok(mut state) = self.state.lock() {
                state.status = PlaybackStatus::Playing;
                state.paused_position = None;
            }
        }
    }

    /// Stop playback
    pub fn stop(&mut self) {
        self.stop_internal(true);
    }

    fn stop_internal(&mut self, activate_idle_runtime: bool) {
        self.pending_pause_fade = false;
        self.last_transition_group = None;
        if let Some(transition) = self.outgoing_transition.take() {
            if let Some(cancellation) = transition.reader_cancellation {
                cancellation.cancel();
            }
            if let Some(buffer) = transition.shared_buffer {
                buffer.clear_buffer_callback();
            }
            transition.sink.stop();
        }
        if let Some(cancellation) = self.current_reader_cancellation.take() {
            cancellation.cancel();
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
            self.chain.activate_runtime(None);
        }
        let mut state = self.state.lock().unwrap();
        state.status = PlaybackStatus::Stopped;
        state.current_track_gain = 1.0;
    }

    /// Dispose a stale candidate without changing the process-wide active
    /// analyzer projection owned by another committed player.
    pub(crate) fn discard(mut self) {
        self.stop_internal(false);
    }

    pub(crate) fn activate_current_runtime(&self) {
        self.chain.activate_runtime(self.current_runtime.as_ref());
    }

    /// Set volume (0.0 to 1.0)
    pub fn set_volume(&mut self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        {
            let mut state = self.state.lock().unwrap();
            state.volume = volume;
        }

        let volume = self.get_sink_volume();
        if let Some(sink) = &self.current_sink {
            sink.set_volume(volume);
        }
        // The outgoing track of a crossfade is still audible; user volume
        // must apply to it too, otherwise mute/lowering lags by the fade.
        if let Some(transition) = &self.outgoing_transition {
            transition.sink.set_volume(volume);
        }
    }

    /// Seek to position
    pub fn seek(&mut self, position: Duration) -> PlaybackResult<()> {
        self.pending_pause_fade = false;
        self.last_transition_group = None;
        if let Some(transition) = self.outgoing_transition.take() {
            if let Some(cancellation) = transition.reader_cancellation {
                cancellation.cancel();
            }
            if let Some(buffer) = transition.shared_buffer {
                buffer.clear_buffer_callback();
            }
            transition.sink.stop();
        }
        if let Some(runtime) = self.current_runtime.as_ref() {
            runtime.set_fade_volume(1.0);
            runtime.reset_automix_transition();
            runtime.reset_natural_end();
        }
        if let Some(sink) = &mut self.current_sink {
            sink.set_speed(1.0);
            match sink.try_seek(position) {
                Ok(_) => {
                    self.position_offset = Duration::ZERO;
                    let new_position = sink.get_pos();
                    let mut state = self.state.lock().unwrap();
                    if matches!(state.status, PlaybackStatus::Paused) {
                        state.paused_position = Some(new_position);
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
        let (volume, was_playing, track_gain) = {
            let state = self.state.lock().unwrap();
            (
                state.volume,
                state.status == PlaybackStatus::Playing,
                state.current_track_gain,
            )
        };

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
            .unwrap_or_else(|| self.prepare_runtime(false));
        self.chain.activate_runtime(Some(&runtime));
        let processed = process_local_source(&self.chain, source, track_gain, &runtime);

        let new_sink = Sink::connect_new(self._stream.mixer());
        new_sink.append(processed);
        new_sink.set_volume(volume);

        let seek_failed = if let Err(seek_err) = new_sink.try_seek(position) {
            tracing::warn!("Seek after reload also failed: {:?}", seek_err);
            true
        } else {
            false
        };

        if !was_playing {
            new_sink.pause();
        }

        let new_position = new_sink.get_pos();

        {
            let mut state = self.state.lock().unwrap();
            state.duration = duration.unwrap_or(Duration::ZERO);
            state.status = if was_playing {
                PlaybackStatus::Playing
            } else {
                PlaybackStatus::Paused
            };
            state.paused_position = if was_playing {
                None
            } else {
                Some(new_position)
            };
            state.current_track_gain = track_gain;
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
        self.pending_pause_fade = false;
        self.last_transition_group = None;
        if let Some(transition) = self.outgoing_transition.take() {
            if let Some(cancellation) = transition.reader_cancellation {
                cancellation.cancel();
            }
            if let Some(buffer) = transition.shared_buffer {
                buffer.clear_buffer_callback();
            }
            transition.sink.stop();
        }
        if let Some(runtime) = self.current_runtime.as_ref() {
            runtime.set_fade_volume(1.0);
            runtime.reset_automix_transition();
            runtime.reset_natural_end();
        }
        let sink = self.current_sink.take().ok_or_else(|| {
            PlaybackError::Cancelled("streaming seek is already pending".to_string())
        })?;
        let (duration, track_gain, was_paused) = self
            .state
            .lock()
            .map(|state| {
                (
                    state.duration,
                    state.current_track_gain,
                    matches!(state.status, PlaybackStatus::Paused),
                )
            })
            .unwrap_or((Duration::ZERO, 1.0, false));
        sink.set_speed(1.0);
        self.detached_seek_position = Some(position);
        Ok(DetachedStreamingPlayback {
            sink,
            duration,
            cache_path: self.current_path.clone(),
            track_gain,
            was_paused,
        })
    }

    /// Wake the currently installed streaming decoder before its detached
    /// Sink is stopped or replaced.
    pub(crate) fn cancel_current_streaming_reader(&mut self) {
        if let Some(cancellation) = self.current_reader_cancellation.take() {
            cancellation.cancel();
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "preseek installation validates and commits one streaming source; remove when PreseekedSource owns all installation metadata"
    )]
    pub(crate) fn install_preseeked_streaming_source(
        &mut self,
        source: PreparedStreamingSource,
        reader_cancellation: StreamingReaderCancellation,
        duration: Duration,
        cache_path: Option<PathBuf>,
        position: Duration,
        track_gain: f32,
        paused: bool,
    ) -> PlaybackResult<()> {
        self.stop();
        if !reader_cancellation.activate() {
            return Err(PlaybackError::InvariantViolation(
                "streaming seek reader could not acquire retained-window demand".to_string(),
            ));
        }
        self.chain.refresh_eq_coefficients();
        let runtime = self.prepare_runtime(false);
        self.chain.activate_runtime(Some(&runtime));
        let source = source.with_starvation_stats(runtime.starvation_stats());
        let processed = self.chain.apply(source, track_gain, runtime.clone());
        let sink = Sink::connect_new(self._stream.mixer());
        sink.append(processed);
        sink.set_volume(self.get_sink_volume());
        if paused {
            sink.pause();
        }
        {
            let mut state = self.state.lock().unwrap();
            state.status = if paused {
                PlaybackStatus::Paused
            } else {
                PlaybackStatus::Playing
            };
            state.duration = duration;
            state.paused_position = paused.then_some(position);
            state.current_track_gain = track_gain;
        }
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
        let state = self.state.lock().unwrap();

        let position = if let Some(sink) = &self.current_sink {
            if matches!(state.status, PlaybackStatus::Paused) {
                state
                    .paused_position
                    .unwrap_or_else(|| self.sink_position(sink))
            } else {
                self.sink_position(sink)
            }
        } else {
            self.detached_seek_position.unwrap_or(Duration::ZERO)
        };

        // Don't change status based on sink.empty() - it's unreliable
        // The is_finished() method handles proper finish detection
        let status = state.status.clone();

        PlaybackInfo {
            status,
            position,
            duration: state.duration,
            volume: state.volume,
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
        self.pending_pause_fade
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
        assert_eq!(resolved, TransitionDirective::baseline_natural(group));
    }

    #[test]
    fn entry_seek_failure_falls_back_before_advanced_automation() {
        let group = ScheduleGroup(10);
        let transition = TransitionDirective {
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

        assert_eq!(resolved, TransitionDirective::baseline_natural(group));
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
