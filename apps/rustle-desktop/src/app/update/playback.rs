// src/app/update/playback.rs
//! Playback control message handlers

use crate::app::playback_machine::PlaybackOrigin;
use crate::i18n::Key;
use iced::Task;
use std::time::Duration;

use crate::app::helpers::update_tray_state_with_favorite;
use crate::app::message::Message;
use crate::app::state::App;
use crate::audio::AudioEvent;

fn checkpoint_due(last: &mut Option<iced::time::Instant>, now: iced::time::Instant) -> bool {
    if now.duration_since(*last.get_or_insert(now)) < Duration::from_secs(5) {
        return false;
    }
    *last = Some(now);
    true
}

fn resolve_online_track<'a>(
    current_page_tracks: Option<&'a [crate::api::Track]>,
    legacy_tracks: &'a [crate::api::Track],
    ncm_id: u64,
) -> Option<&'a crate::api::Track> {
    current_page_tracks
        .into_iter()
        .flatten()
        .chain(legacy_tracks)
        .find(|track| track.id == ncm_id)
}

fn initial_output_needs_migration(
    configured: &Option<String>,
    requested: &Option<String>,
    resolved: &Option<String>,
) -> bool {
    requested.is_some() && resolved.is_some() && configured == requested && requested != resolved
}

fn manual_output_request_matches(
    pending: &Option<Option<String>>,
    reason: crate::audio::OutputRecoveryReason,
    requested: &Option<String>,
) -> bool {
    reason == crate::audio::OutputRecoveryReason::ManualSelection
        && pending.as_ref() == Some(requested)
}

