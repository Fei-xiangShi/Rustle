//! Audio thread implementation
//!
//! This module runs the AudioPlayer in a dedicated thread, processing
//! commands from the UI thread and sending events back.
//!
//! The audio thread may block on streaming operations (e.g., seeking to
//! unbuffered positions), but this doesn't affect the UI thread.

use std::collections::HashMap;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rodio::{Player as Sink, Source};

use super::PlaybackStatus;
use super::chain::{AudioProcessingChain, PlaybackProcessingRuntime};
use super::events::{
    AudioCommand, AudioCommandReceiver, AudioEvent, AudioEventSender, BufferDataMailbox,
    BufferDataUpdate, DeviceSignalMailbox, LatestControlMailbox, OutputFailureSignal,
    SharedPlaybackState, audio_command_channel, audio_event_channel,
};
use super::handle::AudioHandle;
use super::output_recovery::{
    OUTPUT_RECOVERY_RETRY_DELAY, OutputGeneration, OutputRecoveryId, OutputRecoveryIntent,
    OutputRecoveryRequest, OutputRecoverySnapshot, OutputRecoverySource, OutputRecoveryWorker,
    OutputStallDetector, PreparedOutputRecovery, should_retry_output,
};
use super::player::{
    AudioPlayer, DetachedStreamingPlayback, PlaybackError, PlaybackResult, PreparedLocalSource,
    PreparedStreamingSource, decode_local_source, prepare_streaming_source,
};
use super::streaming::{
    SharedBuffer, SharedBufferHealth, StreamingBuffer, StreamingReaderCancellation,
};
use super::{device, device::OutputRecoveryReason, device_watcher::DeviceWatcher};

pub type WorkerTask = Box<dyn FnOnce() + Send + 'static>;
pub type WorkerSpawner = fn(
    thread_name: &'static str,
    operation: &'static str,
    worker: WorkerTask,
) -> std::io::Result<JoinHandle<()>>;

const STREAMING_PREPARATION_QUEUE_CAPACITY: usize = 4;
const STREAMING_PREPARATION_RESULT_CAPACITY: usize = 8;
const STREAMING_SEEK_QUEUE_CAPACITY: usize = 1;
const STREAMING_SEEK_RESULT_CAPACITY: usize = 2;
const AUDIO_STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const CONTROL_MAINTENANCE_INTERVAL: Duration =
    Duration::from_millis(super::automix::SCHEDULER_POLL_MS);

/// Emits `AudioEvent::Finished` at most once per playback generation.
///
/// Only a natural end is ever published; stop, seek and transition paths
/// simply `reset` the guard for the next source.
#[derive(Default)]
struct FinishedGuard {
    generation: Option<super::identity::PlaybackGeneration>,
    emitted: bool,
}

impl FinishedGuard {
    fn reset(&mut self) {
        self.generation = None;
        self.emitted = false;
    }

    /// Returns `true` exactly once for a naturally finished generation.
    fn try_mark(&mut self, generation: super::identity::PlaybackGeneration) -> bool {
        if self.generation != Some(generation) {
            self.generation = Some(generation);
            self.emitted = false;
        }
        if self.emitted {
            false
        } else {
            self.emitted = true;
            true
        }
    }
}

/// Preloaded sink with metadata
struct PreloadedSink {
    identity: super::identity::PreloadIdentity,
    sink: Sink,
    duration: Duration,
    path: PathBuf,
    track_gain: f32,
    runtime: PlaybackProcessingRuntime,
    is_streaming: bool,
    shared_buffer: Option<SharedBuffer>,
    reader_cancellation: Option<StreamingReaderCancellation>,
    /// Automix entry already applied to this paused local decoder when its
    /// transition was scheduled, so the handoff does not seek on the deadline.
    preseeked_entry: Option<Duration>,
}

struct ScheduledPreloadedTransition {
    owner: super::identity::PlaybackContext,
    identity: super::identity::PreloadIdentity,
    playback_request_id: u64,
    fade_in: bool,
    transition: super::automix::TransitionDirective,
}

#[derive(Clone, Copy)]
enum PlaybackPreparationMode {
    Play { fade_in: bool },
    LoadPaused { position: Duration },
}

struct PlaybackPreparationRequest {
    context: super::identity::PlaybackContext,
    request_id: u64,
    buffer: StreamingBuffer,
    duration: Duration,
    cache_path: Option<PathBuf>,
    track_gain: f32,
    mode: PlaybackPreparationMode,
}

struct PreparedPlayback {
    context: super::identity::PlaybackContext,
    request_id: u64,
    shared_buffer: SharedBuffer,
    reader_cancellation: StreamingReaderCancellation,
    source: PlaybackResult<PreparedStreamingSource>,
    duration: Duration,
    cache_path: Option<PathBuf>,
    track_gain: f32,
    mode: PlaybackPreparationMode,
}

enum PreloadSourceRequest {
    Local {
        path: PathBuf,
    },
    Streaming {
        buffer: StreamingBuffer,
        duration: Duration,
    },
}

struct PreloadPreparationRequest {
    identity: super::identity::PreloadIdentity,
    source: PreloadSourceRequest,
    track_gain: f32,
}

enum PreparedPreloadSource {
    Local {
        path: PathBuf,
        source: PlaybackResult<PreparedLocalSource>,
    },
    Streaming {
        shared_buffer: SharedBuffer,
        reader_cancellation: StreamingReaderCancellation,
        source: PlaybackResult<PreparedStreamingSource>,
        duration: Duration,
    },
}

struct PreparedPreload {
    identity: super::identity::PreloadIdentity,
    source: PreparedPreloadSource,
    track_gain: f32,
}

enum StreamingPreparationResult {
    Playback(PreparedPlayback),
    Preload(PreparedPreload),
}

enum ControlEvent {
    Command(AudioCommand),
    Prepared(StreamingPreparationResult),
    StreamingSeekFinished(StreamingSeekResult),
    OutputRecoveryFinished(Box<PreparedOutputRecovery>),
    Maintenance,
    Closed,
}

async fn next_control_event(
    command_rx: &mut AudioCommandReceiver,
    preparation_result_rx: &mut tokio::sync::mpsc::Receiver<StreamingPreparationResult>,
    seek_result_rx: &mut tokio::sync::mpsc::Receiver<StreamingSeekResult>,
    output_recovery_result_rx: &mut tokio::sync::mpsc::Receiver<PreparedOutputRecovery>,
    maintenance_deadline: tokio::time::Instant,
) -> ControlEvent {
    tokio::select! {
        command = command_rx.recv() => match command {
            Some(command) => ControlEvent::Command(command),
            None => ControlEvent::Closed,
        },
        Some(prepared) = preparation_result_rx.recv() => ControlEvent::Prepared(prepared),
        Some(result) = seek_result_rx.recv() => ControlEvent::StreamingSeekFinished(result),
        Some(result) = output_recovery_result_rx.recv() => ControlEvent::OutputRecoveryFinished(Box::new(result)),
        _ = tokio::time::sleep_until(maintenance_deadline) => ControlEvent::Maintenance,
    }
}

struct StreamingSeekRequest {
    context: super::identity::PlaybackContext,
    nonce: super::identity::SeekNonce,
    position: Duration,
    sink: Sink,
    buffer: StreamingBuffer,
    reader_cancellation: StreamingReaderCancellation,
    shared_buffer: SharedBuffer,
    duration: Duration,
    cache_path: Option<PathBuf>,
    track_gain: f32,
    was_paused: bool,
}

struct StreamingSeekResult {
    context: super::identity::PlaybackContext,
    nonce: super::identity::SeekNonce,
    target_position: Duration,
    source: PlaybackResult<PreparedStreamingSource>,
    sink: Sink,
    reader_cancellation: StreamingReaderCancellation,
    shared_buffer: SharedBuffer,
    duration: Duration,
    cache_path: Option<PathBuf>,
    track_gain: f32,
    was_paused: bool,
}

#[derive(Clone)]
struct DeferredStreamingSeek {
    context: super::identity::PlaybackContext,
    nonce: super::identity::SeekNonce,
    position: Duration,
}

struct StreamingSeekWorker {
    request_tx: std::sync::mpsc::SyncSender<StreamingSeekRequest>,
    active_cancellation: std::sync::Arc<parking_lot::Mutex<Option<StreamingReaderCancellation>>>,
}

fn cancel_streaming_seek_runtime(
    reader_cancellation: &StreamingReaderCancellation,
    _shared_buffer: &SharedBuffer,
) {
    reader_cancellation.cancel();
}

impl StreamingSeekWorker {
    fn new(
        result_tx: tokio::sync::mpsc::Sender<StreamingSeekResult>,
        spawn_worker: WorkerSpawner,
    ) -> PlaybackResult<Self> {
        let (request_tx, request_rx) =
            std::sync::mpsc::sync_channel::<StreamingSeekRequest>(STREAMING_SEEK_QUEUE_CAPACITY);
        let active_cancellation =
            std::sync::Arc::new(parking_lot::Mutex::new(None::<StreamingReaderCancellation>));
        spawn_worker(
            "audio-streaming-seek",
            "prepare_streaming_seek",
            Box::new(move || {
                while let Ok(request) = request_rx.recv() {
                    let StreamingSeekRequest {
                        context,
                        nonce,
                        position,
                        sink,
                        buffer,
                        reader_cancellation,
                        shared_buffer,
                        duration,
                        cache_path,
                        track_gain,
                        was_paused,
                    } = request;
                    let started = Instant::now();
                    let source = prepare_streaming_source(buffer).and_then(|mut source| {
                        source
                            .try_seek(position)
                            .map_err(|error| PlaybackError::SeekUnsupported(error.to_string()))?;
                        Ok(source)
                    });
                    tracing::debug!(
                        generation = context.generation.0,
                        nonce = nonce.0,
                        elapsed_ms = started.elapsed().as_millis(),
                        success = source.is_ok(),
                        "Streaming seek worker completed"
                    );
                    let completed = StreamingSeekResult {
                        context,
                        nonce,
                        target_position: position,
                        source,
                        sink,
                        reader_cancellation,
                        shared_buffer,
                        duration,
                        cache_path,
                        track_gain,
                        was_paused,
                    };
                    if let Err(error) = result_tx.blocking_send(completed) {
                        let failed = error.0;
                        cancel_streaming_seek_runtime(
                            &failed.reader_cancellation,
                            &failed.shared_buffer,
                        );
                        failed.sink.stop();
                        break;
                    }
                }
            }),
        )
        .map_err(|error| PlaybackError::ControlUnavailable(error.to_string()))?;
        Ok(Self {
            request_tx,
            active_cancellation,
        })
    }

    fn try_submit(
        &self,
        request: StreamingSeekRequest,
    ) -> Result<(), Box<(PlaybackError, StreamingSeekRequest)>> {
        let reader_cancellation = request.reader_cancellation.clone();
        *self.active_cancellation.lock() = Some(reader_cancellation);
        self.request_tx.try_send(request).map_err(|error| {
            self.active_cancellation.lock().take();
            match error {
                std::sync::mpsc::TrySendError::Full(request) => Box::new((
                    PlaybackError::ControlUnavailable(
                        "streaming seek worker queue is full".to_string(),
                    ),
                    request,
                )),
                std::sync::mpsc::TrySendError::Disconnected(request) => Box::new((
                    PlaybackError::ControlUnavailable(
                        "streaming seek worker is unavailable".to_string(),
                    ),
                    request,
                )),
            }
        })
    }

    fn cancel_active(&self) {
        if let Some(cancellation) = self.active_cancellation.lock().as_ref() {
            cancellation.cancel();
        }
    }

    fn clear_active(&self) {
        self.active_cancellation.lock().take();
    }
}

struct StreamingPreparationPool {
    playback_tx: std::sync::mpsc::SyncSender<PlaybackPreparationRequest>,
    preload_tx: std::sync::mpsc::SyncSender<PreloadPreparationRequest>,
    active_playback_cancellation:
        std::sync::Arc<parking_lot::Mutex<Option<StreamingReaderCancellation>>>,
}

impl StreamingPreparationPool {
    fn new(
        result_tx: tokio::sync::mpsc::Sender<StreamingPreparationResult>,
        spawn_worker: WorkerSpawner,
    ) -> PlaybackResult<Self> {
        let (playback_tx, playback_rx) =
            std::sync::mpsc::sync_channel(STREAMING_PREPARATION_QUEUE_CAPACITY);
        let active_playback_cancellation =
            std::sync::Arc::new(parking_lot::Mutex::new(None::<StreamingReaderCancellation>));
        let playback_result_tx = result_tx.clone();
        spawn_worker(
            "audio-playback-prepare",
            "prepare_streaming_playback",
            Box::new(move || {
                while let Ok(request) = playback_rx.recv() {
                    let PlaybackPreparationRequest {
                        context,
                        request_id,
                        buffer,
                        duration,
                        cache_path,
                        track_gain,
                        mode,
                    } = request;
                    let shared_buffer = buffer.shared().clone();
                    let reader_cancellation = buffer.reader_cancellation();
                    let started = Instant::now();
                    let source = prepare_streaming_source(buffer).and_then(|mut source| {
                        if let PlaybackPreparationMode::LoadPaused { position } = mode {
                            source.try_seek(position).map_err(|error| {
                                PlaybackError::SeekUnsupported(error.to_string())
                            })?;
                        }
                        Ok(source)
                    });
                    tracing::debug!(
                        request_id,
                        generation = context.generation.0,
                        elapsed_ms = started.elapsed().as_millis(),
                        success = source.is_ok(),
                        "Streaming playback preparation completed"
                    );
                    if playback_result_tx
                        .blocking_send(StreamingPreparationResult::Playback(PreparedPlayback {
                            context,
                            request_id,
                            shared_buffer,
                            reader_cancellation,
                            source,
                            duration,
                            cache_path,
                            track_gain,
                            mode,
                        }))
                        .is_err()
                    {
                        break;
                    }
                }
            }),
        )
        .map_err(|error| PlaybackError::ControlUnavailable(error.to_string()))?;

        let (preload_tx, preload_rx) =
            std::sync::mpsc::sync_channel(STREAMING_PREPARATION_QUEUE_CAPACITY);
        spawn_worker(
            "audio-preload-prepare",
            "prepare_streaming_preload",
            Box::new(move || {
                while let Ok(request) = preload_rx.recv() {
                    let PreloadPreparationRequest {
                        identity,
                        source,
                        track_gain,
                    } = request;
                    let started = Instant::now();
                    // Local files are opened and probed here too, so disk
                    // latency never stalls the actor while a track plays.
                    let (source, success) = match source {
                        PreloadSourceRequest::Local { path } => {
                            let source = decode_local_source(&path);
                            let success = source.is_ok();
                            (PreparedPreloadSource::Local { path, source }, success)
                        }
                        PreloadSourceRequest::Streaming { buffer, duration } => {
                            let shared_buffer = buffer.shared().clone();
                            let reader_cancellation = buffer.reader_cancellation();
                            let source = prepare_streaming_source(buffer);
                            let success = source.is_ok();
                            (
                                PreparedPreloadSource::Streaming {
                                    shared_buffer,
                                    reader_cancellation,
                                    source,
                                    duration,
                                },
                                success,
                            )
                        }
                    };
                    tracing::debug!(
                        request_id = identity.request_id,
                        generation = identity.generation.0,
                        elapsed_ms = started.elapsed().as_millis(),
                        success,
                        "Preload preparation completed"
                    );
                    if result_tx
                        .blocking_send(StreamingPreparationResult::Preload(PreparedPreload {
                            identity,
                            source,
                            track_gain,
                        }))
                        .is_err()
                    {
                        break;
                    }
                }
            }),
        )
        .map_err(|error| PlaybackError::ControlUnavailable(error.to_string()))?;

        Ok(Self {
            playback_tx,
            preload_tx,
            active_playback_cancellation,
        })
    }

    fn prepare_playback(&self, request: PlaybackPreparationRequest) -> PlaybackResult<()> {
        let reader_cancellation = request.buffer.reader_cancellation();
        *self.active_playback_cancellation.lock() = Some(reader_cancellation);
        self.playback_tx.try_send(request).map_err(|error| {
            self.active_playback_cancellation.lock().take();
            match error {
                std::sync::mpsc::TrySendError::Full(_) => PlaybackError::ControlUnavailable(
                    "streaming playback preparation queue is full".to_string(),
                ),
                std::sync::mpsc::TrySendError::Disconnected(_) => {
                    PlaybackError::ControlUnavailable(
                        "streaming playback preparation worker is unavailable".to_string(),
                    )
                }
            }
        })
    }

    fn cancel_active_playback(&self) {
        if let Some(cancellation) = self.active_playback_cancellation.lock().as_ref() {
            cancellation.cancel();
        }
    }

    fn clear_active_playback(&self, completed: &StreamingReaderCancellation) {
        let mut active = self.active_playback_cancellation.lock();
        if active
            .as_ref()
            .is_some_and(|cancellation| cancellation.same_reader(completed))
        {
            active.take();
        }
    }

