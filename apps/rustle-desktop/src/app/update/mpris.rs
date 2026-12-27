// src/app/update/mpris.rs
//! Media controls message handlers

use iced::Task;
use std::time::Duration;

use crate::app::message::Message;
use crate::app::state::App;
use crate::platform::media_controls::{
    MediaCommand, MediaMetadata, MediaPlaybackStatus, MediaState, MediaTrackId, is_available,
};

impl App {
    fn media_track_id(&self) -> Option<MediaTrackId> {
        let song = self.playback.current_song.as_ref()?;
        let entry = self
            .playback
            .machine
            .current
            .as_ref()
            .and_then(|target| target.entry)
            .map_or(0, |entry| entry.0);
        Some(MediaTrackId {
            song: song.id,
            entry,
        })
    }

    /// Handle media controls related messages
    pub fn handle_mpris(&mut self, message: &Message) -> Option<Task<Message>> {
        match message {
            Message::MprisStartedWithHandle(handle, rx) => {
                // Only process if media controls are available on this platform
                if !is_available() {
                    return Some(Task::none());
                }

                tracing::info!("Media controls service started");
                self.core.mpris_rx = Some(rx.clone());

                // Store the handle globally for updates
                let handle_clone = handle.clone();
                crate::app::helpers::set_mpris_handle(handle.clone());
                self.core.mpris_handle = Some(handle_clone);
                self.update_mpris_state();

                // Start listening for media control commands
                let rx = rx.clone();
                Some(Task::run(
                    async_stream::stream! {
                        loop {
                            let cmd = rx.lock().await.recv().await;
                            if let Some(cmd) = cmd {
                                yield cmd;
                            } else {
                                break;
                            }
                        }
                    },
                    Message::MprisCommand,
                ))
            }

            Message::MprisCommand(cmd) => self.handle_mpris_command(cmd),

            _ => None,
        }
    }

    /// Handle a specific media control command
    fn handle_mpris_command(&mut self, cmd: &MediaCommand) -> Option<Task<Message>> {
        match cmd {
            MediaCommand::Play => {
                if self.playback_output_available() && !self.playback_is_playing() {
                    Some(self.update(Message::TogglePlayback))
                } else {
                    Some(Task::none())
                }
            }

            MediaCommand::Pause => {
                if self.playback_is_playing() {
                    Some(self.update(Message::TogglePlayback))
                } else {
                    Some(Task::none())
                }
            }

            MediaCommand::PlayPause => Some(self.update(Message::TogglePlayback)),

            MediaCommand::Stop => {
                self.stop_and_clear_current_playback();
                Some(Task::none())
            }

            MediaCommand::Next => Some(self.update(Message::NextSong)),

            MediaCommand::Previous => Some(self.update(Message::PrevSong)),

            MediaCommand::Seek(offset_us) => {
                if self.playback_can_seek() {
                    let info = self.playback_info();
                    let current_us = info.position.as_micros() as i128;
                    let duration_us = info.duration.as_micros() as i128;
                    #[cfg(target_os = "linux")]
                    if duration_us > 0 && current_us + i128::from(*offset_us) > duration_us {
                        return Some(self.update(Message::NextSong));
                    }
                    let max_us = if duration_us > 0 {
                        duration_us
                    } else {
                        i128::MAX
                    };
                    let new_pos = (current_us + i128::from(*offset_us)).clamp(0, max_us) as u64;
                    let new_pos = Duration::from_micros(new_pos);
                    self.seek_to_position(new_pos);
                }
                Some(Task::none())
            }

            MediaCommand::SetPosition(track_id, position_us) => {
                #[cfg(target_os = "linux")]
                if self.media_track_id().map(MediaTrackId::mpris_path).as_ref() != Some(track_id) {
                    return Some(Task::none());
                }
                #[cfg(not(target_os = "linux"))]
                let _ = track_id;
                if self.playback_can_seek() {
                    let duration_us = self.playback_info().duration.as_micros() as i128;
                    #[cfg(target_os = "linux")]
                    if *position_us < 0
                        || (duration_us > 0 && i128::from(*position_us) >= duration_us)
                    {
                        return Some(Task::none());
                    }
                    let max_us = if duration_us > 0 {
                        duration_us
                    } else {
                        i128::MAX
                    };
                    let new_pos = (*position_us as i128).clamp(0, max_us) as u64;
                    let new_pos = Duration::from_micros(new_pos);
                    self.seek_to_position(new_pos);
                }
                Some(Task::none())
            }

            #[cfg(target_os = "linux")]
            MediaCommand::SetPlayMode(mode) => {
                if self.is_fm_mode() || *mode == self.core.settings.play_mode {
                    return Some(Task::none());
                }
                Some(self.update(Message::TrayCommand(
                    crate::features::TrayCommand::SetPlayMode(*mode),
                )))
            }
            MediaCommand::SetVolume(volume) => {
                Some(self.update(Message::SetVolume(*volume as f32)))
            }

            MediaCommand::Raise => {
                if self.core.is_window_hidden() {
                    Some(self.update(Message::ShowWindow))
                } else {
                    Some(Task::none())
                }
            }

            MediaCommand::Quit => Some(self.exit_after_save()),

            MediaCommand::OpenUri(uri) => Some(Task::done(Message::UriReceived(uri.clone()))),
        }
    }

