//! Windows/macOS media controls using souvlaki
//!
//! Provides system media controls integration for Windows (SMTC) and macOS (MPNowPlayingInfoCenter)

use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata as SouvlakiMetadata, MediaPlayback,
    MediaPosition, PlatformConfig, SeekDirection,
};
#[cfg(target_os = "windows")]
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

use super::{MediaCommand, MediaPlaybackStatus, MediaState, publication::PublishedState};

/// Convert our MediaPlaybackStatus to souvlaki's MediaPlayback
fn to_souvlaki_playback(status: MediaPlaybackStatus, position_us: u64) -> MediaPlayback {
    match status {
        MediaPlaybackStatus::Playing => MediaPlayback::Playing {
            progress: Some(MediaPosition(Duration::from_micros(position_us))),
        },
        MediaPlaybackStatus::Paused => MediaPlayback::Paused {
            progress: Some(MediaPosition(Duration::from_micros(position_us))),
        },
        MediaPlaybackStatus::Stopped => MediaPlayback::Stopped,
    }
}

/// Shared state for thread-safe access
struct SharedState {
    controls: MediaControls,
    published: PublishedState,
}

/// Handle to control media controls from the application (Windows/macOS implementation)
#[derive(Clone)]
pub struct SouvlakiMediaHandle {
    state: Arc<Mutex<Option<SharedState>>>,
}

impl std::fmt::Debug for SouvlakiMediaHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SouvlakiMediaHandle").finish()
    }
}

impl SouvlakiMediaHandle {
    /// Update media controls state
    pub fn update(&self, state: MediaState) {
        if let Ok(mut guard) = self.state.lock()
            && let Some(SharedState {
                controls,
                published,
            }) = guard.as_mut()
        {
            published.sync_metadata(&state.metadata, |source| {
                let artist = source.artists.join(", ");
                let art_url = source.art_url();
                let metadata = SouvlakiMetadata {
                    title: Some(source.title.as_deref().unwrap_or_default()),
                    artist: Some(&artist),
                    album: Some(source.album.as_deref().unwrap_or_default()),
                    cover_url: art_url.as_deref(),
                    duration: source
                        .length_us
                        .map(|us| Duration::from_micros(us.max(0) as u64)),
                };

                if let Err(err) = controls.set_metadata(metadata) {
                    tracing::debug!("Failed to update media metadata: {:?}", err);
                    return false;
                }
                true
            });
            published.sync_playback(&state, Instant::now(), |status, position| {
                let playback = to_souvlaki_playback(status, position);
                if let Err(err) = controls.set_playback(playback) {
                    tracing::debug!("Failed to update media playback: {:?}", err);
                    return false;
                }
                true
            });
        }
    }
}

/// Start media controls service using souvlaki
pub fn start(
    window_handle: Option<usize>,
) -> (SouvlakiMediaHandle, mpsc::UnboundedReceiver<MediaCommand>) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let state = Arc::new(Mutex::new(None));

    #[cfg(target_os = "windows")]
    let hwnd = match window_handle {
        Some(handle) => Some(handle as *mut c_void),
        None => {
            tracing::warn!(
                "Skipping Windows media controls initialization because no HWND was available"
            );
            return (SouvlakiMediaHandle { state }, cmd_rx);
        }
    };

    #[cfg(target_os = "macos")]
    let hwnd = {
        let _ = window_handle;
        None
    };

    let config = PlatformConfig {
        dbus_name: "rustle", // Not used on Windows/macOS
        display_name: "Rustle",
        hwnd,
    };

    // Try to create media controls
    match catch_unwind(AssertUnwindSafe(|| MediaControls::new(config))) {
        Ok(Ok(mut controls)) => {
            // Attach event handler
            let tx = cmd_tx.clone();
            if let Err(e) = controls.attach(move |event: MediaControlEvent| {
                let cmd = match event {
                    MediaControlEvent::Play => Some(MediaCommand::Play),
                    MediaControlEvent::Pause => Some(MediaCommand::Pause),
                    MediaControlEvent::Toggle => Some(MediaCommand::PlayPause),
                    MediaControlEvent::Next => Some(MediaCommand::Next),
                    MediaControlEvent::Previous => Some(MediaCommand::Previous),
                    MediaControlEvent::Stop => Some(MediaCommand::Stop),
                    MediaControlEvent::Seek(direction) => {
                        // Seek by 10 seconds
                        let offset = match direction {
                            SeekDirection::Forward => 10_000_000i64, // 10 seconds in microseconds
                            SeekDirection::Backward => -10_000_000i64,
                        };
                        Some(MediaCommand::Seek(offset))
                    }
                    MediaControlEvent::SeekBy(direction, duration) => {
                        let micros = duration.as_micros() as i64;
                        let offset = match direction {
                            SeekDirection::Forward => micros,
                            SeekDirection::Backward => -micros,
                        };
                        Some(MediaCommand::Seek(offset))
                    }
                    MediaControlEvent::SetPosition(pos) => Some(MediaCommand::SetPosition(
                        String::new(),
                        pos.0.as_micros() as i64,
                    )),
                    MediaControlEvent::SetVolume(volume) => Some(MediaCommand::SetVolume(volume)),
                    MediaControlEvent::Raise => Some(MediaCommand::Raise),
                    MediaControlEvent::Quit => Some(MediaCommand::Quit),
                    MediaControlEvent::OpenUri(uri) => Some(MediaCommand::OpenUri(uri)),
                    _ => None,
                };

                if let Some(cmd) = cmd {
                    let _ = tx.send(cmd);
                }
            }) {
                tracing::warn!("Failed to attach media controls event handler: {:?}", e);
            }

            *state.lock().unwrap() = Some(SharedState {
                controls,
                published: PublishedState::default(),
            });
            tracing::info!("Media controls (souvlaki) initialized successfully");
        }
        Ok(Err(e)) => {
            tracing::warn!("Failed to create media controls: {:?}", e);
        }
        Err(_) => {
            tracing::warn!("Media controls initialization panicked; disabling media controls");
        }
    }

    (SouvlakiMediaHandle { state }, cmd_rx)
}