    fn prepare_preload(&self, request: PreloadPreparationRequest) -> PlaybackResult<()> {
        self.preload_tx
            .try_send(request)
            .map_err(|error| match error {
                std::sync::mpsc::TrySendError::Full(_) => PlaybackError::ControlUnavailable(
                    "streaming preload preparation queue is full".to_string(),
                ),
                std::sync::mpsc::TrySendError::Disconnected(_) => {
                    PlaybackError::ControlUnavailable(
                        "streaming preload preparation worker is unavailable".to_string(),
                    )
                }
            })
    }
}

#[derive(Clone)]
struct OutputRecoveryBase {
    context: Option<super::identity::PlaybackContext>,
    source_revision: u64,
    source: OutputRecoverySource,
    position: Duration,
    duration: Duration,
    intent: OutputRecoveryIntent,
    volume: f32,
    track_gain: f32,
    anchors: (u32, [f32; 2]),
    pending_seek: Option<super::identity::SeekNonce>,
}

#[derive(Debug, Clone, Copy)]
struct OutputRecoveryAttempt {
    recovery_id: OutputRecoveryId,
    output_generation: OutputGeneration,
    retry_count: u8,
}

#[derive(Debug)]
struct InitialOutput<T> {
    output: T,
    fallback_from: Option<PlaybackError>,
}

fn initialize_output<T>(
    requested_selection: Option<&str>,
    mut open: impl FnMut(Option<&str>) -> PlaybackResult<T>,
) -> PlaybackResult<InitialOutput<T>> {
    let Some(requested_selection) = requested_selection else {
        return open(None).map(|output| InitialOutput {
            output,
            fallback_from: None,
        });
    };

    match open(Some(requested_selection)) {
        Ok(output) => Ok(InitialOutput {
            output,
            fallback_from: None,
        }),
        Err(configured_error) => match open(None) {
            Ok(output) => Ok(InitialOutput {
                output,
                fallback_from: Some(configured_error),
            }),
            Err(fallback_error) => Err(PlaybackError::DeviceUnavailable(format!(
                "configured output failed ({configured_error}); default fallback failed ({fallback_error})"
            ))),
        },
    }
}

struct OutputRecoveryCoordinator {
    desired_selection: Option<String>,
    selection_degraded: bool,
    next_recovery_id: u64,
    next_output_generation: u64,
    active_output_generation: OutputGeneration,
    source_revision: u64,
    base: Option<OutputRecoveryBase>,
    inflight: Option<OutputRecoveryAttempt>,
    pending_reason: Option<OutputRecoveryReason>,
    retry_at: Option<(Instant, OutputRecoveryReason)>,
    inflight_failure: Option<OutputFailureSignal>,
    output_broken: bool,
    stall_detector: OutputStallDetector,
}

impl OutputRecoveryCoordinator {
    fn new(requested_selection: Option<String>, resolved_selection: Option<String>) -> Self {
        let selection_degraded = requested_selection.is_some() && resolved_selection.is_none();
        let desired_selection =
            requested_selection.map(|requested| resolved_selection.unwrap_or(requested));
        Self {
            desired_selection,
            selection_degraded,
            next_recovery_id: 0,
            next_output_generation: 1,
            active_output_generation: OutputGeneration(1),
            source_revision: 0,
            base: None,
            inflight: None,
            pending_reason: None,
            retry_at: None,
            inflight_failure: None,
            output_broken: false,
            stall_detector: OutputStallDetector::default(),
        }
    }

    fn reserve_attempt(&mut self, retry_count: u8) -> OutputRecoveryAttempt {
        self.next_recovery_id = self.next_recovery_id.wrapping_add(1).max(1);
        self.next_output_generation = self.next_output_generation.wrapping_add(1).max(2);
        OutputRecoveryAttempt {
            recovery_id: OutputRecoveryId(self.next_recovery_id),
            output_generation: OutputGeneration(self.next_output_generation),
            retry_count,
        }
    }

    fn is_recovering(&self) -> bool {
        self.inflight.is_some() || self.retry_at.is_some()
    }

    fn note_source_changed(&mut self) {
        self.source_revision = self.source_revision.wrapping_add(1);
        self.base = None;
        self.retry_at = None;
        self.stall_detector.reset();
    }

    fn active_failure_is_actionable(&self, generation: u64) -> bool {
        generation == self.active_output_generation.0
            && !self.is_recovering()
            && !self.output_broken
    }

    fn inflight_failure_is_actionable(&self, generation: u64) -> bool {
        self.inflight
            .is_some_and(|attempt| attempt.output_generation.0 == generation)
    }

    fn should_retry_after_topology(&self, devices: &[device::AudioDevice]) -> bool {
        if (!self.output_broken && !self.selection_degraded) || self.is_recovering() {
            return false;
        }
        match self.desired_selection.as_deref() {
            Some(selection) => devices
                .iter()
                .any(|device| device.id == selection || device.name == selection),
            None => !devices.is_empty(),
        }
    }
}

fn output_recovery_source_path(source: &OutputRecoverySource) -> Option<PathBuf> {
    match source {
        OutputRecoverySource::Idle => None,
        OutputRecoverySource::Local { path } => Some(path.clone()),
        OutputRecoverySource::Streaming { cache_path, .. } => cache_path.clone(),
    }
}

fn capture_output_recovery_base(
    player: &AudioPlayer,
    current_context: Option<&super::identity::PlaybackContext>,
    current_buffer: Option<&SharedBuffer>,
    source_revision: u64,
) -> OutputRecoveryBase {
    let info = player.get_info();
    let context = current_context.cloned();
    let source = if context.is_none() || !player.has_current_sink() {
        OutputRecoverySource::Idle
    } else if player.is_streaming() {
        current_buffer
            .cloned()
            .map(|shared_buffer| OutputRecoverySource::Streaming {
                shared_buffer,
                cache_path: player.current_path(),
            })
            .unwrap_or(OutputRecoverySource::Idle)
    } else {
        player
            .current_path()
            .map(|path| OutputRecoverySource::Local { path })
            .unwrap_or(OutputRecoverySource::Idle)
    };
    let intent = if matches!(
        info.status,
        PlaybackStatus::Playing | PlaybackStatus::Buffering { .. }
    ) {
        OutputRecoveryIntent::Playing
    } else {
        OutputRecoveryIntent::Paused
    };
    OutputRecoveryBase {
        context,
        source_revision,
        source,
        position: info.position,
        duration: info.duration,
        intent,
        volume: info.volume,
        track_gain: player.current_track_gain(),
        anchors: player.anchors(),
        pending_seek: None,
    }
}

fn detach_output_runtime(
    player: &mut AudioPlayer,
    state: &SharedPlaybackState,
    current_buffer: Option<&SharedBuffer>,
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    scheduled_transition: &mut Option<ScheduledPreloadedTransition>,
    transition_scheduler: &mut super::automix::AudioClockScheduler,
    base: &OutputRecoveryBase,
) {
    cancel_scheduled_transition(scheduled_transition, transition_scheduler, preloaded_sinks);
    for (_, preloaded) in preloaded_sinks.drain() {
        cancel_preloaded_streaming_buffer(&preloaded);
    }
    if matches!(base.source, OutputRecoverySource::Streaming { .. }) {
        if let Some(buffer) = current_buffer {
            buffer.clear_buffer_callback();
        }
        player.cancel_current_streaming_reader();
    }
    player.stop();
    state.set_output_recovery_state(
        base.position,
        base.duration,
        base.volume,
        output_recovery_source_path(&base.source),
        base.context.is_some() && !matches!(base.source, OutputRecoverySource::Idle),
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "an output attempt joins one immutable snapshot with actor-owned channels"
)]
fn submit_output_recovery_attempt(
    coordinator: &mut OutputRecoveryCoordinator,
    worker: &OutputRecoveryWorker,
    device_signals: &DeviceSignalMailbox,
    event_tx: &AudioEventSender,
    player: &AudioPlayer,
    reason: OutputRecoveryReason,
    retry_count: u8,
    announce: bool,
) {
    let Some(base) = coordinator.base.clone() else {
        return;
    };
    let attempt = coordinator.reserve_attempt(retry_count);
    let snapshot = OutputRecoverySnapshot {
        recovery_id: attempt.recovery_id,
        output_generation: attempt.output_generation,
        requested_selection: coordinator.desired_selection.clone(),
        reason,
        context: base.context.clone(),
        source_revision: base.source_revision,
        source: base.source.clone(),
        position: base.position,
        duration: base.duration,
        intent: base.intent,
        volume: base.volume,
        track_gain: base.track_gain,
    };
    coordinator.inflight = Some(attempt);
    coordinator.retry_at = None;
    coordinator.inflight_failure = None;
    coordinator.stall_detector.reset();

    if announce {
        let _ = event_tx.send(AudioEvent::OutputRecoveryStarted {
            recovery_id: attempt.recovery_id,
            reason,
            requested_selection: snapshot.requested_selection.clone(),
            context: snapshot.context.clone(),
            position: snapshot.position,
            intent: snapshot.intent,
        });
    }

    let request = OutputRecoveryRequest {
        snapshot: snapshot.clone(),
        chain: player.processing_chain(),
        device_signals: device_signals.clone(),
    };
    if let Err(rejected) = worker.try_submit(request) {
        let (error, _) = *rejected;
        coordinator.inflight = None;
        coordinator.output_broken = true;
        let _ = event_tx.send(AudioEvent::OutputRecoveryFailed {
            recovery_id: snapshot.recovery_id,
            reason,
            requested_selection: snapshot.requested_selection,
            context: snapshot.context,
            position: snapshot.position,
            error,
        });
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "recovery request owns the detach boundary for playback, preloads, and Automix"
)]
fn request_output_recovery(
    coordinator: &mut OutputRecoveryCoordinator,
    worker: &OutputRecoveryWorker,
    device_signals: &DeviceSignalMailbox,
    event_tx: &AudioEventSender,
    player: &mut AudioPlayer,
    state: &SharedPlaybackState,
    current_context: Option<&super::identity::PlaybackContext>,
    current_buffer: Option<&SharedBuffer>,
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    scheduled_transition: &mut Option<ScheduledPreloadedTransition>,
    transition_scheduler: &mut super::automix::AudioClockScheduler,
    reason: OutputRecoveryReason,
    selection_update: Option<Option<String>>,
) {
    if let Some(selection) = selection_update {
        coordinator.desired_selection = selection;
    }
    if matches!(
        reason,
        OutputRecoveryReason::StreamFailed | OutputRecoveryReason::OutputStalled
    ) {
        coordinator.output_broken = true;
    }
    coordinator.retry_at = None;

    if coordinator.inflight.is_some() {
        coordinator.pending_reason = Some(reason);
        return;
    }

    if coordinator.base.is_none() {
        let base = capture_output_recovery_base(
            player,
            current_context,
            current_buffer,
            coordinator.source_revision,
        );
        detach_output_runtime(
            player,
            state,
            current_buffer,
            preloaded_sinks,
            scheduled_transition,
            transition_scheduler,
            &base,
        );
        coordinator.base = Some(base);
    }

    submit_output_recovery_attempt(
        coordinator,
        worker,
        device_signals,
        event_tx,
        player,
        reason,
        0,
        true,
    );
}

fn poll_output_recovery_retry(
    coordinator: &mut OutputRecoveryCoordinator,
    worker: &OutputRecoveryWorker,
    device_signals: &DeviceSignalMailbox,
    event_tx: &AudioEventSender,
    player: &AudioPlayer,
    now: Instant,
) {
    let Some((deadline, reason)) = coordinator.retry_at else {
        return;
    };
    if now < deadline || coordinator.inflight.is_some() {
        return;
    }
    coordinator.retry_at = None;
    submit_output_recovery_attempt(
        coordinator,
        worker,
        device_signals,
        event_tx,
        player,
        reason,
        1,
        false,
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "recovery commit validates actor identity before replacing all output-owned state"
)]
fn handle_output_recovery_result(
    result: PreparedOutputRecovery,
    coordinator: &mut OutputRecoveryCoordinator,
    worker: &OutputRecoveryWorker,
    device_signals: &DeviceSignalMailbox,
    player: &mut AudioPlayer,
    buffer_mailbox: &BufferDataMailbox,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    current_buffer: Option<&SharedBuffer>,
    current_context: Option<&super::identity::PlaybackContext>,
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    scheduled_transition: &mut Option<ScheduledPreloadedTransition>,
    transition_scheduler: &mut super::automix::AudioClockScheduler,
) {
    let PreparedOutputRecovery {
        snapshot,
        candidate,
    } = result;
    let attempt = coordinator.inflight.filter(|attempt| {
        attempt.recovery_id == snapshot.recovery_id
            && attempt.output_generation == snapshot.output_generation
    });
    let Some(attempt) = attempt else {
        if let Ok(candidate) = candidate {
            candidate.discard();
        }
        return;
    };
    coordinator.inflight = None;
    let candidate = match coordinator.inflight_failure.take() {
        Some(failure) if failure.generation == snapshot.output_generation.0 => {
            if let Ok(candidate) = candidate {
                candidate.discard();
            }
            Err(failure.error)
        }
        _ => candidate,
    };

    let source_changed = coordinator.source_revision != snapshot.source_revision
        || current_context != snapshot.context.as_ref();
    let superseded = source_changed
        || coordinator.pending_reason.is_some()
        || coordinator.desired_selection != snapshot.requested_selection;
    if superseded {
        if let Ok(candidate) = candidate {
            candidate.discard();
        }
        let retained_base_is_current = coordinator.base.as_ref().is_some_and(|base| {
            base.source_revision == coordinator.source_revision
                && base.context.as_ref() == current_context
        });
        if source_changed && !retained_base_is_current {
            coordinator.base = None;
        }
        let reason = coordinator.pending_reason.take().unwrap_or(snapshot.reason);
        request_output_recovery(
            coordinator,
            worker,
            device_signals,
            event_tx,
            player,
            state,
            current_context,
            current_buffer,
            preloaded_sinks,
            scheduled_transition,
            transition_scheduler,
            reason,
            None,
        );
        return;
    }

    match candidate {
        Ok(mut candidate) => {
            let Some(base) = coordinator.base.take() else {
                candidate.discard();
                return;
            };
            let resolved_selection = candidate.selected_device_id();
            let active_device = candidate.active_device().clone();
            let final_intent = base.intent;
            candidate.restore_anchors(base.anchors);
            if final_intent == OutputRecoveryIntent::Playing
                && !matches!(&base.source, OutputRecoverySource::Idle)
            {
                candidate.resume();
            }
            candidate.activate_current_runtime();
            let previous = std::mem::replace(player, candidate);
            previous.discard();

            if let OutputRecoverySource::Streaming { shared_buffer, .. } = &base.source
                && let Some(context) = base.context.as_ref()
            {
                setup_buffer_callback(shared_buffer, buffer_mailbox, context);
            }
            update_state_from_player(player, state);
            state.set_current_path(output_recovery_source_path(&base.source));

            coordinator.active_output_generation = snapshot.output_generation;
            coordinator.desired_selection = if snapshot.requested_selection.is_some() {
                resolved_selection.clone()
            } else {
                None
            };
            coordinator.selection_degraded = false;
            coordinator.output_broken = false;
            coordinator.retry_at = None;
            coordinator.pending_reason = None;
            coordinator.stall_detector.reset();

            if let (Some(context), Some(nonce)) = (base.context.as_ref(), base.pending_seek) {
                let _ = event_tx.send(AudioEvent::SeekComplete {
                    context: context.clone(),
                    nonce,
                    position: player.get_info().position,
                });
            }

            let _ = event_tx.send(AudioEvent::OutputRecovered {
                recovery_id: snapshot.recovery_id,
                output_generation: snapshot.output_generation,
                reason: snapshot.reason,
                requested_selection: snapshot.requested_selection,
                resolved_selection,
                active_device,
                context: base.context,
                position: player.get_info().position,
                intent: final_intent,
            });
        }
        Err(error) => {
            coordinator.output_broken = true;
            if should_retry_output(attempt.retry_count, &error) {
                coordinator.retry_at = Some((
                    Instant::now() + OUTPUT_RECOVERY_RETRY_DELAY,
                    snapshot.reason,
                ));
                let _ = event_tx.send(AudioEvent::OutputRecoveryRetryScheduled {
                    recovery_id: snapshot.recovery_id,
                    reason: snapshot.reason,
                    requested_selection: snapshot.requested_selection,
                    error,
                });
            } else {
                let base = coordinator.base.as_ref();
                let _ = event_tx.send(AudioEvent::OutputRecoveryFailed {
                    recovery_id: snapshot.recovery_id,
                    reason: snapshot.reason,
                    requested_selection: snapshot.requested_selection,
                    context: base.and_then(|base| base.context.clone()),
                    position: base.map_or(snapshot.position, |base| base.position),
                    error,
                });
            }
        }
    }
}

pub struct AudioThreadHandle {
    pub handle: AudioHandle,
    pub event_rx: Option<super::events::AudioEventReceiver>,
    thread_handle: Option<JoinHandle<()>>,
    device_watcher: Option<DeviceWatcher>,
}

impl AudioThreadHandle {
    pub fn take_event_rx(&mut self) -> Option<super::events::AudioEventReceiver> {
        self.event_rx.take()
    }
}