    /// Update media controls state when playback changes
    pub fn update_mpris_state(&mut self) {
        if let Some(handle) = &self.core.mpris_handle {
            let runtime = self.playback_runtime();
            let status = if !runtime.has_loaded_audio {
                MediaPlaybackStatus::Stopped
            } else if runtime.is_playing() {
                MediaPlaybackStatus::Playing
            } else {
                MediaPlaybackStatus::Paused
            };

            let track_id = self.media_track_id();
            let cached = &self.core.media_metadata;
            let metadata = if let Some(song) = &self.playback.current_song {
                let length_us = Some(song.duration_secs.saturating_mul(1_000_000));
                if cached.track_id == track_id
                    && cached.title.as_ref() == Some(&song.title)
                    && cached.artists.first() == Some(&song.artist)
                    && cached.album.as_ref() == Some(&song.album)
                    && cached.length_us == length_us
                    && cached.cover_source == song.cover_path
                {
                    cached.clone()
                } else {
                    std::sync::Arc::new(MediaMetadata {
                        track_id,
                        title: Some(song.title.clone()),
                        artists: vec![song.artist.clone()],
                        album: Some(song.album.clone()),
                        album_artists: vec![],
                        length_us,
                        cover_source: song.cover_path.clone(),
                    })
                }
            } else if cached.track_id.is_none() {
                cached.clone()
            } else {
                Default::default()
            };

            let position = runtime.info.position.as_micros() as i64;
            #[cfg(target_os = "linux")]
            let volume = runtime.info.volume;
            #[cfg(target_os = "linux")]
            let can_go_next = self.is_fm_mode() || self.calculate_next_index().is_some();
            #[cfg(target_os = "linux")]
            let can_go_previous = self.calculate_prev_index().is_some();
            #[cfg(target_os = "linux")]
            let can_play = self.playback_output_available();
            #[cfg(target_os = "linux")]
            let can_pause = can_play && runtime.has_loaded_audio;
            #[cfg(target_os = "linux")]
            let can_seek = can_play && self.playback_can_seek();

            self.core.media_metadata = metadata.clone();
            let state = MediaState {
                status,
                metadata,
                position_us: position,
                #[cfg(target_os = "linux")]
                play_mode: self.core.settings.play_mode,
                #[cfg(target_os = "linux")]
                volume: volume as f64,
                #[cfg(target_os = "linux")]
                can_go_next,
                #[cfg(target_os = "linux")]
                can_go_previous,
                #[cfg(target_os = "linux")]
                can_play,
                #[cfg(target_os = "linux")]
                can_pause,
                #[cfg(target_os = "linux")]
                can_seek,
            };

            // Update media controls state directly via handle
            handle.update(state);
        }
    }
}