impl App {
    /// Handle playback-related messages
    pub fn handle_playback(&mut self, message: &Message) -> Option<Task<Message>> {
        let locale = self.core.locale;
        match message {
            Message::PlaySong(id) => {
                tracing::info!("Playing song id: {}", id);
                if matches!(self.ui.current_route, crate::app::Route::Downloads)
                    && let Some(song) = self.core.download_manager.local_song(*id)
                {
                    let existing =
                        self.playback.queue.iter().position(|entry| {
                            entry.file_path == song.file_path || entry.id == song.id
                        });
                    let index = if let Some(index) = existing {
                        if let Some(entry) = self.playback.queue.get_mut(index) {
                            entry.file_path = song.file_path;
                            entry.is_missing = false;
                        }
                        index
                    } else {
                        self.clear_shuffle_cache();
                        self.playback.queue.push(song);
                        self.persist_queue_snapshot();
                        self.playback.queue.len() - 1
                    };
                    self.playback
                        .queue
                        .set_origin(index, PlaybackOrigin::Normal);
                    return Some(self.play_song_at_index(index));
                }
                // Find song in queue or add it
                if let Some(idx) = self.playback.queue.iter().position(|s| s.id == *id) {
                    self.playback.queue.set_origin(idx, PlaybackOrigin::Normal);
                    return Some(self.play_song_at_index(idx));
                }

                // Try to find in DB songs
                if let Some(song) = self.library.db_songs.iter().find(|s| s.id == *id).cloned() {
                    self.clear_shuffle_cache();
                    self.playback.queue.push(song);
                    self.persist_queue_snapshot();
                    let idx = self.playback.queue.len() - 1;
                    return Some(self.play_song_at_index(idx));
                }

                // Try NCM playlist songs
                if *id < 0 {
                    let Some(ncm_id) = id.checked_neg().and_then(|value| u64::try_from(value).ok())
                    else {
                        tracing::warn!(song_id = *id, "playlist_song_id_invalid");
                        return Some(Self::toast_warning(
                            locale.get(Key::UnknownSong).to_string(),
                        ));
                    };
                    if let Some(song_info) = resolve_online_track(
                        self.ui.playlist_page.current_online_tracks(),
                        &self.ui.home.current_ncm_playlist_songs,
                        ncm_id,
                    )
                    .cloned()
                    {
                        self.extend_queue_artist_metadata(std::slice::from_ref(&song_info));
                        let db_song = Self::ncm_track_to_db_song(&song_info);
                        self.clear_shuffle_cache();
                        self.playback.queue.push(db_song);
                        self.persist_queue_snapshot();
                        let idx = self.playback.queue.len() - 1;
                        let origin = self
                            .current_route_ncm_scrobble_source()
                            .map_or(PlaybackOrigin::Normal, |source_id| PlaybackOrigin::Ncm {
                                source_id,
                            });
                        self.playback.queue.set_origin(idx, origin);
                        return Some(self.play_song_at_index(idx));
                    }

                    let page_id = self.ui.playlist_page.current.as_ref().map(|page| page.id);
                    let owned_track_count = self
                        .ui
                        .playlist_page
                        .current_online_tracks()
                        .map_or(0, <[crate::api::Track]>::len);
                    tracing::warn!(
                        song_id = *id,
                        ncm_id,
                        page_id = ?page_id,
                        generation = self.ui.playlist_page.ncm_load_generation,
                        owned_track_count,
                        "playlist_song_resolution_failed"
                    );
                    return Some(Self::toast_warning(
                        locale.get(Key::SongsNotReady).to_string(),
                    ));
                }

                Some(Task::none())
            }

            Message::TogglePlayback => {
                tracing::info!("TogglePlayback message received");
                Some(self.toggle_current_playback())
            }

            Message::NextSong => Some(self.play_next_song()),

            Message::PrevSong => Some(self.play_prev_song()),

            Message::HoverSeek(value) => {
                self.ui.hover_seek = *value;
                Some(Task::none())
            }
            Message::RetryPlayback => {
                let entry = self.playback.retry_entry.take();
                self.playback.consecutive_failures = 0;
                Some(
                    entry
                        .and_then(|entry| self.playback.queue.index_of(entry))
                        .map_or_else(Task::none, |index| self.play_song_at_index(index)),
                )
            }
            Message::SeekPreview(position) => {
                self.ui.seek_preview_position = Some(*position);
                Some(Task::none())
            }

            Message::SeekRelease => Some(self.apply_seek()),

            Message::SetVolume(volume) => {
                self.set_output_volume(*volume, true);
                Some(Task::none())
            }

            Message::PlaybackTick => Some(self.handle_playback_tick()),

            Message::CyclePlayMode => {
                if self.is_fm_mode() {
                    return Some(Self::toast_error(locale.get(Key::FmModeLocked).to_string()));
                }

                self.core.settings.play_mode = self.core.settings.play_mode.next();
                let _ = self.core.settings.save();
                tracing::info!(
                    "Play mode changed to: {}",
                    self.core.settings.play_mode.display_name()
                );

                let is_playing = self.playback_is_playing();
                self.update_tray_and_mpris_current(is_playing);

                // Clear shuffle cache and re-calculate for new mode
                self.clear_shuffle_cache();
                self.cache_shuffle_indices();

                // Refresh coordinator window (adjacent indices may have changed)
                self.refresh_preload_window();

                Some(self.preload_adjacent_tracks_with_ncm())
            }

            // Streaming playback messages
            Message::StreamingEvent(event) => Some(self.handle_streaming_event(event.clone())),

            Message::AudioEvent(event) => {
                let task = self.handle_audio_event(event.clone());
                if let Some(discord_task) = self.maybe_update_discord(event) {
                    Some(Task::batch(vec![task, discord_task]))
                } else {
                    Some(task)
                }
            }

            _ => None,
        }
    }

    pub(super) fn update_tray_and_mpris_current(&mut self, is_playing: bool) {
        let (title, artist, ncm_song_id, is_favorited) = self
            .playback
            .current_song
            .as_ref()
            .map(|song| {
                let ncm_song_id = (song.id < 0).then(|| (-song.id) as u64);
                let is_favorited = ncm_song_id
                    .and_then(|ncm_id| {
                        self.core
                            .user_info
                            .as_ref()
                            .map(|user| user.like_songs.contains(&ncm_id))
                    })
                    .unwrap_or(false);

                (
                    Some(song.title.clone()),
                    Some(song.artist.clone()),
                    ncm_song_id,
                    is_favorited,
                )
            })
            .unwrap_or((None, None, None, false));
        update_tray_state_with_favorite(
            is_playing,
            title,
            artist,
            self.core.settings.play_mode,
            ncm_song_id,
            is_favorited,
            self.core.locale.language,
        );
        self.update_mpris_state();
    }