impl Drop for AudioThreadHandle {
    fn drop(&mut self) {
        if let Some(mut watcher) = self.device_watcher.take() {
            watcher.stop();
        }
        self.handle.shutdown();
        // Intentionally detach in every case. The audio thread owns its backend
        // resources and must never be joined from arbitrary UI teardown paths.
        let _ = self.thread_handle.take();
    }
}

/// Spawn the audio thread
///
/// Creates an AudioPlayer in a dedicated thread and returns handles for
/// communication. The audio thread processes commands and sends events.
///
/// # Arguments
/// * `device_name` - Optional audio output device name
/// * `chain` - Audio processing chain (EQ, preamp, etc.)
///
/// # Returns
/// * `AudioThreadHandle` containing the handle and event receiver
pub fn spawn_audio_thread_with(
    device_name: Option<&str>,
    chain: AudioProcessingChain,
    spawn_worker: WorkerSpawner,
) -> PlaybackResult<AudioThreadHandle> {
    // Create channels
    let (command_tx, command_rx) = audio_command_channel();
    let (event_tx, event_rx) = audio_event_channel();
    let latest_controls = LatestControlMailbox::new(command_tx.clone());
    let device_signals = DeviceSignalMailbox::new(command_tx.clone());
    let (preparation_result_tx, preparation_result_rx) =
        tokio::sync::mpsc::channel(STREAMING_PREPARATION_RESULT_CAPACITY);
    let preparation_pool = StreamingPreparationPool::new(preparation_result_tx, spawn_worker)?;
    let (seek_result_tx, seek_result_rx) =
        tokio::sync::mpsc::channel(STREAMING_SEEK_RESULT_CAPACITY);
    let seek_worker = StreamingSeekWorker::new(seek_result_tx, spawn_worker)?;
    let (output_recovery_result_tx, output_recovery_result_rx) = tokio::sync::mpsc::channel(2);
    let output_recovery_worker =
        OutputRecoveryWorker::new(output_recovery_result_tx, spawn_worker)?;

    // Create shared state
    let state = SharedPlaybackState::new();
    let state_clone = state.clone();

    // The mailbox owns the only callback wake sender; the audio thread itself
    // does not need a command sender once the handle has been created.
    let buffer_mailbox = BufferDataMailbox::new(command_tx.clone());

    // Create handle for UI
    let handle = AudioHandle::new(command_tx, latest_controls.clone(), state);
    let generation_controller = handle.generation_controller();

    // Clone device name for thread
    let device_name_owned = device_name.map(|s| s.to_string());
    let initial_requested_selection = device_name_owned.clone();
    let device_signals_for_actor = device_signals.clone();
    let output_failure_signals = device_signals.clone();
    let (startup_tx, startup_rx) = std::sync::mpsc::sync_channel(1);

    // Spawn audio thread
    let thread_handle = spawn_worker(
        "audio-player",
        "audio_control_actor",
        Box::new(move || {
            // Create player in audio thread
            let output_failure_callback: device::OutputFailureCallback =
                std::sync::Arc::new(move |error| {
                    output_failure_signals.publish_output_failure(1, error);
                });
            let player_result = initialize_output(device_name_owned.as_deref(), |selection| {
                AudioPlayer::with_device_observer(
                    selection,
                    chain.clone(),
                    std::sync::Arc::clone(&output_failure_callback),
                )
            });

            match player_result {
                Ok(initial_output) => {
                    if let Some(error) = initial_output.fallback_from.as_ref() {
                        tracing::warn!(
                            %error,
                            "Configured audio output is unavailable; using the system default temporarily"
                        );
                    }
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build();
                    match runtime {
                        Ok(runtime) => {
                            let _ = startup_tx.send(Ok(()));
                            runtime.block_on(audio_thread_main(
                                initial_output.output,
                                command_rx,
                                buffer_mailbox,
                                latest_controls,
                                event_tx,
                                state_clone,
                                generation_controller,
                                device_signals_for_actor,
                                preparation_pool,
                                preparation_result_rx,
                                seek_worker,
                                seek_result_rx,
                                output_recovery_worker,
                                output_recovery_result_rx,
                                initial_requested_selection,
                            ));
                        }
                        Err(error) => {
                            let startup_error = PlaybackError::ControlUnavailable(format!(
                                "failed to create audio control runtime: {error}"
                            ));
                            let _ = startup_tx.send(Err(startup_error));
                            tracing::error!("Failed to create audio control runtime: {}", error);
                        }
                    }
                }
                Err(error) => {
                    let _ = startup_tx.send(Err(error.clone()));
                    tracing::error!("Failed to create audio player: {}", error);
                }
            }
        }),
    )
    .map_err(|error| PlaybackError::ControlUnavailable(error.to_string()))?;

    match startup_rx.recv_timeout(AUDIO_STARTUP_TIMEOUT) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(error),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            handle.shutdown();
            return Err(PlaybackError::ControlUnavailable(
                "audio control actor did not become ready before the startup deadline".to_string(),
            ));
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            return Err(PlaybackError::ControlUnavailable(
                "audio control actor stopped during startup".to_string(),
            ));
        }
    }

    let watcher_signals = device_signals.clone();
    let watcher_supported = DeviceWatcher::is_supported();
    let device_watcher = match DeviceWatcher::new(Box::new(move |change| {
        watcher_signals.publish_topology(device::get_audio_devices(), change.default_changed);
    })) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            tracing::warn!(
                error = %error,
                watcher_supported,
                "Native audio device watcher is unavailable"
            );
            None
        }
    };
    device_signals.publish_topology(device::get_audio_devices(), false);

    Ok(AudioThreadHandle {
        handle,
        event_rx: Some(event_rx),
        thread_handle: Some(thread_handle),
        device_watcher,
    })
}

