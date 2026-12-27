//! Media controls abstraction
//!
//! Provides a unified interface for system media controls across platforms.
//!
//! - Linux: Uses MPRIS D-Bus interface (mpris-server)
//! - Windows: Uses System Media Transport Controls (SMTC) via souvlaki
//! - macOS: Uses MPNowPlayingInfoCenter via souvlaki
//! - WASM: No-op (not available)

use tokio::sync::mpsc;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod souvlaki_impl;

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
mod publication;

// ============ Common Types (all platforms) ============

/// Commands that can be sent from media controls to the application
#[derive(Debug, Clone)]
pub enum MediaCommand {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    Seek(i64),
    SetPosition(String, i64),
    SetVolume(f64),
    #[cfg(target_os = "linux")]
    SetPlayMode(rustle_domain::playback::PlayMode),
    Raise,
    Quit,
    /// Open a URI (rustle:// or other supported scheme)
    OpenUri(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaTrackId {
    pub song: i64,
    pub entry: u64,
}

#[cfg(target_os = "linux")]
impl MediaTrackId {
    pub fn mpris_path(self) -> String {
        format!(
            "/org/{}/track/t{:x}_{}",
            crate::APP_BINARY_NAME,
            self.song,
            self.entry
        )
    }
}

/// Track metadata for media controls
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaMetadata {
    pub track_id: Option<MediaTrackId>,
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub album_artists: Vec<String>,
    pub length_us: Option<i64>,
    pub cover_source: Option<String>,
}

impl MediaMetadata {
    fn art_url(&self) -> Option<std::borrow::Cow<'_, str>> {
        let source = self.cover_source.as_deref()?;
        if source.starts_with("https://") || source.starts_with("http://") {
            return Some(source.into());
        }
        let path = if source.starts_with("file://") {
            url::Url::parse(source).ok()?.to_file_path().ok()?
        } else {
            std::path::PathBuf::from(source)
        };
        #[cfg(target_os = "windows")]
        return path
            .is_absolute()
            .then(|| format!("file://{}", path.display()).into());
        #[cfg(not(target_os = "windows"))]
        Some(url::Url::from_file_path(path).ok()?.to_string().into())
    }
}

/// Playback status
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum MediaPlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

/// Media controls state
#[derive(Debug, Clone, Default)]
pub struct MediaState {
    pub status: MediaPlaybackStatus,
    pub metadata: std::sync::Arc<MediaMetadata>,
    #[cfg(target_os = "linux")]
    pub play_mode: rustle_domain::playback::PlayMode,
    pub position_us: i64,
    #[cfg(target_os = "linux")]
    pub volume: f64,
    #[cfg(target_os = "linux")]
    pub can_go_next: bool,
    #[cfg(target_os = "linux")]
    pub can_go_previous: bool,
    #[cfg(target_os = "linux")]
    pub can_play: bool,
    #[cfg(target_os = "linux")]
    pub can_pause: bool,
    #[cfg(target_os = "linux")]
    pub can_seek: bool,
}

// ============ Platform-specific Handle ============

/// Handle to control media controls from the application
#[derive(Debug, Clone)]
pub struct MediaHandle {
    #[cfg(target_os = "linux")]
    inner: linux::LinuxMediaHandle,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    inner: souvlaki_impl::SouvlakiMediaHandle,
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    _phantom: (),
}

impl MediaHandle {
    #[cfg(target_os = "linux")]
    pub fn seeked(&self, position_us: i64) {
        self.inner.seeked(position_us);
    }

    /// Update media controls state
    pub fn update(&self, state: MediaState) {
        #[cfg(target_os = "linux")]
        self.inner.update(state);
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        self.inner.update(state);
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        let _ = state; // Suppress unused warning
    }
}

// ============ Platform-specific Initialization ============

/// Start media controls service (Linux - MPRIS)
#[cfg(target_os = "linux")]
pub fn start_media_controls_with(
    _window_handle: Option<usize>,
    spawn_worker: crate::runtime::WorkerSpawner,
) -> (MediaHandle, mpsc::UnboundedReceiver<MediaCommand>) {
    let (inner, rx) = linux::start(spawn_worker);
    (MediaHandle { inner }, rx)
}

/// Start media controls service (Windows/macOS - souvlaki)
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn start_media_controls_with(
    window_handle: Option<usize>,
    _spawn_worker: crate::runtime::WorkerSpawner,
) -> (MediaHandle, mpsc::UnboundedReceiver<MediaCommand>) {
    let (inner, rx) = souvlaki_impl::start(window_handle);
    (MediaHandle { inner }, rx)
}

/// Start media controls service (no-op on unsupported platforms)
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub fn start_media_controls_with(
    _window_handle: Option<usize>,
    _spawn_worker: crate::runtime::WorkerSpawner,
) -> (MediaHandle, mpsc::UnboundedReceiver<MediaCommand>) {
    let (_tx, rx) = mpsc::unbounded_channel();
    (MediaHandle { _phantom: () }, rx)
}

/// Check if media controls are available on this platform
pub fn is_available() -> bool {
    cfg!(any(
        target_os = "linux",
        target_os = "windows",
        target_os = "macos"
    ))
}

#[cfg(test)]
mod tests {
    use super::MediaMetadata;

    #[test]
    fn artwork_uses_platform_paths_without_double_encoding() {
        let mut metadata = MediaMetadata::default();
        assert_eq!(metadata.art_url(), None);
        let remote = "https://example.invalid/art%20work.jpg?size=64";
        metadata.cover_source = Some(remote.into());
        assert_eq!(metadata.art_url().as_deref(), Some(remote));

        let path = std::env::temp_dir().join("封面 #50%.jpg");
        let uri = url::Url::from_file_path(&path).unwrap().to_string();
        #[cfg(target_os = "windows")]
        let expected = format!("file://{}", path.display());
        #[cfg(not(target_os = "windows"))]
        let expected = uri.clone();
        for source in [path.to_string_lossy().into_owned(), uri] {
            metadata.cover_source = Some(source);
            assert_eq!(metadata.art_url().as_deref(), Some(expected.as_str()));
        }
    }
}