    fn apply_seek(&mut self) -> Task<Message> {
        if let Some(preview_pos) = self.ui.seek_preview_position.take() {
            self.refresh_playback_runtime();
            let info = self.playback_info().clone();

            if info.duration.as_secs_f32() > 0.0 {
                let seek_pos =
                    std::time::Duration::from_secs_f32(preview_pos * info.duration.as_secs_f32());
                self.seek_to_position(seek_pos);
            } else if let Some(song) = self.playback.current_song.clone() {
                let path = std::path::PathBuf::from(&song.file_path);
                if !song.file_path.is_empty() && path.exists() {
                    let duration = song.duration_secs as f32;
                    let seek_pos = std::time::Duration::from_secs_f32(preview_pos * duration);
                    if self
                        .restart_audio_path_for_song_at_position(&song, seek_pos)
                        .is_ok()
                    {
                        return Task::none();
                    }
                }
            }
        }
        Task::none()
    }

    pub fn update_audio_tick(&mut self) {
        self.tick_audio_output();
    }

    fn handle_playback_tick(&mut self) -> Task<Message> {
        self.update_audio_tick();
        let analysis_now = std::time::Instant::now();
        if self.core.settings.playback.automix_enabled
            && self
                .playback
                .automix_analysis_poll_at
                .is_none_or(|last| analysis_now.duration_since(last) >= Duration::from_secs(2))
        {
            self.playback.automix_analysis_poll_at = Some(analysis_now);
            if let Some(song) = self.playback.current_song.clone() {
                self.schedule_automix_analysis_window(&song);
            }
        }
        let crossfade_task = self
            .try_start_natural_crossfade()
            .unwrap_or_else(Task::none);
        let now = iced::time::Instant::now();
        let should_sync_mpris = self
            .ui
            .last_mpris_sync
            .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(1));
        if should_sync_mpris {
            self.ui.last_mpris_sync = Some(now);
            self.update_mpris_state();
        }

        self.check_lyrics_page_close();
        let lyrics_viewport_task = self.flush_pending_lyrics_viewport_after_animation();

        if self.playback_is_playing()
            && self.playback.current_song.is_some()
            && self.playback.machine.pending.is_none()
            && checkpoint_due(&mut self.ui.last_position_save, now)
        {
            self.persist_committed_playback(self.playback_info().position.as_secs_f64());
        }