/// Main loop for the audio thread
///
/// Processes commands from the UI thread and updates shared state.
/// The control actor waits on ordered lifecycle commands, immutable streaming
/// preparation results, or a coalesced maintenance deadline. Periodic work is
/// never represented as a critical command.
#[expect(
    clippy::too_many_arguments,
    reason = "audio actor entry owns the complete runtime channel set; remove when AudioThreadContext owns those channels"
)]
async fn audio_thread_main(
    mut player: AudioPlayer,
    mut command_rx: AudioCommandReceiver,
    buffer_mailbox: BufferDataMailbox,
    latest_controls: LatestControlMailbox,
    event_tx: AudioEventSender,
    state: SharedPlaybackState,
    generation: super::identity::PlaybackGenerationController,
    device_signals: DeviceSignalMailbox,
    preparation_pool: StreamingPreparationPool,
    mut preparation_result_rx: tokio::sync::mpsc::Receiver<StreamingPreparationResult>,
    seek_worker: StreamingSeekWorker,
    mut seek_result_rx: tokio::sync::mpsc::Receiver<StreamingSeekResult>,
    output_recovery_worker: OutputRecoveryWorker,
    mut output_recovery_result_rx: tokio::sync::mpsc::Receiver<PreparedOutputRecovery>,
    initial_requested_selection: Option<String>,
) {
    tracing::info!("Audio thread started");

    let mut output_recovery = OutputRecoveryCoordinator::new(
        initial_requested_selection.clone(),
        player.selected_device_id(),
    );
    let _ = event_tx.send(AudioEvent::OutputReady {
        requested_selection: initial_requested_selection,
        resolved_selection: player.selected_device_id(),
        active_device: player.active_device().clone(),
        output_generation: output_recovery.active_output_generation,
    });

    // Storage for preloaded sinks (request_id -> PreloadedSink)
    let mut preloaded_sinks: HashMap<u64, PreloadedSink> = HashMap::new();

    // Current streaming buffer reference (for data availability checks)
    // Set when PlayStreaming command is processed, cleared on Play/Stop
    let mut current_buffer: Option<SharedBuffer> = None;

    let mut current_context: Option<super::identity::PlaybackContext> = None;
    let mut pause_after_preparation: Option<super::identity::PlaybackContext> = None;
    let mut finished_guard = FinishedGuard::default();
    let mut scheduled_transition: Option<ScheduledPreloadedTransition> = None;
    let mut deferred_streaming_seeks: HashMap<
        super::identity::PlaybackGeneration,
        DeferredStreamingSeek,
    > = HashMap::new();
    let mut transition_scheduler = super::automix::AudioClockScheduler::new(Duration::from_millis(
        super::automix::SCHEDULER_HORIZON_MS,
    ));

    let mut switching: Option<(AudioCommand, Instant)> = None;
    let mut queued = None;
    let mut next_maintenance = tokio::time::Instant::now() + CONTROL_MAINTENANCE_INTERVAL;

    loop {
        // A scheduled transition must not wait for the coarse periodic tick:
        // wake at its audio-clock deadline so the handoff lands within timer
        // resolution instead of up to one maintenance interval late.
        let wake_at = transition_wake_deadline(
            transition_scheduler.next_deadline().filter(|_| {
                !player.has_pending_pause() && state.get_info().status == PlaybackStatus::Playing
            }),
            &player.get_info(),
            tokio::time::Instant::now(),
        )
        .map_or(next_maintenance, |deadline| deadline.min(next_maintenance));
        let completing_switch = switching.as_ref().is_some_and(|(_, started)| {
            player.switch_fade_complete() || started.elapsed() >= Duration::from_millis(500)
        });
        let event = if completing_switch {
            ControlEvent::Command(switching.take().unwrap().0)
        } else if let Some(command) = queued.take() {
            ControlEvent::Command(command)
        } else {
            next_control_event(
                &mut command_rx,
                &mut preparation_result_rx,
                &mut seek_result_rx,
                &mut output_recovery_result_rx,
                if switching.is_some() || player.has_pending_pause() {
                    wake_at.min(tokio::time::Instant::now() + Duration::from_millis(5))
                } else {
                    wake_at
                },
            )
            .await
        };
        let now = tokio::time::Instant::now();
        let maintenance_due = now >= next_maintenance;
        if maintenance_due {
            // Missed timer wake-ups are intentionally coalesced. Never replay a
            // backlog of periodic ticks after the actor was busy.
            let lateness = now.saturating_duration_since(next_maintenance);
            if lateness > CONTROL_MAINTENANCE_INTERVAL {
                tracing::warn!(
                    lateness_ms = lateness.as_millis(),
                    "Audio control maintenance deadline was delayed"
                );
            }
            next_maintenance = now + CONTROL_MAINTENANCE_INTERVAL;
        }

        let device_batch = device_signals.take();
        let topology_retry = device_batch
            .devices
            .as_deref()
            .is_some_and(|devices| output_recovery.should_retry_after_topology(devices));
        if let Some(devices) = device_batch.devices {
            let _ = event_tx.send(AudioEvent::DevicesChanged {
                devices,
                default_device_id: device_batch.default_device_id,
            });
        }
        if device_batch.default_changed && output_recovery.desired_selection.is_none() {
            tracing::info!("System default audio output changed");
            request_output_recovery(
                &mut output_recovery,
                &output_recovery_worker,
                &device_signals,
                &event_tx,
                &mut player,
                &state,
                current_context.as_ref(),
                current_buffer.as_ref(),
                &mut preloaded_sinks,
                &mut scheduled_transition,
                &mut transition_scheduler,
                OutputRecoveryReason::DefaultDeviceChanged,
                None,
            );
        } else if topology_retry {
            request_output_recovery(
                &mut output_recovery,
                &output_recovery_worker,
                &device_signals,
                &event_tx,
                &mut player,
                &state,
                current_context.as_ref(),
                current_buffer.as_ref(),
                &mut preloaded_sinks,
                &mut scheduled_transition,
                &mut transition_scheduler,
                OutputRecoveryReason::ExplicitRetry,
                None,
            );
        }
        if let Some(failure) = device_batch.output_failure {
            if output_recovery.active_failure_is_actionable(failure.generation) {
                tracing::warn!(
                    output_generation = failure.generation,
                    error = %failure.error,
                    "Audio output stream reported a runtime failure"
                );
                request_output_recovery(
                    &mut output_recovery,
                    &output_recovery_worker,
                    &device_signals,
                    &event_tx,
                    &mut player,
                    &state,
                    current_context.as_ref(),
                    current_buffer.as_ref(),
                    &mut preloaded_sinks,
                    &mut scheduled_transition,
                    &mut transition_scheduler,
                    OutputRecoveryReason::StreamFailed,
                    None,
                );
            } else if output_recovery.inflight_failure_is_actionable(failure.generation) {
                tracing::warn!(
                    output_generation = failure.generation,
                    error = %failure.error,
                    "Prepared audio output failed before commit"
                );
                output_recovery.inflight_failure = Some(failure);
            } else {
                tracing::debug!(
                    output_generation = failure.generation,
                    active_output_generation = output_recovery.active_output_generation.0,
                    "Ignored stale audio output failure"
                );
            }
        }

        if maintenance_due {
            poll_output_recovery_retry(
                &mut output_recovery,
                &output_recovery_worker,
                &device_signals,
                &event_tx,
                &player,
                Instant::now(),
            );
            let playback_info = state.get_info();
            // A naturally finished source and a decoder held back by the
            // starvation gate both stop the clock without any device fault;
            // neither may be reported as an output stall.
            let stall_eligible = !output_recovery.is_recovering()
                && !output_recovery.output_broken
                && player.has_current_sink()
                && current_context.is_some()
                && playback_info.status == PlaybackStatus::Playing
                && !playback_reached_end(&player, current_buffer.as_ref())
                && !player.starvation_engaged();
            let stalled = output_recovery.stall_detector.sample(
                Instant::now(),
                player.get_info().position,
                stall_eligible,
            );
            if stalled {
                request_output_recovery(
                    &mut output_recovery,
                    &output_recovery_worker,
                    &device_signals,
                    &event_tx,
                    &mut player,
                    &state,
                    current_context.as_ref(),
                    current_buffer.as_ref(),
                    &mut preloaded_sinks,
                    &mut scheduled_transition,
                    &mut transition_scheduler,
                    OutputRecoveryReason::OutputStalled,
                    None,
                );
            }
        }

        let cmd = match event {
            ControlEvent::Closed => {
                seek_worker.cancel_active();
                preparation_pool.cancel_active_playback();
                cancel_current_streaming_buffer(&mut current_buffer);
                for (_, preloaded) in preloaded_sinks.drain() {
                    cancel_preloaded_streaming_buffer(&preloaded);
                }
                player.stop();
                break;
            }
            ControlEvent::Maintenance => {
                if run_control_maintenance(
                    &mut player,
                    &buffer_mailbox,
                    &latest_controls,
                    &event_tx,
                    &state,
                    &generation,
                    &preparation_pool,
                    &mut current_buffer,
                    &mut current_context,
                    &mut finished_guard,
                    &mut preloaded_sinks,
                    &mut scheduled_transition,
                    &mut transition_scheduler,
                    maintenance_due,
                ) {
                    break;
                }
                continue;
            }
            ControlEvent::Prepared(prepared) => {
                if matches!(&prepared, StreamingPreparationResult::Playback(_)) {
                    output_recovery.note_source_changed();
                }
                handle_streaming_preparation_result(
                    prepared,
                    &mut player,
                    &buffer_mailbox,
                    &event_tx,
                    &state,
                    &generation,
                    &preparation_pool,
                    &mut current_buffer,
                    &mut current_context,
                    &mut pause_after_preparation,
                    &mut finished_guard,
                    &mut preloaded_sinks,
                    &mut scheduled_transition,
                    &mut transition_scheduler,
                );
                if run_control_maintenance(
                    &mut player,
                    &buffer_mailbox,
                    &latest_controls,
                    &event_tx,
                    &state,
                    &generation,
                    &preparation_pool,
                    &mut current_buffer,
                    &mut current_context,
                    &mut finished_guard,
                    &mut preloaded_sinks,
                    &mut scheduled_transition,
                    &mut transition_scheduler,
                    maintenance_due,
                ) {
                    break;
                }
                continue;
            }
            ControlEvent::StreamingSeekFinished(result) => {
                handle_streaming_seek_result(
                    result,
                    &mut player,
                    &seek_worker,
                    &buffer_mailbox,
                    &event_tx,
                    &state,
                    &generation,
                    &mut current_buffer,
                    &mut current_context,
                    &mut deferred_streaming_seeks,
                );
                if run_control_maintenance(
                    &mut player,
                    &buffer_mailbox,
                    &latest_controls,
                    &event_tx,
                    &state,
                    &generation,
                    &preparation_pool,
                    &mut current_buffer,
                    &mut current_context,
                    &mut finished_guard,
                    &mut preloaded_sinks,
                    &mut scheduled_transition,
                    &mut transition_scheduler,
                    maintenance_due,
                ) {
                    break;
                }
                continue;
            }
            ControlEvent::OutputRecoveryFinished(result) => {
                handle_output_recovery_result(
                    *result,
                    &mut output_recovery,
                    &output_recovery_worker,
                    &device_signals,
                    &mut player,
                    &buffer_mailbox,
                    &event_tx,
                    &state,
                    current_buffer.as_ref(),
                    current_context.as_ref(),
                    &mut preloaded_sinks,
                    &mut scheduled_transition,
                    &mut transition_scheduler,
                );
                if run_control_maintenance(
                    &mut player,
                    &buffer_mailbox,
                    &latest_controls,
                    &event_tx,
                    &state,
                    &generation,
                    &preparation_pool,
                    &mut current_buffer,
                    &mut current_context,
                    &mut finished_guard,
                    &mut preloaded_sinks,
                    &mut scheduled_transition,
                    &mut transition_scheduler,
                    maintenance_due,
                ) {
                    break;
                }
                continue;
            }
            ControlEvent::Command(cmd) => cmd,
        };

        let interrupts_switch = cmd.replaces_source()
            || matches!(
                &cmd,
                AudioCommand::Pause { .. }
                    | AudioCommand::Resume { .. }
                    | AudioCommand::Seek { .. }
                    | AudioCommand::SwitchDevice { .. }
            );
        let (cmd, completing_switch) =
            if interrupts_switch && let Some((pending, started)) = switching.take() {
                if cmd.resolves(&pending) {
                    switching = Some((cmd, started));
                    continue;
                }
                queued = Some(cmd);
                (pending, true)
            } else {
                (cmd, completing_switch)
            };
        if !completing_switch {
            let replace = cmd.replaces_source();
            let detach = replace || matches!(cmd, AudioCommand::SwitchDevice { .. });
            if replace {
                output_recovery.note_source_changed();
            }
            if detach || matches!(cmd, AudioCommand::Seek { .. }) {
                cancel_scheduled_transition(
                    &mut scheduled_transition,
                    &mut transition_scheduler,
                    &mut preloaded_sinks,
                );
            }
            if detach {
                seek_worker.cancel_active();
                preparation_pool.cancel_active_playback();
            }
        }
        // Every command path falls through to the shared maintenance pass
        // below. Early exits must leave this block rather than `continue` the
        // actor loop, otherwise a due maintenance tick (finish detection,
        // transition deadlines, fade completion) would be silently dropped.
        'command: {
            if !completing_switch
                && cmd
                    .fade_owner()
                    .is_some_and(|owner| generation.accepts(owner))
                && state.get_info().status == PlaybackStatus::Playing
                && player.begin_switch_fade()
            {
                switching = Some((cmd, Instant::now()));
                break 'command;
            }
            match cmd {
                AudioCommand::Play {
                    context,
                    request_id,
                    path,
                    fade_in,
                    track_gain,
                } => {
                    if !generation.accepts(&context) {
                        break 'command;
                    }
                    finished_guard.reset();
                    cancel_current_streaming_buffer(&mut current_buffer);
                    // Local file playback
                    current_context = Some(context.clone());
                    handle_play(
                        &mut player,
                        &event_tx,
                        &state,
                        context,
                        request_id,
                        path,
                        fade_in,
                        track_gain,
                    );
                }

                AudioCommand::LoadPaused {
                    context,
                    request_id,
                    path,
                    position,
                    track_gain,
                } => {
                    if !generation.accepts(&context) {
                        break 'command;
                    }
                    finished_guard.reset();
                    cancel_current_streaming_buffer(&mut current_buffer);
                    current_context = Some(context.clone());
                    handle_load_paused(
                        &mut player,
                        &event_tx,
                        &state,
                        context,
                        request_id,
                        path,
                        position,
                        track_gain,
                    );
                }

                AudioCommand::LoadPausedStreaming {
                    context,
                    request_id,
                    buffer,
                    duration,
                    cache_path,
                    position,
                    track_gain,
                } => {
                    if !generation.accepts(&context) {
                        break 'command;
                    }
                    cancel_current_streaming_buffer(&mut current_buffer);
                    current_context = None;
                    player.stop();
                    update_state_from_player(&player, &state);
                    state.set_current_path(None);
                    let error_context = context.clone();
                    pause_after_preparation = None;
                    if let Err(error) =
                        preparation_pool.prepare_playback(PlaybackPreparationRequest {
                            context,
                            request_id,
                            buffer,
                            duration,
                            cache_path,
                            track_gain,
                            mode: PlaybackPreparationMode::LoadPaused { position },
                        })
                    {
                        tracing::warn!(request_id, %error, "Streaming playback preparation rejected");
                        let _ = event_tx.send(AudioEvent::Error {
                            context: error_context,
                            request_id: Some(request_id),
                            error,
                        });
                    }
                }

                AudioCommand::PlayAt {
                    context,
                    request_id,
                    path,
                    position,
                    fade_in,
                    track_gain,
                } => {
                    if !generation.accepts(&context) {
                        break 'command;
                    }
                    finished_guard.reset();
                    cancel_current_streaming_buffer(&mut current_buffer);
                    current_context = Some(context.clone());
                    handle_play_at(
                        &mut player,
                        &event_tx,
                        &state,
                        context,
                        request_id,
                        path,
                        position,
                        fade_in,
                        track_gain,
                    );
                }

                AudioCommand::PlayStreaming {
                    context,
                    request_id,
                    buffer,
                    duration,
                    cache_path,
                    fade_in,
                    track_gain,
                } => {
                    if !generation.accepts(&context) {
                        break 'command;
                    }
                    cancel_current_streaming_buffer(&mut current_buffer);
                    current_context = None;
                    player.stop();
                    update_state_from_player(&player, &state);
                    state.set_current_path(None);
                    let error_context = context.clone();
                    pause_after_preparation = None;
                    if let Err(error) =
                        preparation_pool.prepare_playback(PlaybackPreparationRequest {
                            context,
                            request_id,
                            buffer,
                            duration,
                            cache_path,
                            track_gain,
                            mode: PlaybackPreparationMode::Play { fade_in },
                        })
                    {
                        tracing::warn!(request_id, %error, "Streaming playback preparation rejected");
                        let _ = event_tx.send(AudioEvent::Error {
                            context: error_context,
                            request_id: Some(request_id),
                            error,
                        });
                    }
                }

                AudioCommand::Pause { context, fade_out } => {
                    if !generation.accepts(&context) {
                        break 'command;
                    }
                    if let Some(base) = output_recovery
                        .base
                        .as_mut()
                        .filter(|base| base.context.as_ref() == Some(&context))
                    {
                        base.intent = OutputRecoveryIntent::Paused;
                        state.set_status(PlaybackStatus::Paused);
                        let _ = event_tx.send(AudioEvent::Paused {
                            context,
                            request_id: None,
                            position: base.position,
                        });
                        break 'command;
                    }
                    if current_context.as_ref() != Some(&context) {
                        pause_after_preparation = Some(context.clone());
                    }
                    // While buffering the sink is already silent and paused; a
                    // fade envelope would not advance until data returns, which
                    // would replay a fade-out after the user paused.
                    let buffering =
                        matches!(state.get_info().status, PlaybackStatus::Buffering { .. });
                    if fade_out && !buffering {
                        player.pause_with_fade(true);
                    } else {
                        player.pause();
                        update_state_from_player(&player, &state);
                        let pos = player.get_info().position;
                        let _ = event_tx.send(AudioEvent::Paused {
                            context,
                            request_id: None,
                            position: pos,
                        });
                    }
                }

                AudioCommand::Resume { context, fade_in } => {
                    if !generation.accepts(&context) {
                        break 'command;
                    }
                    if let Some(base) = output_recovery
                        .base
                        .as_mut()
                        .filter(|base| base.context.as_ref() == Some(&context))
                    {
                        base.intent = OutputRecoveryIntent::Playing;
                        break 'command;
                    }
                    if pause_after_preparation.as_ref() == Some(&context) {
                        pause_after_preparation = None;
                    }
                    if let Some(ref buf) = current_buffer {
                        let remaining_bytes = buf.buffered_ahead();
                        let source_has_all_required_bytes =
                            buf.is_complete() || buf.remote_eof_reached();
                        if buf
                            .policy()
                            .should_enter_buffering(remaining_bytes, source_has_all_required_bytes)
                        {
                            tracing::info!(
                                "Resume: remaining {} bytes < {} (low water mark), entering Buffering",
                                remaining_bytes,
                                buf.policy().low_water_mark_bytes()
                            );
                            let position = player.get_info().position;
                            player.defer_resume(fade_in);
                            enter_buffering(
                                &mut player,
                                &state,
                                &event_tx,
                                position,
                                context.clone(),
                            );
                            break 'command;
                        }
                    }

                    if fade_in {
                        player.resume_with_fade(true);
                    } else {
                        player.resume();
                    }
                    update_state_from_player(&player, &state);
                    let _ = event_tx.send(AudioEvent::Resumed { context });
                }

                AudioCommand::Stop { context, .. } => {
                    if !generation.accepts(&context) {
                        break 'command;
                    }
                    cancel_current_streaming_buffer(&mut current_buffer);
                    current_context = None;
                    pause_after_preparation = None;
                    player.stop();
                    update_state_from_player(&player, &state);
                    state.set_current_path(None);
                    let _ = event_tx.send(AudioEvent::Stopped {
                        context: context.clone(),
                    });
                }

                AudioCommand::Seek {
                    context,
                    nonce,
                    position,
                } => {
                    state.finish_seek_handoff();
                    if context.cancellation.is_cancelled() {
                        break 'command;
                    }
                    let recovery_seek = if output_recovery
                        .base
                        .as_ref()
                        .is_some_and(|base| base.context.as_ref() == Some(&context))
                    {
                        output_recovery.source_revision =
                            output_recovery.source_revision.wrapping_add(1);
                        if let Some(base) = output_recovery.base.as_mut() {
                            base.source_revision = output_recovery.source_revision;
                            base.position = position;
                            base.pending_seek = Some(nonce);
                        }
                        state.set_position(position);
                        true
                    } else {
                        false
                    };
                    if recovery_seek {
                        let _ = event_tx.send(AudioEvent::SeekStarted {
                            context: context.clone(),
                            nonce,
                            target_position: position,
                        });
                        request_output_recovery(
                            &mut output_recovery,
                            &output_recovery_worker,
                            &device_signals,
                            &event_tx,
                            &mut player,
                            &state,
                            current_context.as_ref(),
                            current_buffer.as_ref(),
                            &mut preloaded_sinks,
                            &mut scheduled_transition,
                            &mut transition_scheduler,
                            OutputRecoveryReason::ExplicitRetry,
                            None,
                        );
                        break 'command;
                    }
                    if current_context.as_ref() == Some(&context)
                        && let Some(shared_buffer) = current_buffer.as_ref().cloned()
                    {
                        if !generation.accepts_seek(&context, nonce) {
                            break 'command;
                        }
                        let _ = event_tx.send(AudioEvent::SeekStarted {
                            context: context.clone(),
                            nonce,
                            target_position: position,
                        });
                        match player.take_streaming_sink_for_seek(position) {
                            Ok(DetachedStreamingPlayback {
                                sink,
                                duration,
                                cache_path,
                                track_gain,
                                was_paused,
                            }) => {
                                // The old decoder and the replacement decoder share
                                // one retained window. Cancel the old reader before
                                // starting the replacement so they cannot race the
                                // authoritative reader position/window epoch.
                                player.cancel_current_streaming_reader();
                                sink.stop();
                                let buffer = StreamingBuffer::new(shared_buffer.clone());
                                let reader_cancellation = buffer.reader_cancellation();
                                submit_streaming_seek(
                                    &seek_worker,
                                    &mut player,
                                    &event_tx,
                                    &state,
                                    &generation,
                                    &mut current_buffer,
                                    &mut current_context,
                                    StreamingSeekRequest {
                                        context,
                                        nonce,
                                        position,
                                        sink,
                                        buffer,
                                        reader_cancellation,
                                        shared_buffer,
                                        duration,
                                        cache_path,
                                        track_gain,
                                        was_paused,
                                    },
                                )
                            }
                            Err(PlaybackError::Cancelled(_)) => {
                                seek_worker.cancel_active();
                                deferred_streaming_seeks.insert(
                                    context.generation,
                                    DeferredStreamingSeek {
                                        context,
                                        nonce,
                                        position,
                                    },
                                );
                            }
                            Err(error) => {
                                let _ = event_tx.send(AudioEvent::SeekFailed {
                                    context,
                                    nonce,
                                    error,
                                });
                            }
                        }
                    } else if current_context.as_ref() == Some(&context) && current_buffer.is_none()
                    {
                        handle_seek(
                            &mut player,
                            &event_tx,
                            &state,
                            &generation,
                            context,
                            nonce,
                            position,
                        );
                    } else if generation.accepts_seek(&context, nonce) {
                        let _ = event_tx.send(AudioEvent::SeekFailed {
                            context,
                            nonce,
                            error: PlaybackError::ControlUnavailable(
                                "audio source is still preparing".to_string(),
                            ),
                        });
                    }
                    finished_guard.reset();
                }

                AudioCommand::CreatePreloadSink {
                    identity,
                    path,
                    track_gain,
                } => {
                    if !generation.accepts_preload(&identity) {
                        break 'command;
                    }
                    let error_identity = identity.clone();
                    if let Err(error) =
                        preparation_pool.prepare_preload(PreloadPreparationRequest {
                            identity,
                            source: PreloadSourceRequest::Local { path },
                            track_gain,
                        })
                    {
                        tracing::warn!(
                            request_id = error_identity.request_id,
                            %error,
                            "Local preload preparation rejected"
                        );
                        let _ = event_tx.send(AudioEvent::PreloadFailed {
                            identity: error_identity,
                            error,
                        });
                    }
                }

                AudioCommand::CreatePreloadSinkStreaming {
                    identity,
                    buffer,
                    duration,
                    track_gain,
                } => {
                    if !generation.accepts_preload(&identity) {
                        break 'command;
                    }
                    let error_identity = identity.clone();
                    if let Err(error) =
                        preparation_pool.prepare_preload(PreloadPreparationRequest {
                            identity,
                            source: PreloadSourceRequest::Streaming { buffer, duration },
                            track_gain,
                        })
                    {
                        tracing::warn!(
                            request_id = error_identity.request_id,
                            %error,
                            "Streaming preload preparation rejected"
                        );
                        let _ = event_tx.send(AudioEvent::PreloadFailed {
                            identity: error_identity,
                            error,
                        });
                    }
                }

                AudioCommand::PlayPreloaded {
                    context: owner,
                    identity,
                    playback_request_id,
                    fade_in,
                    transition,
                } => {
                    if !generation.accepts(&owner) {
                        break 'command;
                    }
                    let preloaded =
                        match take_healthy_preloaded_sink(&mut preloaded_sinks, &identity) {
                            Ok(preloaded) => preloaded,
                            Err(failure) => {
                                tracing::warn!(
                                    request_id = identity.request_id,
                                    generation = identity.generation.0,
                                    error = %failure.error,
                                    "Rejected preload before immediate promotion"
                                );
                                let _ = event_tx.send(AudioEvent::Error {
                                    context: owner,
                                    request_id: Some(playback_request_id),
                                    error: failure.error,
                                });
                                break 'command;
                            }
                        };
                    let will_overlap = match player.preloaded_will_overlap(&transition) {
                        Ok(will_overlap) => will_overlap,
                        Err(error) => {
                            clear_preloaded_buffer_callback(&preloaded);
                            let _ = event_tx.send(AudioEvent::Error {
                                context: owner,
                                request_id: Some(playback_request_id),
                                error,
                            });
                            break 'command;
                        }
                    };
                    let Some(context) = generation.activate_preloaded_generation(&identity) else {
                        clear_preloaded_buffer_callback(&preloaded);
                        break 'command;
                    };
                    finished_guard.reset();
                    let outgoing_shared_buffer = if will_overlap {
                        current_buffer
                            .take()
                            .inspect(SharedBuffer::clear_buffer_callback)
                    } else {
                        cancel_current_streaming_buffer(&mut current_buffer);
                        None
                    };
                    // Keep the preload's source identity separate from the new playback generation.
                    current_buffer = preloaded.shared_buffer.clone();
                    current_context = Some(context.clone());
                    handle_play_preloaded(
                        &mut player,
                        &buffer_mailbox,
                        &event_tx,
                        &state,
                        context,
                        playback_request_id,
                        preloaded,
                        outgoing_shared_buffer,
                        fade_in,
                        transition,
                    );
                }

                AudioCommand::SchedulePreloadedTransition {
                    owner,
                    identity,
                    playback_request_id,
                    trigger_at,
                    fade_in,
                    transition,
                } => {
                    let owner_current = generation.accepts(&owner);
                    let preload_ready = preloaded_sinks
                        .get(&identity.request_id)
                        .is_some_and(|preloaded| preloaded.identity == identity);
                    if !owner_current {
                        break 'command;
                    }
                    if !transition.authorized(player.processing_chain().automix_revision())
                        || !generation.accepts_preload(&identity)
                        || owner.generation != identity.generation
                        || owner.cancellation != identity.cancellation
                        || !preload_ready
                    {
                        release_preloaded_identity(&mut preloaded_sinks, &identity);
                        let _ = event_tx.send(AudioEvent::Error {
                            context: owner,
                            request_id: Some(playback_request_id),
                            error: PlaybackError::Cancelled(
                                "scheduled preload is no longer ready".to_string(),
                            ),
                        });
                        break 'command;
                    }
                    if let Some(error) = preload_promotion_error(&preloaded_sinks, &identity) {
                        tracing::warn!(
                            request_id = identity.request_id,
                            generation = identity.generation.0,
                            %error,
                            "Rejected unhealthy streaming preload before scheduling promotion"
                        );
                        release_preloaded_identity(&mut preloaded_sinks, &identity);
                        let _ = event_tx.send(AudioEvent::Error {
                            context: owner,
                            request_id: Some(playback_request_id),
                            error,
                        });
                        break 'command;
                    }
                    if let Some(existing) = scheduled_transition.as_ref() {
                        if existing.identity == identity
                            && existing.transition.group == transition.group
                        {
                            break 'command;
                        }
                        if existing.identity == identity {
                            let existing = scheduled_transition
                                .take()
                                .expect("scheduled transition exists");
                            transition_scheduler.cancel(existing.transition.group);
                        } else {
                            cancel_scheduled_transition(
                                &mut scheduled_transition,
                                &mut transition_scheduler,
                                &mut preloaded_sinks,
                            );
                        }
                    }
                    preseek_automix_entry(&mut preloaded_sinks, &identity, &transition);
                    transition_scheduler.schedule(transition.group, trigger_at);
                    scheduled_transition = Some(ScheduledPreloadedTransition {
                        owner,
                        identity,
                        playback_request_id,
                        fade_in,
                        transition,
                    });
                }

                AudioCommand::CancelScheduledTransition { owner } => {
                    if scheduled_transition
                        .as_ref()
                        .is_some_and(|scheduled| scheduled.owner == owner)
                    {
                        cancel_scheduled_transition(
                            &mut scheduled_transition,
                            &mut transition_scheduler,
                            &mut preloaded_sinks,
                        );
                    }
                }

                AudioCommand::ReleasePreload { identity } => {
                    if scheduled_transition
                        .as_ref()
                        .is_some_and(|scheduled| scheduled.identity == identity)
                    {
                        cancel_scheduled_transition(
                            &mut scheduled_transition,
                            &mut transition_scheduler,
                            &mut preloaded_sinks,
                        );
                        break 'command;
                    }
                    // Exact-identity cleanup is allowed for stale generations; unlike publication,
                    // releasing an old sink must not leak resources after generation rollover.
                    if preloaded_sinks
                        .get(&identity.request_id)
                        .is_some_and(|preloaded| preloaded.identity == identity)
                    {
                        let preloaded = preloaded_sinks
                            .remove(&identity.request_id)
                            .expect("preload exists");
                        cancel_preloaded_streaming_buffer(&preloaded);
                        tracing::debug!("Released stale preload sink: identity={:?}", identity);
                    }
                }

                AudioCommand::SwitchDevice { device_name } => {
                    request_output_recovery(
                        &mut output_recovery,
                        &output_recovery_worker,
                        &device_signals,
                        &event_tx,
                        &mut player,
                        &state,
                        current_context.as_ref(),
                        current_buffer.as_ref(),
                        &mut preloaded_sinks,
                        &mut scheduled_transition,
                        &mut transition_scheduler,
                        OutputRecoveryReason::ManualSelection,
                        Some(device_name),
                    );
                }

                AudioCommand::RetryOutput => {
                    request_output_recovery(
                        &mut output_recovery,
                        &output_recovery_worker,
                        &device_signals,
                        &event_tx,
                        &mut player,
                        &state,
                        current_context.as_ref(),
                        current_buffer.as_ref(),
                        &mut preloaded_sinks,
                        &mut scheduled_transition,
                        &mut transition_scheduler,
                        OutputRecoveryReason::ExplicitRetry,
                        None,
                    );
                }

                AudioCommand::LatestMailboxWake => {}

                AudioCommand::BufferDataAvailable => {
                    while let Some(update) = buffer_mailbox.take_latest() {
                        handle_buffer_data_update(
                            &mut player,
                            &event_tx,
                            &state,
                            &generation,
                            current_buffer.as_ref(),
                            update,
                        );
                    }
                }

                AudioCommand::DeviceSignalWake => {}
            }
        }
        if completing_switch {
            player.undo_switch_fade();
        }

        if run_control_maintenance(
            &mut player,
            &buffer_mailbox,
            &latest_controls,
            &event_tx,
            &state,
            &generation,
            &preparation_pool,
            &mut current_buffer,
            &mut current_context,
            &mut finished_guard,
            &mut preloaded_sinks,
            &mut scheduled_transition,
            &mut transition_scheduler,
            maintenance_due,
        ) {
            break;
        }
    }

    tracing::info!("Audio thread exiting (command channel closed)");
}

#[expect(
    clippy::too_many_arguments,
    reason = "maintenance operates on actor-owned clocks and mailboxes; remove when ControlMaintenanceContext is introduced"
)]
fn run_control_maintenance(
    player: &mut AudioPlayer,
    buffer_mailbox: &BufferDataMailbox,
    latest_controls: &LatestControlMailbox,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    generation: &super::identity::PlaybackGenerationController,
    preparation_pool: &StreamingPreparationPool,
    current_buffer: &mut Option<SharedBuffer>,
    current_context: &mut Option<super::identity::PlaybackContext>,
    finished_guard: &mut FinishedGuard,
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    scheduled_transition: &mut Option<ScheduledPreloadedTransition>,
    transition_scheduler: &mut super::automix::AudioClockScheduler,
    force_tick: bool,
) -> bool {
    let (latest_volume, tick_pending, shutdown) = latest_controls.take();
    if let Some(volume) = latest_volume {
        player.set_volume(volume);
        state.set_volume(volume);
    }
    while let Some(update) = buffer_mailbox.take_latest() {
        handle_buffer_data_update(
            player,
            event_tx,
            state,
            generation,
            current_buffer.as_ref(),
            update,
        );
    }
    let stream_terminated = terminate_terminal_stream(
        player,
        event_tx,
        state,
        generation,
        current_buffer,
        current_context,
    );
    if (tick_pending || force_tick) && !stream_terminated {
        process_tick(
            player,
            state,
            event_tx,
            current_buffer.as_ref(),
            current_context.as_ref(),
        );
    }
    if let Some(context) = shutdown {
        preparation_pool.cancel_active_playback();
        cancel_scheduled_transition(scheduled_transition, transition_scheduler, preloaded_sinks);
        handle_shutdown(
            player,
            event_tx,
            state,
            current_buffer,
            preloaded_sinks,
            context,
        );
        return true;
    }

    // The audio clock stops when the outgoing source ends. If that happens
    // before the scheduled deadline (metadata duration longer than the real
    // audio), the deadline would never be reached; promote immediately.
    let outgoing_ended = playback_reached_end(player, current_buffer.as_ref());
    let info = player.get_info();
    let advancing = info.status == PlaybackStatus::Playing
        && !player.has_pending_pause()
        && state.get_info().status == PlaybackStatus::Playing;
    let mut due_transition = if advancing {
        transition_scheduler.poll(info.position)
    } else {
        None
    };
    if due_transition.is_none()
        && advancing
        && outgoing_ended
        && let Some(group) = scheduled_transition
            .as_ref()
            .map(|scheduled| scheduled.transition.group)
    {
        due_transition = transition_scheduler.force(group);
        if due_transition.is_some() {
            tracing::info!(
                group = group.0,
                "Outgoing source ended before its scheduled transition; promoting now"
            );
        }
    }
    if let Some(action) = due_transition
        && scheduled_transition
            .as_ref()
            .is_some_and(|scheduled| scheduled.transition.group == action.group)
    {
        let scheduled = scheduled_transition
            .take()
            .expect("matching scheduled transition exists");
        let owner_current = generation.accepts(&scheduled.owner);
        if outgoing_ended
            && owner_current
            && let Some(context) = current_context.as_ref()
        {
            // The app owns this handoff through its pending request. A failed
            // promotion is reported as that request's error; a parallel
            // `Finished` for the outgoing generation would advance twice.
            let _ = finished_guard.try_mark(context.generation);
        }
        if owner_current
            && generation.accepts_preload(&scheduled.identity)
            && preloaded_sinks
                .get(&scheduled.identity.request_id)
                .is_some_and(|preloaded| preloaded.identity == scheduled.identity)
        {
            match take_healthy_preloaded_sink(preloaded_sinks, &scheduled.identity) {
                Err(failure) => {
                    tracing::warn!(
                        request_id = scheduled.identity.request_id,
                        generation = scheduled.identity.generation.0,
                        error = %failure.error,
                        "Rejected preload at scheduled promotion deadline"
                    );
                    let _ = event_tx.send(AudioEvent::Error {
                        context: scheduled.owner,
                        request_id: Some(scheduled.playback_request_id),
                        error: failure.error,
                    });
                }
                Ok(preloaded) => {
                    let will_overlap = match player.preloaded_will_overlap(&scheduled.transition) {
                        Ok(will_overlap) => will_overlap,
                        Err(error) => {
                            clear_preloaded_buffer_callback(&preloaded);
                            let _ = event_tx.send(AudioEvent::Error {
                                context: scheduled.owner,
                                request_id: Some(scheduled.playback_request_id),
                                error,
                            });
                            return false;
                        }
                    };
                    if let Some(context) =
                        generation.activate_preloaded_generation(&scheduled.identity)
                    {
                        let mut transition = scheduled.transition;
                        if action.underrun
                            && transition.kind == super::automix::TransitionKind::Automix
                        {
                            transition =
                                transition.downgrade(super::automix::TransitionFallback::Late);
                        }
                        finished_guard.reset();
                        let outgoing_shared_buffer = if will_overlap {
                            current_buffer
                                .take()
                                .inspect(SharedBuffer::clear_buffer_callback)
                        } else {
                            cancel_current_streaming_buffer(current_buffer);
                            None
                        };
                        *current_buffer = preloaded.shared_buffer.clone();
                        *current_context = Some(context.clone());
                        handle_play_preloaded(
                            player,
                            buffer_mailbox,
                            event_tx,
                            state,
                            context,
                            scheduled.playback_request_id,
                            preloaded,
                            outgoing_shared_buffer,
                            scheduled.fade_in,
                            transition,
                        );
                    } else {
                        clear_preloaded_buffer_callback(&preloaded);
                    }
                }
            }
        } else {
            release_preloaded_identity(preloaded_sinks, &scheduled.identity);
            if owner_current {
                let _ = event_tx.send(AudioEvent::Error {
                    context: scheduled.owner,
                    request_id: Some(scheduled.playback_request_id),
                    error: PlaybackError::Cancelled(
                        "scheduled preload became unavailable before its deadline".to_string(),
                    ),
                });
            }
        }
    }

    let _ = player.poll_transition();
    player.sync_effects(
        scheduled_transition
            .as_ref()
            .map(|scheduled| &scheduled.transition),
    );

    if player.poll_pending_pause() {
        update_state_from_player(player, state);
        if let Some(context) = current_context.as_ref()
            && generation.accepts(context)
        {
            let _ = event_tx.send(AudioEvent::Paused {
                context: context.clone(),
                request_id: None,
                position: player.get_info().position,
            });
        }
    }

    check_playback_finished(
        player,
        event_tx,
        state,
        current_buffer.as_ref(),
        current_context.as_ref(),
        generation,
        finished_guard,
    );
    false
}

/// Wall-clock deadline of the next scheduled transition, derived from the
/// remaining audio time. `None` while nothing is scheduled or the clock is
/// not advancing (paused / stopped).
fn transition_wake_deadline(
    next_deadline: Option<Duration>,
    info: &super::PlaybackInfo,
    now: tokio::time::Instant,
) -> Option<tokio::time::Instant> {
    let trigger_at = next_deadline?;
    if info.status != PlaybackStatus::Playing {
        return None;
    }
    Some(now + trigger_at.saturating_sub(info.position))
}

/// The current source ended and its stream (if any) cannot supply more
/// bytes. This is exactly the condition under which `Finished` is published.
fn playback_reached_end(player: &AudioPlayer, current_buffer: Option<&SharedBuffer>) -> bool {
    player.is_finished()
        && current_buffer.is_none_or(|buffer| buffer.health() != SharedBufferHealth::Refillable)
}

fn terminate_terminal_stream(
    player: &mut AudioPlayer,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    generation: &super::identity::PlaybackGenerationController,
    current_buffer: &mut Option<SharedBuffer>,
    current_context: &mut Option<super::identity::PlaybackContext>,
) -> bool {
    let Some(buffer) = current_buffer.as_ref() else {
        return false;
    };
    let Some(context) = current_context.as_ref() else {
        return false;
    };
    if !generation.accepts(context) {
        return false;
    }

    let terminal_error = match terminal_stream_state(buffer.health()) {
        TerminalStreamState::Healthy => return false,
        TerminalStreamState::Cancelled => None,
        TerminalStreamState::Failed(error) => Some(error),
    };
    let context = context.clone();

    cancel_current_streaming_buffer(current_buffer);
    *current_context = None;
    player.stop();
    update_state_from_player(player, state);
    state.set_current_path(None);

    tracing::warn!(
        generation = context.generation.0,
        cancelled = terminal_error.is_none(),
        error = terminal_error
            .as_ref()
            .map(ToString::to_string)
            .as_deref()
            .unwrap_or("cancelled"),
        "Terminated non-refillable streaming playback"
    );
    let _ = event_tx.send(AudioEvent::Stopped {
        context: context.clone(),
    });
    if let Some(error) = terminal_error {
        let _ = event_tx.send(AudioEvent::Error {
            context,
            request_id: None,
            error,
        });
    }
    true
}

#[derive(Debug, PartialEq, Eq)]
enum TerminalStreamState {
    Healthy,
    Cancelled,
    Failed(PlaybackError),
}

fn terminal_stream_state(health: SharedBufferHealth) -> TerminalStreamState {
    match health {
        SharedBufferHealth::Refillable | SharedBufferHealth::Complete => {
            TerminalStreamState::Healthy
        }
        SharedBufferHealth::Cancelled => TerminalStreamState::Cancelled,
        SharedBufferHealth::Failed(error) => TerminalStreamState::Failed(error),
        SharedBufferHealth::CoordinatorStopped => {
            TerminalStreamState::Failed(PlaybackError::StreamingFailed(
                "streaming coordinator stopped before completion".to_string(),
            ))
        }
    }
}

fn preload_promotion_error(
    preloaded_sinks: &HashMap<u64, PreloadedSink>,
    identity: &super::identity::PreloadIdentity,
) -> Option<PlaybackError> {
    let preloaded = preloaded_sinks.get(&identity.request_id)?;
    if preloaded.identity != *identity {
        return None;
    }
    streaming_preload_promotion_error(preloaded.shared_buffer.as_ref())
}

fn streaming_preload_promotion_error(
    shared_buffer: Option<&SharedBuffer>,
) -> Option<PlaybackError> {
    shared_buffer.and_then(|buffer| buffer.health().promotion_error())
}

struct PreloadedPromotionFailure {
    error: PlaybackError,
}

fn clear_preloaded_buffer_callback(preloaded: &PreloadedSink) {
    if let Some(reader_cancellation) = &preloaded.reader_cancellation {
        reader_cancellation.cancel();
    }
    if let Some(shared_buffer) = &preloaded.shared_buffer {
        shared_buffer.clear_buffer_callback();
    }
}

fn cancel_preloaded_streaming_buffer(preloaded: &PreloadedSink) {
    clear_preloaded_buffer_callback(preloaded);
}

/// Cancel first so a mixer blocked in `Source::next` / `SharedBuffer::read_at`
/// is notified before the owning Sink is stopped or replaced.
fn cancel_current_streaming_buffer(current_buffer: &mut Option<SharedBuffer>) {
    if let Some(buffer) = current_buffer.take() {
        buffer.clear_buffer_callback();
    }
}

/// Remove and validate a preload while the outgoing generation is still
/// authoritative. Generation promotion happens only after this succeeds, so
/// a Ready-then-failed stream cannot relabel the outgoing Sink or publish
/// `Started` before the app receives its recoverable preload error.
fn take_healthy_preloaded_sink(
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    identity: &super::identity::PreloadIdentity,
) -> Result<PreloadedSink, PreloadedPromotionFailure> {
    let Some(preloaded) = preloaded_sinks.remove(&identity.request_id) else {
        return Err(PreloadedPromotionFailure {
            error: PlaybackError::SourceUnavailable(format!(
                "preloaded sink {} was not found",
                identity.request_id
            )),
        });
    };

    if preloaded.identity != *identity {
        clear_preloaded_buffer_callback(&preloaded);
        return Err(PreloadedPromotionFailure {
            error: PlaybackError::InvariantViolation(format!(
                "preloaded sink identity mismatch: {}",
                identity.request_id
            )),
        });
    }

    if let Some(error) = streaming_preload_promotion_error(preloaded.shared_buffer.as_ref()) {
        clear_preloaded_buffer_callback(&preloaded);
        return Err(PreloadedPromotionFailure { error });
    }

    Ok(preloaded)
}

fn streaming_playback_preparation_error(shared_buffer: &SharedBuffer) -> Option<PlaybackError> {
    match shared_buffer.health() {
        SharedBufferHealth::Refillable | SharedBufferHealth::Complete => None,
        SharedBufferHealth::Cancelled => Some(PlaybackError::Cancelled(
            "streaming playback preparation was cancelled".to_string(),
        )),
        SharedBufferHealth::Failed(error) => Some(error),
        SharedBufferHealth::CoordinatorStopped => Some(PlaybackError::StreamingFailed(
            "streaming coordinator stopped before playback preparation".to_string(),
        )),
    }
}