        Task::batch([lyrics_viewport_task, crossfade_task])
    }

    pub fn handle_audio_event(&mut self, event: AudioEvent) -> Task<Message> {
        let locale = self.core.locale;
        if let AudioEvent::PreloadFailed { identity, error } = &event {
            tracing::warn!("Preload failed: identity={:?}, error={}", identity, error);
            self.playback
                .audio_preload_manager
                .mark_failed_by_identity(identity);
            self.release_preload_request(identity.clone());
            return Task::none();
        }

        if !self.audio_event_is_current(&event) {
            return Task::none();
        }
        self.refresh_playback_runtime();

        let should_sync_mpris = matches!(
            &event,
            AudioEvent::SeekComplete { .. }
                | AudioEvent::SeekStarted { .. }
                | AudioEvent::StateChanged { .. }
                | AudioEvent::BufferingStarted { .. }
                | AudioEvent::BufferingEnded { .. }
        );

        match event {
            AudioEvent::OutputReady {
                requested_selection,
                resolved_selection,
                active_device,
                output_generation,
            } => {
                tracing::info!(
                    output_generation = output_generation.0,
                    device_id = %active_device.id,
                    "Initial audio output is ready"
                );
                if initial_output_needs_migration(
                    &self.core.settings.system.audio_output_device,
                    &requested_selection,
                    &resolved_selection,
                ) {
                    self.core.settings.system.audio_output_device = resolved_selection;
                    return Task::done(Message::SaveSettings);
                }
            }
            AudioEvent::DevicesChanged {
                devices,
                default_device_id,
            } => {
                tracing::debug!(
                    device_count = devices.len(),
                    default_device_id = default_device_id.as_deref().unwrap_or("-"),
                    "Audio output device projection refreshed"
                );
                self.core.audio_output_devices = devices;
            }
            AudioEvent::Started {
                request_id, path, ..
            } => {
                return self.handle_audio_started_event(request_id, path);
            }
            AudioEvent::Paused {
                request_id,
                position,
                ..
            } => {
                return self.handle_audio_paused_event(request_id, position);
            }
            AudioEvent::Resumed { .. } => return self.handle_audio_resumed_event(),
            AudioEvent::Stopped { .. } => return self.handle_audio_stopped_event(),
            AudioEvent::SeekComplete { position, .. } => {
                #[cfg(target_os = "linux")]
                if let Some(handle) = &self.core.mpris_handle {
                    handle.seeked(position.as_micros() as i64);
                }
                tracing::debug!("AudioEvent::SeekComplete at {:?}", position);
            }
            AudioEvent::SeekFailed { error, .. } => {
                tracing::warn!("Seek failed: {}", error);
                if matches!(error, crate::audio::PlaybackError::SeekUnsupported(_)) {
                    return Self::toast_warning(locale.get(Key::SeekUnsupported).to_string());
                }
                if matches!(
                    error,
                    crate::audio::PlaybackError::StreamingFailed(_)
                        | crate::audio::PlaybackError::UnsupportedStreaming(_)
                        | crate::audio::PlaybackError::NetworkError(_)
                ) {
                    let progress = self
                        .playback
                        .active_streaming_buffer
                        .as_ref()
                        .map(|buffer| {
                            let target = buffer.policy().high_water_mark_bytes().max(1);
                            (buffer.buffered_ahead().min(target) * 100 / target) as u32
                        })
                        .unwrap_or(0);
                    return Self::toast_info(locale.buffering(progress));
                }
            }
            AudioEvent::SeekStarted {
                target_position, ..
            } => {
                tracing::debug!("AudioEvent::SeekStarted: target={:?}", target_position);
            }
            AudioEvent::StateChanged {
                old_status,
                new_status,
                ..
            } => {
                tracing::debug!(
                    "AudioEvent::StateChanged: {:?} -> {:?}",
                    old_status,
                    new_status
                );
            }
            AudioEvent::CacheProgress {
                cached,
                total,
                progress,
                ..
            } => {
                tracing::trace!(
                    "AudioEvent::CacheProgress: {}/{} ({:.1}%)",
                    cached,
                    total,
                    progress * 100.0
                );
            }
            AudioEvent::BufferingStarted { position, .. } => {
                tracing::info!("AudioEvent::BufferingStarted at {:?}", position);
            }
            AudioEvent::BufferingEnded { .. } => {
                tracing::info!("AudioEvent::BufferingEnded");
            }
            AudioEvent::PreloadReady {
                identity,
                duration,
                path,
            } => {
                tracing::debug!(
                    "AudioEvent::PreloadReady: identity={:?}, path={:?}",
                    identity,
                    path
                );
                self.handle_audio_preload_ready(identity, duration, path);
            }
            AudioEvent::PreloadFailed { .. } => {
                unreachable!("preload failures are handled before current-event filtering")
            }
            AudioEvent::OutputRecoveryStarted {
                recovery_id,
                reason,
                position,
                ..
            } => {
                tracing::info!(
                    recovery_id = recovery_id.0,
                    ?reason,
                    position_ms = position.as_millis(),
                    "Audio output recovery started"
                );
                self.clear_scheduled_transition_state();
                let released = self.playback.audio_preload_manager.reset();
                self.release_preload_requests(released);
            }
            AudioEvent::OutputRecoveryRetryScheduled {
                recovery_id,
                reason,
                error,
                ..
            } => {
                tracing::warn!(
                    recovery_id = recovery_id.0,
                    ?reason,
                    %error,
                    "Audio output recovery will retry once"
                );
            }
            AudioEvent::OutputRecovered {
                recovery_id,
                output_generation,
                reason,
                requested_selection,
                resolved_selection,
                position,
                intent,
                ..
            } => {
                tracing::info!(
                    recovery_id = recovery_id.0,
                    output_generation = output_generation.0,
                    ?reason,
                    position_ms = position.as_millis(),
                    ?intent,
                    "Audio output recovery committed"
                );
                let mut tasks = Vec::new();
                if manual_output_request_matches(
                    &self.core.pending_audio_output_device,
                    reason,
                    &requested_selection,
                ) {
                    self.core.settings.system.audio_output_device = resolved_selection;
                    self.core.pending_audio_output_device = None;
                    tasks.push(Task::done(Message::SaveSettings));
                }
                self.refresh_playback_runtime();
                self.update_tray_and_mpris_current(
                    intent == crate::audio::OutputRecoveryIntent::Playing,
                );
                self.refresh_preload_window();
                tasks.push(self.preload_adjacent_tracks_with_ncm());
                return Task::batch(tasks);
            }
            AudioEvent::OutputRecoveryFailed {
                recovery_id,
                reason,
                requested_selection,
                error,
                ..
            } => {
                tracing::error!(
                    recovery_id = recovery_id.0,
                    ?reason,
                    %error,
                    "Audio output recovery failed"
                );
                let safe_summary = self
                    .core
                    .locale
                    .error_summary(&crate::error::AppError::from(error))
                    .to_owned();
                if manual_output_request_matches(
                    &self.core.pending_audio_output_device,
                    reason,
                    &requested_selection,
                ) {
                    self.core.pending_audio_output_device = None;
                }
                return Self::toast_error(safe_summary);
            }
            AudioEvent::Finished { context } => {
                tracing::info!("Song finished (AudioEvent::Finished)");
                if self.playback.machine.pending.is_none() && self.playback.current_song.is_some() {
                    return self.handle_song_finished();
                }
                self.playback.machine.defer_finish_during_selection(context);
            }
            AudioEvent::Error {
                request_id, error, ..
            } => return self.handle_audio_error_event(request_id, error),
        }

        if should_sync_mpris {
            self.refresh_playback_runtime();
            self.update_mpris_state();
        }

        Task::none()
    }

    fn accepts_preload_identity(&self, identity: &crate::audio::identity::PreloadIdentity) -> bool {
        self.accepts_audio_preload_identity(identity)
    }
    pub(super) fn audio_event_is_current(&self, event: &AudioEvent) -> bool {
        match event {
            AudioEvent::OutputReady { .. }
            | AudioEvent::DevicesChanged { .. }
            | AudioEvent::OutputRecoveryRetryScheduled { .. } => true,
            AudioEvent::OutputRecoveryStarted { context, .. }
            | AudioEvent::OutputRecovered { context, .. }
            | AudioEvent::OutputRecoveryFailed { context, .. } => context
                .as_ref()
                .is_none_or(|context| self.accepts_audio_context(context)),
            AudioEvent::PreloadReady { identity, .. }
            | AudioEvent::PreloadFailed { identity, .. } => self.accepts_preload_identity(identity),
            AudioEvent::SeekComplete { context, nonce, .. }
            | AudioEvent::SeekFailed { context, nonce, .. }
            | AudioEvent::SeekStarted { context, nonce, .. } => {
                self.accepts_audio_seek(context, *nonce)
            }
            AudioEvent::Started { context, .. }
            | AudioEvent::Paused { context, .. }
            | AudioEvent::Resumed { context }
            | AudioEvent::Stopped { context }
            | AudioEvent::StateChanged { context, .. }
            | AudioEvent::CacheProgress { context, .. }
            | AudioEvent::BufferingStarted { context, .. }
            | AudioEvent::BufferingEnded { context }
            | AudioEvent::Finished { context }
            | AudioEvent::Error { context, .. } => self.accepts_audio_context(context),
        }
    }
    fn handle_streaming_event(
        &mut self,
        event: crate::audio::streaming::StreamingEvent,
    ) -> Task<Message> {
        use crate::audio::streaming::{StreamingEventKind, StreamingIdentity};

        let is_current = match &event.identity {
            StreamingIdentity::Playback(context) => self.accepts_audio_context(context),
            StreamingIdentity::Preload(identity) => self.accepts_preload_identity(identity),
        };
        if !is_current {
            return Task::none();
        }

        match event.kind {
            StreamingEventKind::Playable => tracing::info!("Streaming track is now playable"),
            StreamingEventKind::CacheProgress(cached, total) => {
                tracing::trace!("Streaming cache progress: {}/{} bytes", cached, total)
            }
            StreamingEventKind::DownloadComplete => {
                tracing::info!("Streaming download complete; final cache publication pending")
            }
            StreamingEventKind::Complete => {
                tracing::info!("Streaming download and cache publication complete")
            }
            StreamingEventKind::CacheFinalized(path) => {
                tracing::info!("Streaming cache finalized at {:?}", path);
            }
            StreamingEventKind::CacheFinalizationFailed(err) => {
                tracing::warn!(
                    "Streaming cache finalization failed; continuing with retained audio: {}",
                    err
                )
            }
            StreamingEventKind::Error(err) => {
                tracing::error!(identity = ?event.identity, error = %err, "Streaming coordinator failed");
                // SharedBuffer health is authoritative after startup. The audio
                // thread stops a terminal current stream and emits the single
                // user-visible AudioEvent::Error; removing the app reference
                // here would duplicate the toast and leave the Sink unmanaged.
            }
        }
        Task::none()
    }
}