fn release_preloaded_identity(
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    identity: &super::identity::PreloadIdentity,
) {
    if preloaded_sinks
        .get(&identity.request_id)
        .is_some_and(|preloaded| preloaded.identity == *identity)
        && let Some(preloaded) = preloaded_sinks.remove(&identity.request_id)
    {
        clear_preloaded_buffer_callback(&preloaded);
    }
}

/// Move a paused local preload to its planned Automix entry while the
/// transition is being scheduled (well ahead of the deadline), so the
/// deadline handoff does not block the actor on a decoder seek.
///
/// Streaming preloads are left untouched: their seek may need a Range refetch
/// and must never run through the output callback.
fn preseek_automix_entry(
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    identity: &super::identity::PreloadIdentity,
    transition: &super::automix::TransitionDirective,
) {
    if transition.kind != super::automix::TransitionKind::Automix {
        return;
    }
    let Some(preloaded) = preloaded_sinks
        .get_mut(&identity.request_id)
        .filter(|preloaded| preloaded.identity == *identity && !preloaded.is_streaming)
    else {
        return;
    };
    let current = preloaded.preseeked_entry.unwrap_or(Duration::ZERO);
    if current == transition.entry {
        return;
    }
    match preloaded.sink.try_seek(transition.entry) {
        Ok(()) => preloaded.preseeked_entry = Some(transition.entry),
        Err(error) => {
            // Leave the decoder where it is; the handoff retries the seek and
            // falls back to a baseline transition if it still fails.
            tracing::debug!(
                request_id = identity.request_id,
                entry_ms = transition.entry.as_millis(),
                %error,
                "Automix entry pre-seek failed"
            );
        }
    }
}

fn cancel_scheduled_transition(
    scheduled: &mut Option<ScheduledPreloadedTransition>,
    scheduler: &mut super::automix::AudioClockScheduler,
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
) {
    if let Some(cancelled) = scheduled.take() {
        scheduler.cancel(cancelled.transition.group);
        release_preloaded_identity(preloaded_sinks, &cancelled.identity);
    }
}

fn process_tick(
    player: &mut AudioPlayer,
    state: &SharedPlaybackState,
    event_tx: &AudioEventSender,
    current_buffer: Option<&SharedBuffer>,
    current_context: Option<&super::identity::PlaybackContext>,
) {
    if let Some(buf) = current_buffer
        && let Some(context) = current_context.cloned()
    {
        check_buffer_status(player, state, event_tx, buf, context);
    }

    let current_status = state.get_info().status;
    let info = player.get_info();
    if current_context.is_some()
        && current_status == PlaybackStatus::Paused
        && info.status == PlaybackStatus::Stopped
    {
        return;
    }
    state.set_position(info.position);
    if !matches!(
        current_status,
        PlaybackStatus::Buffering { .. } | PlaybackStatus::Paused
    ) {
        // The player keeps its internal `Playing` status after the source
        // ends; publishing it would flip the `Stopped` set alongside
        // `Finished` back to `Playing` and make the stall detector treat a
        // finished track as a frozen output.
        let status = if playback_reached_end(player, current_buffer) {
            PlaybackStatus::Stopped
        } else {
            info.status
        };
        state.set_status(status);
    }
}

fn handle_shutdown(
    player: &mut AudioPlayer,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    current_buffer: &mut Option<SharedBuffer>,
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    context: super::identity::PlaybackContext,
) {
    cancel_current_streaming_buffer(current_buffer);
    for (_, preloaded) in preloaded_sinks.drain() {
        cancel_preloaded_streaming_buffer(&preloaded);
    }
    player.stop();
    update_state_from_player(player, state);
    state.set_current_path(None);
    let _ = event_tx.send(AudioEvent::Stopped { context });
}

// ============ Command Handlers ============

#[expect(
    clippy::too_many_arguments,
    reason = "handler mirrors the AudioCommand::Play protocol payload; remove when that variant carries a named request"
)]
fn handle_play(
    player: &mut AudioPlayer,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    context: super::identity::PlaybackContext,
    request_id: u64,
    path: PathBuf,
    fade_in: bool,
    track_gain: f32,
) {
    state.set_cache_bytes(0, 0);
    state.set_buffered_ahead_bytes(0);

    match player.play_with_fade(path.clone(), fade_in, track_gain) {
        Ok(_) => {
            update_state_from_player(player, state);
            state.set_current_path(Some(path.clone()));
            let _ = event_tx.send(AudioEvent::Started {
                context: context.clone(),
                request_id,
                path: Some(path),
            });
        }
        Err(e) => {
            let _ = event_tx.send(AudioEvent::Error {
                context: context.clone(),
                request_id: Some(request_id),
                error: e,
            });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "handler mirrors the AudioCommand::LoadPaused payload; remove when that variant carries a named request"
)]
fn handle_load_paused(
    player: &mut AudioPlayer,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    context: super::identity::PlaybackContext,
    request_id: u64,
    path: PathBuf,
    position: Duration,
    track_gain: f32,
) {
    state.set_cache_bytes(0, 0);
    state.set_buffered_ahead_bytes(0);

    match player.load_paused(path.clone(), position, track_gain) {
        Ok(_) => {
            update_state_from_player(player, state);
            state.set_current_path(Some(path));
            let _ = event_tx.send(AudioEvent::Paused {
                context: context.clone(),
                request_id: Some(request_id),
                position: player.get_info().position,
            });
        }
        Err(e) => {
            let _ = event_tx.send(AudioEvent::Error {
                context: context.clone(),
                request_id: Some(request_id),
                error: e,
            });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "handler mirrors the AudioCommand::PlayAt payload; remove when that variant carries a named request"
)]
fn handle_play_at(
    player: &mut AudioPlayer,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    context: super::identity::PlaybackContext,
    request_id: u64,
    path: PathBuf,
    position: Duration,
    fade_in: bool,
    track_gain: f32,
) {
    state.set_cache_bytes(0, 0);
    state.set_buffered_ahead_bytes(0);

    match player.play_from_position_with_fade(path.clone(), position, fade_in, track_gain) {
        Ok(seek_error) => {
            update_state_from_player(player, state);
            state.set_current_path(Some(path.clone()));
            let _ = event_tx.send(AudioEvent::Started {
                context: context.clone(),
                request_id,
                path: Some(path),
            });
            if let Some(error) = seek_error {
                let _ = event_tx.send(AudioEvent::Error {
                    context: context.clone(),
                    request_id: Some(request_id),
                    error,
                });
            }
        }
        Err(e) => {
            let _ = event_tx.send(AudioEvent::Error {
                context: context.clone(),
                request_id: Some(request_id),
                error: e,
            });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "stream preparation completion joins actor state with an immutable result; remove when a preparation commit context owns the actor references"
)]
fn handle_streaming_preparation_result(
    prepared: StreamingPreparationResult,
    player: &mut AudioPlayer,
    buffer_mailbox: &BufferDataMailbox,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    generation: &super::identity::PlaybackGenerationController,
    preparation_pool: &StreamingPreparationPool,
    current_buffer: &mut Option<SharedBuffer>,
    current_context: &mut Option<super::identity::PlaybackContext>,
    pause_after_preparation: &mut Option<super::identity::PlaybackContext>,
    finished_guard: &mut FinishedGuard,
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    scheduled_transition: &mut Option<ScheduledPreloadedTransition>,
    transition_scheduler: &mut super::automix::AudioClockScheduler,
) {
    match prepared {
        StreamingPreparationResult::Playback(prepared) => {
            let PreparedPlayback {
                context,
                request_id,
                shared_buffer,
                reader_cancellation,
                source,
                duration,
                cache_path,
                track_gain,
                mode,
            } = prepared;
            // Once this exact preparation result reaches the actor, its
            // reader token is no longer worker-owned. Do not let a later
            // playback command cancel a successfully installed current reader
            // through stale preparation-pool state.
            preparation_pool.clear_active_playback(&reader_cancellation);
            if !generation.accepts(&context) || context.cancellation.is_cancelled() {
                tracing::debug!(
                    request_id,
                    generation = context.generation.0,
                    "Discarded stale streaming playback preparation"
                );
                take_pending_preparation_pause(pause_after_preparation, &context);
                return;
            }

            let pause_requested = take_pending_preparation_pause(pause_after_preparation, &context);

            if let Some(error) = streaming_playback_preparation_error(&shared_buffer) {
                tracing::warn!(
                    request_id,
                    generation = context.generation.0,
                    %error,
                    "Rejected terminal streaming playback preparation"
                );
                let _ = event_tx.send(AudioEvent::Error {
                    context,
                    request_id: Some(request_id),
                    error,
                });
                return;
            }

            let source = match source {
                Ok(source) => source,
                Err(error) => {
                    let _ = event_tx.send(AudioEvent::Error {
                        context,
                        request_id: Some(request_id),
                        error,
                    });
                    return;
                }
            };

            cancel_scheduled_transition(
                scheduled_transition,
                transition_scheduler,
                preloaded_sinks,
            );
            finished_guard.reset();
            cancel_current_streaming_buffer(current_buffer);

            let loaded = match mode {
                PlaybackPreparationMode::Play { fade_in } => {
                    if pause_requested {
                        handle_load_paused_streaming(
                            player,
                            buffer_mailbox,
                            event_tx,
                            state,
                            context.clone(),
                            request_id,
                            source,
                            reader_cancellation.clone(),
                            shared_buffer.clone(),
                            duration,
                            cache_path,
                            Duration::ZERO,
                            track_gain,
                        )
                    } else {
                        handle_play_streaming(
                            player,
                            buffer_mailbox,
                            event_tx,
                            state,
                            context.clone(),
                            request_id,
                            source,
                            reader_cancellation.clone(),
                            shared_buffer.clone(),
                            duration,
                            cache_path,
                            fade_in,
                            track_gain,
                        )
                    }
                }
                PlaybackPreparationMode::LoadPaused { position } => handle_load_paused_streaming(
                    player,
                    buffer_mailbox,
                    event_tx,
                    state,
                    context.clone(),
                    request_id,
                    source,
                    reader_cancellation.clone(),
                    shared_buffer.clone(),
                    duration,
                    cache_path,
                    position,
                    track_gain,
                ),
            };

            if loaded {
                *current_buffer = Some(shared_buffer);
                *current_context = Some(context);
            } else {
                *current_context = None;
            }
        }
        StreamingPreparationResult::Preload(prepared) => {
            let PreparedPreload {
                identity,
                source,
                track_gain,
            } = prepared;
            if !generation.accepts_preload(&identity) || identity.cancellation.is_cancelled() {
                tracing::debug!(
                    request_id = identity.request_id,
                    generation = identity.generation.0,
                    "Discarded stale preload preparation"
                );
                return;
            }
            let (shared_buffer, reader_cancellation, source, duration) = match source {
                PreparedPreloadSource::Local { path, source } => {
                    match source {
                        Ok(source) => handle_create_preload_sink(
                            player,
                            event_tx,
                            preloaded_sinks,
                            identity,
                            path,
                            source,
                            track_gain,
                        ),
                        Err(error) => {
                            let _ = event_tx.send(AudioEvent::PreloadFailed { identity, error });
                        }
                    }
                    return;
                }
                PreparedPreloadSource::Streaming {
                    shared_buffer,
                    reader_cancellation,
                    source,
                    duration,
                } => (shared_buffer, reader_cancellation, source, duration),
            };
            if let Some(error) = shared_buffer.health().promotion_error() {
                tracing::warn!(
                    request_id = identity.request_id,
                    generation = identity.generation.0,
                    %error,
                    "Discarded unhealthy streaming preload preparation"
                );
                let _ = event_tx.send(AudioEvent::PreloadFailed { identity, error });
                return;
            }
            match source {
                Ok(source) => handle_create_preload_sink_streaming(
                    player,
                    event_tx,
                    preloaded_sinks,
                    identity,
                    source,
                    shared_buffer,
                    reader_cancellation,
                    duration,
                    track_gain,
                ),
                Err(error) => {
                    let _ = event_tx.send(AudioEvent::PreloadFailed { identity, error });
                }
            }
        }
    }
}

fn take_pending_preparation_pause(
    pending: &mut Option<super::identity::PlaybackContext>,
    context: &super::identity::PlaybackContext,
) -> bool {
    if pending.as_ref() == Some(context) {
        *pending = None;
        true
    } else {
        false
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "handler mirrors the streaming play protocol payload; remove when the command carries a named streaming request"
)]
fn handle_play_streaming(
    player: &mut AudioPlayer,
    buffer_mailbox: &BufferDataMailbox,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    context: super::identity::PlaybackContext,
    request_id: u64,
    source: PreparedStreamingSource,
    reader_cancellation: StreamingReaderCancellation,
    shared_buffer: SharedBuffer,
    duration: Duration,
    cache_path: Option<PathBuf>,
    fade_in: bool,
    track_gain: f32,
) -> bool {
    // Clear pending seek from previous track (important for correct display_position)

    // Reset buffer state from previous track before setting up new callback
    // This ensures UI shows fresh progress for the new track
    state.set_cache_bytes(0, 0);

    // Set up buffer callback to send BufferDataAvailable command
    setup_buffer_callback(&shared_buffer, buffer_mailbox, &context);

    // Initialize buffer progress (may be 0 if HTTP response not yet received)
    let cached = shared_buffer.cached_bytes();
    let total = shared_buffer.total_size();
    state.set_cache_bytes(cached, total);
    state.set_buffered_ahead_bytes(shared_buffer.buffered_ahead());

    // Send initial progress event if we have data
    if total > 0 {
        let progress = cached as f32 / total as f32;
        let _ = event_tx.send(AudioEvent::CacheProgress {
            context: context.clone(),
            cached,
            total,
            progress,
        });
    }

    match player.play_prepared_streaming(
        source,
        reader_cancellation,
        duration,
        cache_path.clone(),
        fade_in,
        track_gain,
    ) {
        Ok(_) => {
            update_state_from_player(player, state);
            state.set_current_path(cache_path);
            let _ = event_tx.send(AudioEvent::Started {
                context: context.clone(),
                request_id,
                path: None,
            });
            true
        }
        Err(e) => {
            shared_buffer.clear_buffer_callback();
            let _ = event_tx.send(AudioEvent::Error {
                context: context.clone(),
                request_id: Some(request_id),
                error: e,
            });
            false
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "handler mirrors the paused-stream protocol payload; remove when the command carries a named streaming request"
)]
fn handle_load_paused_streaming(
    player: &mut AudioPlayer,
    buffer_mailbox: &BufferDataMailbox,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    context: super::identity::PlaybackContext,
    request_id: u64,
    source: PreparedStreamingSource,
    reader_cancellation: StreamingReaderCancellation,
    shared_buffer: SharedBuffer,
    duration: Duration,
    cache_path: Option<PathBuf>,
    position: Duration,
    track_gain: f32,
) -> bool {
    state.set_cache_bytes(0, 0);

    setup_buffer_callback(&shared_buffer, buffer_mailbox, &context);

    let cached = shared_buffer.cached_bytes();
    let total = shared_buffer.total_size();
    state.set_cache_bytes(cached, total);
    state.set_buffered_ahead_bytes(shared_buffer.buffered_ahead());

    if total > 0 {
        let progress = cached as f32 / total as f32;
        let _ = event_tx.send(AudioEvent::CacheProgress {
            context: context.clone(),
            cached,
            total,
            progress,
        });
    }

    match player.load_prepared_streaming_paused(
        source,
        reader_cancellation,
        duration,
        cache_path.clone(),
        position,
        track_gain,
    ) {
        Ok(seek_error) => {
            update_state_from_player(player, state);
            state.set_current_path(cache_path);
            let _ = event_tx.send(AudioEvent::Paused {
                context: context.clone(),
                request_id: Some(request_id),
                position: player.get_info().position,
            });
            if let Some(error) = seek_error {
                let _ = event_tx.send(AudioEvent::Error {
                    context: context.clone(),
                    request_id: Some(request_id),
                    error,
                });
            }
            true
        }
        Err(e) => {
            shared_buffer.clear_buffer_callback();
            let _ = event_tx.send(AudioEvent::Error {
                context: context.clone(),
                request_id: Some(request_id),
                error: e,
            });
            false
        }
    }
}

fn handle_seek(
    player: &mut AudioPlayer,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    generation: &super::identity::PlaybackGenerationController,
    context: super::identity::PlaybackContext,
    nonce: super::identity::SeekNonce,
    position: Duration,
) {
    if !generation.accepts_seek(&context, nonce) {
        return;
    }
    let _ = event_tx.send(AudioEvent::SeekStarted {
        context: context.clone(),
        nonce,
        target_position: position,
    });

    match player.seek(position) {
        Ok(_) => {
            if !generation.accepts_seek(&context, nonce) {
                return;
            }
            state.set_position(position);
            let _ = event_tx.send(AudioEvent::SeekComplete {
                context: context.clone(),
                nonce,
                position,
            });
        }
        Err(e) => {
            if !generation.accepts_seek(&context, nonce) {
                return;
            }
            let _ = event_tx.send(AudioEvent::SeekFailed {
                context: context.clone(),
                nonce,
                error: e,
            });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "seek submission captures one immutable worker request plus routing handles; remove when StreamingSeekRequest owns the remaining routing data"
)]
fn submit_streaming_seek(
    worker: &StreamingSeekWorker,
    player: &mut AudioPlayer,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    generation: &super::identity::PlaybackGenerationController,
    current_buffer: &mut Option<SharedBuffer>,
    current_context: &mut Option<super::identity::PlaybackContext>,
    request: StreamingSeekRequest,
) {
    if let Err(error) = worker.try_submit(request) {
        let (error, request) = *error;
        cancel_streaming_seek_runtime(&request.reader_cancellation, &request.shared_buffer);
        if generation.accepts_seek(&request.context, request.nonce)
            && current_context.as_ref() == Some(&request.context)
        {
            cancel_current_streaming_buffer(current_buffer);
            *current_context = None;
            player.stop();
            update_state_from_player(player, state);
            state.set_current_path(None);
            let _ = event_tx.send(AudioEvent::SeekFailed {
                context: request.context.clone(),
                nonce: request.nonce,
                error,
            });
            let _ = event_tx.send(AudioEvent::Stopped {
                context: request.context,
            });
        }
        request.sink.stop();
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "seek completion atomically validates actor generation and installs the result; remove when a seek commit context owns the actor references"
)]
fn handle_streaming_seek_result(
    result: StreamingSeekResult,
    player: &mut AudioPlayer,
    worker: &StreamingSeekWorker,
    buffer_mailbox: &BufferDataMailbox,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    generation: &super::identity::PlaybackGenerationController,
    current_buffer: &mut Option<SharedBuffer>,
    current_context: &mut Option<super::identity::PlaybackContext>,
    deferred_streaming_seeks: &mut HashMap<
        super::identity::PlaybackGeneration,
        DeferredStreamingSeek,
    >,
) {
    let StreamingSeekResult {
        context,
        nonce,
        target_position,
        source,
        sink,
        reader_cancellation,
        shared_buffer,
        duration,
        cache_path,
        track_gain,
        was_paused,
    } = result;
    worker.clear_active();

    if let Some(deferred) = deferred_streaming_seeks.remove(&context.generation)
        && generation.accepts_seek(&deferred.context, deferred.nonce)
        && current_context.as_ref() == Some(&deferred.context)
        && current_buffer.as_ref().is_some_and(|buffer| {
            matches!(
                buffer.health(),
                SharedBufferHealth::Refillable | SharedBufferHealth::Complete
            )
        })
    {
        reader_cancellation.cancel();
        let buffer = StreamingBuffer::new(shared_buffer.clone());
        let next_reader_cancellation = buffer.reader_cancellation();
        submit_streaming_seek(
            worker,
            player,
            event_tx,
            state,
            generation,
            current_buffer,
            current_context,
            StreamingSeekRequest {
                context: deferred.context,
                nonce: deferred.nonce,
                position: deferred.position,
                sink,
                buffer,
                reader_cancellation: next_reader_cancellation,
                shared_buffer,
                duration,
                cache_path,
                track_gain,
                was_paused,
            },
        );
        return;
    }

    let owner_current = generation.accepts_seek(&context, nonce)
        && current_context.as_ref() == Some(&context)
        && current_buffer.as_ref().is_some_and(|buffer| {
            matches!(
                buffer.health(),
                SharedBufferHealth::Refillable | SharedBufferHealth::Complete
            )
        });
    if !owner_current {
        cancel_streaming_seek_runtime(&reader_cancellation, &shared_buffer);
        if current_context.as_ref() == Some(&context) {
            cancel_current_streaming_buffer(current_buffer);
            player.cancel_current_streaming_reader();
            sink.stop();
            *current_context = None;
            player.stop();
            update_state_from_player(player, state);
            state.set_current_path(None);
        } else {
            sink.stop();
        }
        return;
    }

    match source {
        Ok(source) => {
            player.cancel_current_streaming_reader();
            sink.stop();
            if let Err(error) = player.install_preseeked_streaming_source(
                source,
                reader_cancellation.clone(),
                duration,
                cache_path,
                target_position,
                track_gain,
                was_paused,
            ) {
                tracing::warn!(
                    generation = context.generation.0,
                    nonce = nonce.0,
                    target_ms = target_position.as_millis(),
                    %error,
                    "Streaming seek handoff failed"
                );
                reader_cancellation.cancel();
                cancel_current_streaming_buffer(current_buffer);
                *current_context = None;
                player.stop();
                update_state_from_player(player, state);
                state.set_current_path(None);
                let _ = event_tx.send(AudioEvent::SeekFailed {
                    context: context.clone(),
                    nonce,
                    error,
                });
                let _ = event_tx.send(AudioEvent::Stopped { context });
                return;
            }
            setup_buffer_callback(&shared_buffer, buffer_mailbox, &context);
            update_state_from_player(player, state);
            let _ = event_tx.send(AudioEvent::SeekComplete {
                context,
                nonce,
                position: target_position,
            });
        }
        Err(error) => {
            tracing::warn!(
                generation = context.generation.0,
                nonce = nonce.0,
                target_ms = target_position.as_millis(),
                %error,
                "Streaming seek failed; stopping the detached runtime"
            );
            reader_cancellation.cancel();
            cancel_current_streaming_buffer(current_buffer);
            player.cancel_current_streaming_reader();
            sink.stop();
            *current_context = None;
            player.stop();
            update_state_from_player(player, state);
            state.set_current_path(None);
            let _ = event_tx.send(AudioEvent::SeekFailed {
                context: context.clone(),
                nonce,
                error,
            });
            let _ = event_tx.send(AudioEvent::Stopped { context });
        }
    }
}

fn handle_create_preload_sink(
    player: &AudioPlayer,
    event_tx: &AudioEventSender,
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    identity: super::identity::PreloadIdentity,
    path: PathBuf,
    source: PreparedLocalSource,
    track_gain: f32,
) {
    let request_id = identity.request_id;
    match player.create_preload_sink_prepared_local(source, track_gain) {
        Ok((sink, duration, runtime)) => {
            // Store the sink for later playback
            preloaded_sinks.insert(
                request_id,
                PreloadedSink {
                    identity: identity.clone(),
                    sink,
                    duration,
                    path: path.clone(),
                    track_gain,
                    runtime,
                    is_streaming: false,
                    shared_buffer: None, // Local files don't have shared buffer
                    reader_cancellation: None,
                    preseeked_entry: None,
                },
            );
            tracing::debug!(
                "Preload sink created: request_id={}, path={:?}",
                request_id,
                path
            );
            let _ = event_tx.send(AudioEvent::PreloadReady {
                identity,
                duration,
                path,
            });
        }
        Err(e) => {
            let _ = event_tx.send(AudioEvent::PreloadFailed { identity, error: e });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "preload sink creation mirrors the audio command contract; remove when the command carries a named preload request"
)]
fn handle_create_preload_sink_streaming(
    player: &AudioPlayer,
    event_tx: &AudioEventSender,
    preloaded_sinks: &mut HashMap<u64, PreloadedSink>,
    identity: super::identity::PreloadIdentity,
    source: PreparedStreamingSource,
    shared_buffer: SharedBuffer,
    reader_cancellation: StreamingReaderCancellation,
    duration: Duration,
    track_gain: f32,
) {
    let request_id = identity.request_id;
    match player.create_preload_sink_prepared_streaming(source, duration, track_gain) {
        Ok((sink, actual_duration, runtime)) => {
            // For streaming, we don't have a real path, use a placeholder
            let path = PathBuf::from(format!("streaming://{}", request_id));
            preloaded_sinks.insert(
                request_id,
                PreloadedSink {
                    identity: identity.clone(),
                    sink,
                    duration: actual_duration,
                    path: path.clone(),
                    track_gain,
                    runtime,
                    is_streaming: true,
                    shared_buffer: Some(shared_buffer), // Save for callback setup on play
                    reader_cancellation: Some(reader_cancellation),
                    preseeked_entry: None,
                },
            );
            tracing::debug!("Preload streaming sink created: request_id={}", request_id);
            let _ = event_tx.send(AudioEvent::PreloadReady {
                identity,
                duration: actual_duration,
                path,
            });
        }
        Err(e) => {
            let _ = event_tx.send(AudioEvent::PreloadFailed { identity, error: e });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "handler mirrors the preloaded-play command payload; remove when the command carries a named handoff request"
)]
fn handle_play_preloaded(
    player: &mut AudioPlayer,
    buffer_mailbox: &BufferDataMailbox,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    context: super::identity::PlaybackContext,
    playback_request_id: u64,
    preloaded: PreloadedSink,
    outgoing_shared_buffer: Option<SharedBuffer>,
    fade_in: bool,
    transition: super::automix::TransitionDirective,
) {
    let PreloadedSink {
        identity,
        sink,
        duration,
        path,
        track_gain,
        runtime,
        is_streaming,
        shared_buffer,
        reader_cancellation,
        preseeked_entry,
    } = preloaded;
    let request_id = identity.request_id;

    // Clear pending seek from previous track (important for correct display_position)

    // Set up buffer callback for streaming preloads
    if let Some(shared_buffer) = &shared_buffer {
        // Reset buffer progress for new track
        let cached = shared_buffer.cached_bytes();
        let total = shared_buffer.total_size();
        state.set_cache_bytes(cached, total);
        state.set_buffered_ahead_bytes(shared_buffer.buffered_ahead());

        // Set up callback to send BufferDataAvailable command (DRY: single callback setup point)
        setup_buffer_callback(shared_buffer, buffer_mailbox, &context);

        tracing::info!(
            request_id,
            cached,
            total,
            "Set up promoted streaming preload callback"
        );
    } else {
        state.set_cache_bytes(0, 0);
        state.set_buffered_ahead_bytes(0);
    }

    match player.play_preloaded_sink(
        sink,
        duration,
        path.clone(),
        is_streaming,
        fade_in,
        track_gain,
        runtime,
        reader_cancellation,
        outgoing_shared_buffer,
        transition,
        preseeked_entry,
    ) {
        Ok(_) => {
            update_state_from_player(player, state);
            state.set_current_path(Some(path.clone()));
            let _ = event_tx.send(AudioEvent::Started {
                context: context.clone(),
                request_id: playback_request_id,
                path: Some(path),
            });
        }
        Err(e) => {
            let _ = event_tx.send(AudioEvent::Error {
                context: context.clone(),
                request_id: Some(playback_request_id),
                error: e,
            });
        }
    }
}

// ============ Helpers ============

/// Set up buffer callback to send BufferDataAvailable command
///
/// This is the single callback setup point (DRY principle).
/// The callback only sends commands to Audio Thread, it does not modify state directly.
fn setup_buffer_callback(
    shared_buffer: &SharedBuffer,
    buffer_mailbox: &BufferDataMailbox,
    context: &super::identity::PlaybackContext,
) {
    let mailbox = buffer_mailbox.clone();
    let context = context.clone();
    shared_buffer.set_buffer_callback(move |event| {
        use super::streaming::BufferEvent;
        if let BufferEvent::CacheAdvanced { cached, total } = event {
            mailbox.publish(BufferDataUpdate {
                context: context.clone(),
                cached,
                total,
            });
        }
    });
}

fn handle_buffer_data_update(
    player: &mut AudioPlayer,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    generation: &super::identity::PlaybackGenerationController,
    current_buffer: Option<&SharedBuffer>,
    update: BufferDataUpdate,
) {
    let context = update.context;
    if context.cancellation.is_cancelled() || !generation.accepts(&context) {
        return;
    }

    let cached = update.cached;
    let total = update.total;
    state.set_cache_bytes(cached, total);

    let progress = if total > 0 {
        cached as f32 / total as f32
    } else {
        0.0
    };
    let _ = event_tx.send(AudioEvent::CacheProgress {
        context: context.clone(),
        cached,
        total,
        progress,
    });

    if let Some(buf) = current_buffer
        && let PlaybackStatus::Buffering { .. } = state.get_info().status
    {
        let remaining_bytes = buf.buffered_ahead();
        state.set_buffered_ahead_bytes(remaining_bytes);
        if buf.policy().can_start_or_resume(
            remaining_bytes,
            buf.is_complete() || buf.remote_eof_reached(),
        ) {
            exit_buffering(player, state, event_tx, context);
        }
    }
}

/// Check buffer status and enter/exit Buffering state as needed
///
/// Called periodically from Tick handler for streaming playback.
///
/// Uses hysteresis (watermark) mechanism to prevent rapid state oscillation:
/// - Enter Buffering below the policy low watermark
/// - Exit Buffering at the policy high watermark
///
/// IMPORTANT: Uses state.get_info().status (SharedPlaybackState) instead of
/// player.get_info().status because enter_buffering/exit_buffering only update
/// SharedPlaybackState, not player's internal status. Using player's status
/// would cause repeated enter_buffering calls.
fn check_buffer_status(
    player: &mut AudioPlayer,
    state: &SharedPlaybackState,
    event_tx: &AudioEventSender,
    buffer: &SharedBuffer,
    context: super::identity::PlaybackContext,
) {
    // Use SharedPlaybackState for status check (single source of truth)
    let current_status = state.get_info().status;
    // Use player for the user-visible position only.
    let player_info = player.get_info();
    let remaining_bytes = buffer.buffered_ahead();
    state.set_buffered_ahead_bytes(remaining_bytes);
    let source_has_all_required_bytes = buffer.is_complete() || buffer.remote_eof_reached();
    let policy = buffer.policy();

    match &current_status {
        // A fade-out pause is completing; pausing the sink now would freeze
        // the envelope and leave the pause pending until data returns. The
        // decoder gate keeps the fade running even if the window runs dry.
        PlaybackStatus::Playing if player.has_pending_pause() => {}
        PlaybackStatus::Playing
            if player.starvation_engaged()
                || policy
                    .should_enter_buffering(remaining_bytes, source_has_all_required_bytes) =>
        {
            tracing::info!(
                starved = player.starvation_engaged(),
                "Buffer low: remaining {} bytes < {} (low water mark), entering Buffering",
                remaining_bytes,
                policy.low_water_mark_bytes()
            );
            enter_buffering(
                player,
                state,
                event_tx,
                player_info.position,
                context.clone(),
            );
        }
        PlaybackStatus::Buffering { .. } => {
            // Check if we can exit Buffering (HIGH water mark)
            // Exit Buffering if:
            // 1. Remaining data reaches the policy high watermark, OR
            // 2. Download is complete (no more data coming)
            if source_has_all_required_bytes {
                tracing::info!("Streaming window reached EOF, exiting Buffering");
                exit_buffering(player, state, event_tx, context.clone());
            } else if policy.can_start_or_resume(remaining_bytes, false) {
                tracing::info!(
                    "Buffer sufficient: remaining {} bytes > {} (high water mark), exiting Buffering",
                    remaining_bytes,
                    policy.high_water_mark_bytes()
                );
                exit_buffering(player, state, event_tx, context.clone());
            }
            // Otherwise, stay in Buffering state and wait for more data
        }
        _ => {}
    }
}

/// Enter Buffering state
///
/// Pauses the Sink and sets status to Buffering.
fn enter_buffering(
    player: &mut AudioPlayer,
    state: &SharedPlaybackState,
    event_tx: &AudioEventSender,
    position: Duration,
    context: super::identity::PlaybackContext,
) {
    // Pause sink without changing player's internal status
    player.pause_sink();

    let old_status = state.get_info().status;
    let new_status = PlaybackStatus::Buffering { position };
    state.set_status(new_status.clone());

    let _ = event_tx.send(AudioEvent::BufferingStarted {
        context: context.clone(),
        position,
    });
    let _ = event_tx.send(AudioEvent::StateChanged {
        context: context.clone(),
        old_status,
        new_status,
    });

    tracing::info!("Entered Buffering state at position {:?}", position);
}

/// Exit Buffering state
///
/// Resumes the Sink and sets status to Playing. Streaming seek is owned by the
/// dedicated worker and must never be executed from this actor callback.
fn exit_buffering(
    player: &mut AudioPlayer,
    state: &SharedPlaybackState,
    event_tx: &AudioEventSender,
    context: super::identity::PlaybackContext,
) {
    let old_status = state.get_info().status;

    // Resume sink
    player.play_sink();

    state.set_status(PlaybackStatus::Playing);

    let _ = event_tx.send(AudioEvent::BufferingEnded {
        context: context.clone(),
    });
    let _ = event_tx.send(AudioEvent::StateChanged {
        context: context.clone(),
        old_status,
        new_status: PlaybackStatus::Playing,
    });

    tracing::info!("Exited Buffering state, resumed Playing");
}

/// Update shared state from player's current info
fn update_state_from_player(player: &AudioPlayer, state: &SharedPlaybackState) {
    let info = player.get_info();
    state.update_from_info(&info);
}

/// Check if playback finished and send event
///
/// For streaming playback, if sink is empty but download is not complete,
/// this indicates we've caught up with the download
fn check_playback_finished(
    player: &AudioPlayer,
    event_tx: &AudioEventSender,
    state: &SharedPlaybackState,
    current_buffer: Option<&SharedBuffer>,
    context: Option<&super::identity::PlaybackContext>,
    generation: &super::identity::PlaybackGenerationController,
    finished_guard: &mut FinishedGuard,
) {
    // Delay Finished only while the coordinator can still refill the stream.
    // Terminal buffers are handled by `terminate_terminal_stream` before this
    // check and must never be treated as indefinitely recoverable buffering.
    if current_buffer.is_some_and(|buffer| buffer.health() == SharedBufferHealth::Refillable) {
        return;
    }

    if player.is_finished()
        && !player.switching()
        && !player.has_pending_pause()
        && player.get_info().status != PlaybackStatus::Paused
        && let Some(context) = context
        && generation.accepts(context)
        && finished_guard.try_mark(context.generation)
    {
        state.set_status(PlaybackStatus::Stopped);
        let _ = event_tx.send(AudioEvent::Finished {
            context: context.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_worker_spawner(
        thread_name: &'static str,
        _operation: &'static str,
        worker: WorkerTask,
    ) -> std::io::Result<JoinHandle<()>> {
        std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(worker)
    }

    #[test]
    fn maintenance_deadline_wakes_without_a_critical_command() {
        let (critical_tx, mut critical_rx) = audio_command_channel();
        let (result_tx, mut result_rx) =
            tokio::sync::mpsc::channel(STREAMING_PREPARATION_RESULT_CAPACITY);
        let (seek_result_tx, mut seek_result_rx) =
            tokio::sync::mpsc::channel(STREAMING_SEEK_RESULT_CAPACITY);
        let (recovery_result_tx, mut recovery_result_rx) = tokio::sync::mpsc::channel(1);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();

        let event = runtime.block_on(next_control_event(
            &mut critical_rx,
            &mut result_rx,
            &mut seek_result_rx,
            &mut recovery_result_rx,
            tokio::time::Instant::now() + Duration::from_millis(5),
        ));

        assert!(matches!(event, ControlEvent::Maintenance));
        assert!(critical_rx.try_recv().is_err());
        drop(critical_tx);
        drop(result_tx);
        drop(seek_result_tx);
        drop(recovery_result_tx);
    }

    #[test]
    fn blocked_streaming_seek_does_not_block_stop_and_reader_cancel_wakes_the_worker() {
        let buffer = SharedBuffer::new(100);
        buffer.set_coordinator_active_for_test(true);
        let (mixer, _mixer_source) = rodio::mixer::mixer(
            rodio::ChannelCount::new(1).unwrap(),
            rodio::SampleRate::new(48_000).unwrap(),
        );
        let sink = Sink::connect_new(&mixer);

        let (seek_result_tx, mut seek_result_rx) =
            tokio::sync::mpsc::channel(STREAMING_SEEK_RESULT_CAPACITY);
        let worker = StreamingSeekWorker::new(seek_result_tx, test_worker_spawner).unwrap();
        let generation = crate::identity::PlaybackGenerationController::new();
        let context = generation.activate_generation();
        let (_, nonce) = generation.seek_context().unwrap();
        let streaming_buffer = StreamingBuffer::new(buffer.clone());
        let reader_cancellation = streaming_buffer.reader_cancellation();
        assert!(
            worker
                .try_submit(StreamingSeekRequest {
                    context: context.clone(),
                    nonce,
                    position: Duration::from_secs(1),
                    sink,
                    buffer: streaming_buffer,
                    reader_cancellation,
                    shared_buffer: buffer.clone(),
                    duration: Duration::from_secs(60),
                    cache_path: None,
                    track_gain: 1.0,
                    was_paused: false,
                })
                .is_ok()
        );

        let (critical_tx, mut critical_rx) = audio_command_channel();
        let (_preparation_tx, mut preparation_rx) =
            tokio::sync::mpsc::channel(STREAMING_PREPARATION_RESULT_CAPACITY);
        let (_other_seek_tx, mut other_seek_rx) =
            tokio::sync::mpsc::channel(STREAMING_SEEK_RESULT_CAPACITY);
        let (_recovery_tx, mut recovery_rx) = tokio::sync::mpsc::channel(1);
        let stop_context = generation.activate_generation();
        critical_tx
            .try_send(AudioCommand::Stop {
                context: stop_context.clone(),
                fade_out: false,
            })
            .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let event = runtime.block_on(next_control_event(
            &mut critical_rx,
            &mut preparation_rx,
            &mut other_seek_rx,
            &mut recovery_rx,
            tokio::time::Instant::now() + Duration::from_millis(300),
        ));
        assert!(matches!(
            event,
            ControlEvent::Command(AudioCommand::Stop { context, .. }) if context == stop_context
        ));

        let started = Instant::now();
        worker.cancel_active();
        let mut current_buffer = Some(buffer.clone());
        cancel_current_streaming_buffer(&mut current_buffer);
        let result = seek_result_rx
            .blocking_recv()
            .expect("cancelled streaming seek should return its Sink");
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(!generation.accepts_seek(&result.context, result.nonce));
        assert!(current_buffer.is_none());
        assert_eq!(buffer.health(), SharedBufferHealth::Refillable);
        result.sink.stop();
    }

    #[test]
    fn pause_intent_is_consumed_only_by_its_preparation_context() {
        let generation = crate::identity::PlaybackGenerationController::new();
        let first = generation.activate_generation();
        let second = generation.activate_generation();
        let mut pending = Some(first.clone());

        assert!(!take_pending_preparation_pause(&mut pending, &second));
        assert_eq!(pending, Some(first.clone()));
        assert!(take_pending_preparation_pause(&mut pending, &first));
        assert!(pending.is_none());
    }

    #[test]
    fn completed_preparation_token_cannot_cancel_an_installed_reader() {
        let (result_tx, _result_rx) =
            tokio::sync::mpsc::channel(STREAMING_PREPARATION_RESULT_CAPACITY);
        let pool = StreamingPreparationPool::new(result_tx, test_worker_spawner).unwrap();
        let shared = SharedBuffer::new(16);
        let reader = StreamingBuffer::new(shared);
        let cancellation = reader.reader_cancellation();
        *pool.active_playback_cancellation.lock() = Some(cancellation.clone());

        pool.clear_active_playback(&cancellation);
        pool.cancel_active_playback();

        assert!(!cancellation.is_cancelled());
    }

    #[test]
    fn discarded_streaming_seek_cancels_only_its_reader() {
        let shared = SharedBuffer::new(16);
        shared.set_coordinator_active_for_test(true);
        let reader = StreamingBuffer::new(shared.clone());
        let cancellation = reader.reader_cancellation();

        cancel_streaming_seek_runtime(&cancellation, &shared);

        assert!(cancellation.is_cancelled());
        assert_eq!(shared.health(), SharedBufferHealth::Refillable);
    }

    #[test]
    fn preload_promotion_health_accepts_local_and_complete_streams_but_rejects_terminal_streams() {
        assert!(streaming_preload_promotion_error(None).is_none());

        let complete = SharedBuffer::new(4);
        complete.append(&[0; 4]);
        complete.mark_complete();
        assert!(streaming_preload_promotion_error(Some(&complete)).is_none());

        let failed = SharedBuffer::new(100);
        failed.set_error(PlaybackError::NetworkError("connection reset".to_string()));
        assert!(
            streaming_preload_promotion_error(Some(&failed))
                .is_some_and(|error| matches!(error, PlaybackError::UnhealthyPreload(_)))
        );

        let stopped = SharedBuffer::new(100);
        assert!(
            streaming_preload_promotion_error(Some(&stopped))
                .is_some_and(|error| matches!(error, PlaybackError::UnhealthyPreload(_)))
        );
    }

    #[test]
    fn terminal_stream_state_never_treats_failed_or_stopped_coordinators_as_buffering() {
        assert_eq!(
            terminal_stream_state(SharedBufferHealth::Refillable),
            TerminalStreamState::Healthy
        );
        assert_eq!(
            terminal_stream_state(SharedBufferHealth::Complete),
            TerminalStreamState::Healthy
        );
        assert_eq!(
            terminal_stream_state(SharedBufferHealth::Cancelled),
            TerminalStreamState::Cancelled
        );
        assert!(matches!(
            terminal_stream_state(SharedBufferHealth::Failed(PlaybackError::NetworkError(
                "network".to_string()
            ))),
            TerminalStreamState::Failed(PlaybackError::NetworkError(_))
        ));
        assert!(matches!(
            terminal_stream_state(SharedBufferHealth::CoordinatorStopped),
            TerminalStreamState::Failed(PlaybackError::StreamingFailed(_))
        ));
    }

    #[test]
    fn stalled_streaming_preparation_does_not_consume_critical_capacity() {
        let (result_tx, mut result_rx) =
            tokio::sync::mpsc::channel(STREAMING_PREPARATION_RESULT_CAPACITY);
        let pool = StreamingPreparationPool::new(result_tx, test_worker_spawner).unwrap();
        let generation = crate::identity::PlaybackGenerationController::new();
        let context = generation.activate_generation();
        let shared = SharedBuffer::new(1024);
        shared.set_coordinator_active_for_test(true);

        let started = std::time::Instant::now();
        pool.prepare_playback(PlaybackPreparationRequest {
            context: context.clone(),
            request_id: 1,
            buffer: StreamingBuffer::new(shared.clone()),
            duration: Duration::from_secs(1),
            cache_path: None,
            track_gain: 1.0,
            mode: PlaybackPreparationMode::Play { fade_in: false },
        })
        .unwrap();
        assert!(started.elapsed() < Duration::from_millis(100));

        let (critical_tx, mut critical_rx) = audio_command_channel();
        critical_tx
            .try_send(AudioCommand::Pause {
                context,
                fade_out: false,
            })
            .unwrap();
        assert!(matches!(
            critical_rx.try_recv().unwrap(),
            AudioCommand::Pause { .. }
        ));

        pool.cancel_active_playback();
        let wait_started = Instant::now();
        let prepared = loop {
            match result_rx.try_recv() {
                Ok(prepared) => break prepared,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
                    if wait_started.elapsed() < Duration::from_millis(500) =>
                {
                    std::thread::yield_now();
                }
                Err(error) => panic!("cancelled preparation did not return in time: {error}"),
            }
        };
        assert!(matches!(
            prepared,
            StreamingPreparationResult::Playback(PreparedPlayback { source: Err(_), .. })
        ));
        assert_eq!(shared.health(), SharedBufferHealth::Refillable);
        drop(pool);
    }

    #[test]
    fn transition_wake_tracks_the_audio_clock_only_while_playing() {
        let now = tokio::time::Instant::now();
        let info = |status, position| crate::PlaybackInfo {
            status,
            position,
            duration: Duration::from_secs(240),
            volume: 1.0,
        };
        let playing = info(PlaybackStatus::Playing, Duration::from_millis(234_970));
        assert_eq!(
            transition_wake_deadline(Some(Duration::from_secs(235)), &playing, now),
            Some(now + Duration::from_millis(30))
        );
        // An overdue deadline wakes immediately instead of underflowing.
        assert_eq!(
            transition_wake_deadline(Some(Duration::from_secs(230)), &playing, now),
            Some(now)
        );
        let paused = info(PlaybackStatus::Paused, Duration::from_secs(10));
        assert_eq!(
            transition_wake_deadline(Some(Duration::from_secs(235)), &paused, now),
            None
        );
        assert_eq!(transition_wake_deadline(None, &playing, now), None);
    }

    #[test]
    fn finished_guard_is_exactly_once_per_generation() {
        let mut guard = FinishedGuard::default();
        assert!(guard.try_mark(crate::identity::PlaybackGeneration(1)));
        assert!(!guard.try_mark(crate::identity::PlaybackGeneration(1)));
        assert!(guard.try_mark(crate::identity::PlaybackGeneration(2)));
        guard.reset();
        assert!(guard.try_mark(crate::identity::PlaybackGeneration(2)));
    }

    #[test]
    fn resume_buffering_uses_low_water_mark_without_hysteresis_deadlock() {
        let policy = super::super::streaming::StreamingBufferPolicy::from_bitrate(Some(320_000));
        assert!(policy.should_enter_buffering(policy.low_water_mark_bytes() - 1, false));
        assert!(!policy.should_enter_buffering(policy.low_water_mark_bytes(), false));
        assert!(!policy.should_enter_buffering(policy.high_water_mark_bytes() - 1, false));
        assert!(!policy.should_enter_buffering(0, true));
    }

    #[test]
    fn output_failure_gates_prevent_retry_loops_and_accept_inflight_failures() {
        let mut coordinator = OutputRecoveryCoordinator::new(None, None);
        assert!(coordinator.active_failure_is_actionable(1));

        coordinator.output_broken = true;
        assert!(!coordinator.active_failure_is_actionable(1));

        coordinator.output_broken = false;
        coordinator.inflight = Some(OutputRecoveryAttempt {
            recovery_id: OutputRecoveryId(1),
            output_generation: OutputGeneration(2),
            retry_count: 0,
        });
        assert!(!coordinator.active_failure_is_actionable(1));
        assert!(coordinator.inflight_failure_is_actionable(2));
        assert!(!coordinator.inflight_failure_is_actionable(3));
    }

    #[test]
    fn broken_fixed_output_retries_only_after_its_device_returns() {
        let mut coordinator = OutputRecoveryCoordinator::new(
            Some("device-b".to_string()),
            Some("device-b".to_string()),
        );
        coordinator.output_broken = true;
        let device_a = device::AudioDevice {
            id: "device-a".to_string(),
            name: "Speakers".to_string(),
            is_default: true,
        };
        let device_b = device::AudioDevice {
            id: "device-b".to_string(),
            name: "USB DAC".to_string(),
            is_default: false,
        };

        assert!(!coordinator.should_retry_after_topology(std::slice::from_ref(&device_a)));
        assert!(coordinator.should_retry_after_topology(&[device_a, device_b]));
    }

    #[test]
    fn configured_output_falls_back_to_default_without_losing_the_first_error() {
        let mut attempts = Vec::new();
        let initialized = initialize_output(Some("usb-dac"), |selection| {
            attempts.push(selection.map(str::to_owned));
            if selection.is_some() {
                Err(PlaybackError::DeviceUnavailable(
                    "configured endpoint is offline".to_string(),
                ))
            } else {
                Ok("system-default")
            }
        })
        .unwrap();

        assert_eq!(
            attempts,
            vec![Some("usb-dac".to_string()), None],
            "the configured output must be attempted before the temporary fallback"
        );
        assert_eq!(initialized.output, "system-default");
        assert!(matches!(
            initialized.fallback_from,
            Some(PlaybackError::DeviceUnavailable(message))
                if message == "configured endpoint is offline"
        ));
    }

    #[test]
    fn follow_default_startup_never_retries_the_same_default_as_a_fallback() {
        let mut attempts = 0;
        let error = initialize_output::<()>(None, |_| {
            attempts += 1;
            Err(PlaybackError::DeviceUnavailable(
                "no default output".to_string(),
            ))
        })
        .unwrap_err();

        assert_eq!(attempts, 1);
        assert_eq!(
            error,
            PlaybackError::DeviceUnavailable("no default output".to_string())
        );
    }

    #[test]
    fn temporary_default_keeps_fixed_selection_degraded_until_it_returns() {
        let coordinator = OutputRecoveryCoordinator::new(Some("device-b".to_string()), None);
        let device_a = device::AudioDevice {
            id: "device-a".to_string(),
            name: "Speakers".to_string(),
            is_default: true,
        };
        let device_b = device::AudioDevice {
            id: "device-b".to_string(),
            name: "USB DAC".to_string(),
            is_default: false,
        };

        assert_eq!(coordinator.desired_selection.as_deref(), Some("device-b"));
        assert!(coordinator.selection_degraded);
        assert!(!coordinator.output_broken);
        assert!(coordinator.active_failure_is_actionable(1));
        assert!(!coordinator.should_retry_after_topology(std::slice::from_ref(&device_a)));
        assert!(coordinator.should_retry_after_topology(&[device_a, device_b]));
    }

    #[test]
    fn legacy_name_degraded_selection_retries_by_display_name() {
        let coordinator = OutputRecoveryCoordinator::new(Some("USB DAC".to_string()), None);
        let device = device::AudioDevice {
            id: "stable-device-b".to_string(),
            name: "USB DAC".to_string(),
            is_default: false,
        };

        assert!(coordinator.should_retry_after_topology(&[device]));
    }

    #[test]
    fn successful_legacy_resolution_uses_the_stable_id_without_degraded_retry() {
        let coordinator = OutputRecoveryCoordinator::new(
            Some("USB DAC".to_string()),
            Some("stable-device-b".to_string()),
        );

        assert_eq!(
            coordinator.desired_selection.as_deref(),
            Some("stable-device-b")
        );
        assert!(!coordinator.selection_degraded);
        assert!(
            !coordinator.should_retry_after_topology(&[device::AudioDevice {
                id: "stable-device-b".to_string(),
                name: "USB DAC".to_string(),
                is_default: false,
            }])
        );
    }
}