#[cfg(test)]
mod playlist_track_resolution_tests {
    use super::resolve_online_track;
    use crate::api::Track;

    fn track(id: u64, title: &str) -> Track {
        Track {
            id,
            title: title.to_string(),
            ..Track::default()
        }
    }

    #[test]
    fn current_page_tracks_win_over_unrelated_or_stale_global_cache() {
        let page = [track(42, "page")];
        let legacy = [track(7, "other"), track(42, "stale")];

        let resolved = resolve_online_track(Some(&page), &legacy, 42).expect("page track");
        assert_eq!(resolved.title, "page");
        assert_eq!(
            resolve_online_track(Some(&page), &[], 42)
                .expect("page track without global cache")
                .title,
            "page"
        );
        assert!(resolve_online_track(Some(&page), &legacy, 99).is_none());
    }
}

#[cfg(test)]
mod output_device_tests {
    use super::*;

    #[test]
    fn checkpoint_period_is_independent_of_tick_rate() {
        let start = iced::time::Instant::now();
        for interval in [100, 500, 1000] {
            let mut last = None;
            for tick in 0..=10_000 / interval {
                let elapsed = tick * interval;
                assert_eq!(
                    checkpoint_due(&mut last, start + Duration::from_millis(elapsed)),
                    matches!(elapsed, 5000 | 10000)
                );
            }
        }
    }

    #[test]
    fn settings_commit_only_for_matching_manual_recovery() {
        let pending = Some(Some("device-b".to_string()));
        assert!(manual_output_request_matches(
            &pending,
            crate::audio::OutputRecoveryReason::ManualSelection,
            &Some("device-b".to_string()),
        ));
        assert!(!manual_output_request_matches(
            &pending,
            crate::audio::OutputRecoveryReason::ManualSelection,
            &Some("device-a".to_string()),
        ));
        assert!(!manual_output_request_matches(
            &pending,
            crate::audio::OutputRecoveryReason::StreamFailed,
            &Some("device-b".to_string()),
        ));
    }

    #[test]
    fn legacy_name_migrates_only_when_it_is_the_configured_request() {
        let configured = Some("Speakers".to_string());
        let resolved = Some("wasapi:stable-id".to_string());
        assert!(initial_output_needs_migration(
            &configured,
            &configured,
            &resolved,
        ));
        assert!(!initial_output_needs_migration(
            &resolved,
            &configured,
            &resolved,
        ));
        assert!(!initial_output_needs_migration(&None, &None, &None));
        assert!(!initial_output_needs_migration(
            &configured,
            &configured,
            &None,
        ));
    }
}
