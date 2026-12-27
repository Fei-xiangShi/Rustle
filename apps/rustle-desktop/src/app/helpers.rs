//! Async helper functions for database operations

mod local_covers;
use local_covers::restore_playlist_cover;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use futures_util::future::BoxFuture;
use iced::Task;

use crate::app::Message;
use crate::application::tray::{TrayLabels, TrayPresentation, TrayState};
use crate::audio::chain::AudioProcessingChain;
use crate::database::Database;
use crate::features::PlayMode;
use crate::features::import::{CoverCache, default_cache_dir};
use crate::platform::media_controls::{MediaCommand, MediaHandle, start_media_controls};
use crate::platform::tray::TrayHandle;
use crate::ui::pages;

/// Initialize audio system
pub fn init_audio(
    settings: &crate::features::Settings,
) -> (
    Option<crate::audio::AudioThreadHandle>,
    Option<crate::audio::AudioHandle>,
    AudioProcessingChain,
    Task<Message>,
) {
    // Create shared audio processing chain
    let audio_chain = AudioProcessingChain::new();

    // Apply settings to the chain
    audio_chain.set_normalization(settings.playback.volume_normalization);
    audio_chain.set_automix(settings.playback.automix_enabled);
    audio_chain.set_equalizer_enabled(settings.playback.equalizer_enabled);
    audio_chain.set_equalizer_gains(settings.playback.equalizer_values);
    audio_chain.set_preamp(settings.playback.equalizer_preamp);
    audio_chain.set_analysis_decay(settings.playback.spectrum_decay);

    // Spawn audio thread
    let device_name = settings.system.audio_output_device.as_deref();
    match crate::audio::spawn_audio_thread(device_name, audio_chain.clone()) {
        Ok(mut thread_handle) => {
            let handle = thread_handle.handle.clone();
            let event_rx = thread_handle.take_event_rx();
            tracing::info!("Audio thread spawned successfully");

            // Create event listener task
            let listener_task = if let Some(rx) = event_rx {
                Task::run(
                    async_stream::stream! {
                        let mut rx = rx;
                        loop {
                            if let Some(event) = rx.recv().await {
                                yield event;
                            } else {
                                tracing::info!("Audio event channel closed");
                                break;
                            }
                        }
                    },
                    Message::AudioEvent,
                )
            } else {
                Task::none()
            };

            (
                Some(thread_handle),
                Some(handle),
                audio_chain,
                listener_task,
            )
        }
        Err(e) => {
            tracing::error!("Failed to spawn audio thread: {}", e);
            (None, None, audio_chain, Task::none())
        }
    }
}

/// Initialize database connection
pub fn init_database() -> BoxFuture<'static, crate::database::StorageResult<Database>> {
    Box::pin(async move {
        let data_dir = directories::ProjectDirs::from("com", "rustle", "Rustle")
            .map(|dirs| dirs.data_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));

        std::fs::create_dir_all(&data_dir)?;
        let db_path = data_dir.join("rustle.db");

        tracing::info!(
            event = "database_initializing",
            "Initializing database storage"
        );
        Database::new(db_path).await
    })
}

/// Load all songs from database
pub async fn load_songs(db: Arc<Database>) -> Message {
    match db.get_all_songs().await {
        Ok(songs) => Message::SongsLoaded(songs),
        Err(error) => Message::DatabaseError(error.into()),
    }
}

/// Load all playlists from database
pub async fn load_playlists(db: Arc<Database>) -> Message {
    let playlists = match db.get_all_playlists().await {
        Ok(playlists) => playlists,
        Err(error) => return Message::DatabaseError(error.into()),
    };
    let (mut playlists, missing) = match tokio::task::spawn_blocking(move || {
        let missing: Vec<_> = playlists
            .iter()
            .filter(|playlist| {
                !playlist
                    .cover_path
                    .as_deref()
                    .is_some_and(crate::image::is_valid_local_path)
            })
            .map(|playlist| playlist.id)
            .collect();
        (playlists, missing)
    })
    .await
    {
        Ok(result) => result,
        Err(error) => return validation_error(error),
    };
    if missing.is_empty() {
        return Message::PlaylistsLoaded(playlists);
    }
    match db.playlist_cover_candidates(&missing).await {
        Ok(candidates) => {
            let covers = tokio::task::spawn_blocking(move || {
                let mut covers = std::collections::HashMap::new();
                for (id, path) in candidates {
                    let file = std::path::Path::new(&path);
                    if !covers.contains_key(&id) && file.is_absolute() && file.is_file() {
                        covers.insert(id, path);
                    }
                }
                covers
            })
            .await;
            match covers {
                Ok(mut covers) => {
                    for playlist in &mut playlists {
                        if let Some(path) = covers.remove(&playlist.id) {
                            playlist.cover_path = Some(path);
                        }
                    }
                }
                Err(error) => tracing::warn!(%error, "Cover validation stopped"),
            }
        }
        Err(error) => tracing::warn!(%error, "Cannot recover playlist artwork"),
    }
    Message::PlaylistsLoaded(playlists)
}

/// Load download history from database
pub async fn load_download_history(
    db: Arc<Database>,
    storage: crate::features::settings::StorageSettings,
) -> Message {
    let rows = match db.get_all_downloads().await {
        Ok(rows) => rows,
        Err(error) => return Message::DatabaseError(error.into()),
    };
    match tokio::task::spawn_blocking(move || {
        crate::download::DownloadManager::prepare_history(rows, &storage.effective_download_dir())
    })
    .await
    {
        Ok(history) => Message::DownloadsLoaded(history),
        Err(error) => validation_error(error),
    }
}

fn validation_error(error: tokio::task::JoinError) -> Message {
    Message::DatabaseError(crate::error::AppError::new(
        crate::error::ErrorCode::StorageRecoveryFailed,
        format!("Local file validation failed: {error}"),
    ))
}

/// Load all watched local library folders from database.
pub async fn load_watched_folders(db: Arc<Database>) -> Message {
    match db.get_all_watched_folders().await {
        Ok(folders) => Message::WatchedFoldersLoaded(folders),
        Err(error) => Message::DatabaseError(error.into()),
    }
}

/// Validate all songs in database and mark unavailable local files as missing.
pub async fn validate_songs(db: Arc<Database>, queued: bool) -> Message {
    let songs = match db.local_song_states(queued).await {
        Ok(songs) => songs,
        Err(error) => return Message::DatabaseError(error.into()),
    };
    let changes = match tokio::task::spawn_blocking(move || {
        songs
            .into_iter()
            .filter(|song| {
                std::path::Path::new(&song.file_path)
                    .try_exists()
                    .is_ok_and(|exists| exists == song.is_missing)
            })
            .collect::<Vec<_>>()
    })
    .await
    {
        Ok(changes) => changes,
        Err(error) => return validation_error(error),
    };
    match db.flip_changed_availability(&changes).await {
        Ok(count) => Message::SongsValidated(count),
        Err(error) => Message::DatabaseError(error.into()),
    }
}

/// Initialize cover cache
pub async fn init_cover_cache() -> anyhow::Result<CoverCache> {
    let cache_dir = default_cache_dir();
    Ok(CoverCache::new(cache_dir, crate::cache::cache_publisher())?)
}

/// Initialize font system for lyrics text shaping
/// We do it in a background thread
pub async fn init_font_system() -> crate::features::lyrics::engine::SharedFontSystem {
    tokio::task::spawn_blocking(|| {
        tracing::info!("Initializing FontSystem for lyrics...");
        let start = std::time::Instant::now();
        let mut font_system = cosmic_text::FontSystem::new();
        crate::platform::theme::configure_cosmic_font_system(&mut font_system);
        tracing::info!("FontSystem initialized in {:?}", start.elapsed());

        // Warm up font cache with common character sets
        // This pre-loads font fallback information for CJK and Latin characters
        let font_system: crate::features::lyrics::engine::SharedFontSystem =
            std::sync::Arc::new(parking_lot::Mutex::new(font_system));
        warm_up_font_cache(&font_system);

        // Register as the global singleton — all font consumers use this single instance
        crate::features::lyrics::engine::sdf_cache::set_global_font_system(font_system.clone());

        font_system
    })
    .await
    .expect("FontSystem initialization should not panic")
}

/// Warm up font cache with common character sets
/// This pre-loads font fallback information to avoid lag when switching between languages
fn warm_up_font_cache(font_system: &crate::features::lyrics::engine::SharedFontSystem) {
    use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping};

    let start = std::time::Instant::now();

    // Sample text covering common character sets
    let warmup_texts = [
        // Latin (English)
        "The quick brown fox jumps over the lazy dog",
        // CJK (Chinese)
        "你好世界，这是一段中文歌词测试",
        // CJK (Japanese)
        "こんにちは世界、日本語のテスト",
        // CJK (Korean)
        "안녕하세요 세계, 한국어 테스트",
        // Numbers and punctuation
        "0123456789 !@#$%^&*()[]{}",
    ];

    let mut fs = font_system.lock();
    let metrics = Metrics::new(48.0, 48.0 * 1.4);
    let mut buffer = Buffer::new(&mut fs, metrics);
    buffer.set_size(Some(800.0), None);

    let attrs = Attrs::new().family(Family::SansSerif);

    for text in warmup_texts {
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fs, false);
    }

    tracing::info!("Font cache warmed up in {:?}", start.elapsed());
}

/// Get the global tray handle
pub fn get_tray_handle() -> Option<&'static TrayHandle> {
    crate::platform::tray::get_handle()
}

/// Initialize MPRIS/Media Controls
/// Returns the command receiver wrapped in Arc<Mutex>
pub fn init_mpris(
    window_handle: Option<usize>,
) -> anyhow::Result<(
    MediaHandle,
    std::sync::Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<MediaCommand>>>,
)> {
    let (handle, rx) = start_media_controls(window_handle);

    tracing::info!("Media controls service started");
    Ok((handle, std::sync::Arc::new(tokio::sync::Mutex::new(rx))))
}

/// Global MPRIS handle for updates
static MPRIS_HANDLE: OnceLock<MediaHandle> = OnceLock::new();

/// Set the global MPRIS handle
pub fn set_mpris_handle(handle: MediaHandle) {
    MPRIS_HANDLE.set(handle).ok();
}

/// Update tray state with full info including favorite status
pub fn update_tray_state_with_favorite(
    is_playing: bool,
    title: Option<String>,
    artist: Option<String>,
    play_mode: PlayMode,
    ncm_song_id: Option<u64>,
    is_favorited: bool,
    language: crate::i18n::Language,
) {
    if let Some(handle) = get_tray_handle() {
        let state = TrayState {
            is_playing,
            title,
            artist,
            play_mode,
            ncm_song_id,
            is_favorited,
        };
        handle.update(TrayPresentation::new(&state, tray_labels(language)));
    }
}

pub fn tray_labels(language: crate::i18n::Language) -> TrayLabels {
    use crate::i18n::{Key, t};

    TrayLabels {
        play: t(language, Key::TrayPlay),
        pause: t(language, Key::TrayPause),
        previous: t(language, Key::TrayPrevious),
        next: t(language, Key::TrayNext),
        favorite: t(language, Key::TrayFavorite),
        unfavorite: t(language, Key::TrayUnfavorite),
        play_mode: t(language, Key::TrayPlayMode),
        sequential: t(language, Key::TraySequential),
        loop_all: t(language, Key::TrayLoopAll),
        loop_one: t(language, Key::TrayLoopOne),
        shuffle: t(language, Key::TrayShuffle),
        toggle_window: t(language, Key::TrayToggleWindow),
        quit: t(language, Key::TrayQuit),
        not_playing: t(language, Key::TrayNotPlaying),
    }
}

/// Open folder dialog
pub async fn open_folder_dialog(title: &'static str) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .pick_folder()
        .await
        .map(|handle| handle.path().to_path_buf())
}

/// Sync an existing local-library playlist to the latest import scan.
pub async fn sync_playlist_from_import(
    db: Arc<Database>,
    playlist_id: i64,
    name: String,
    cover_path: Option<String>,
    scanned_paths: Vec<std::path::PathBuf>,
) -> crate::database::StorageResult<i64> {
    db.update_playlist_full(playlist_id, &name, None, cover_path.as_deref())
        .await?;

    for path in scanned_paths {
        let path_str = path.to_string_lossy().to_string();
        if let Some(song) = db.get_song_by_path(&path_str).await? {
            db.add_song_to_playlist(playlist_id, song.id).await?;
        }
    }

    Ok(playlist_id)
}

/// Load playlist view data from database
pub async fn load_playlist_view(
    locale: crate::i18n::Locale,
    db: Arc<Database>,
    playlist_id: i64,
) -> Result<crate::app::PlaylistViewPayload, crate::error::AppError> {
    let mut playlist = db.get_playlist(playlist_id).await?.ok_or_else(|| {
        crate::error::AppError::new(
            crate::error::ErrorCode::StorageNotFound,
            "Playlist not found",
        )
    })?;
    let watched_folder = db.get_watched_folder_by_playlist(playlist_id).await?;
    let songs = db.get_playlist_songs_with_date(playlist_id).await?;

    restore_playlist_cover(&mut playlist, songs.iter().map(|row| &row.song));

    let mut images = Vec::new();
    if let (Ok(id), Some(path)) = (u64::try_from(playlist.id), playlist.cover_path.as_deref())
        && crate::image::is_valid_local_path(path)
    {
        images.push((
            crate::image::ImageKind::LocalPlaylistCover,
            id,
            PathBuf::from(path),
        ));
    }
    // Convert to view models
    let song_views: Vec<pages::PlaylistSongView> = songs
        .iter()
        .enumerate()
        .map(|(i, song)| {
            let meta = crate::metadata::SongMetadata::from(&song.song);
            let added_date = Some(song.added_at);
            pages::PlaylistSongView::new(crate::ui::components::playlist_view::SongItemData {
                id: song.song.id,
                cover_key: crate::image::song_cover_key_for_source(
                    song.song.id,
                    &song.song.file_path,
                ),
                cover_url: if crate::image::ncm_song_id(song.song.id, &song.song.file_path)
                    .is_some()
                {
                    song.song
                        .cover_path
                        .as_deref()
                        .filter(|p| crate::image::is_remote_url(p))
                        .map(str::to_owned)
                } else {
                    Some(song.song.file_path.clone())
                },
                index: i + 1,
                title: meta.title.clone(),
                artist: meta.artist.clone(),
                album: meta.album.clone(),
                duration: meta.duration_display(),
                added_date,
                source: crate::utils::compute_source(
                    &song.song.file_path,
                    song.song.id,
                    None,
                    None,
                ),
            })
        })
        .collect();

    // Calculate total duration
    let total_secs: u64 = songs.iter().map(|s| s.song.duration_secs as u64).sum();
    let total_duration = crate::ui::pages::playlist::DetailSummary::Minutes(total_secs / 60);

    let palette = None;

    let view = pages::PlaylistView {
        kind: pages::playlist::DetailPageKind::Playlist,
        id: playlist.id,
        name: playlist.name,
        description: playlist.description,
        profile_stats: None,
        artist_tab: pages::playlist::ArtistPageTab::TopSongs,
        artist_albums: Vec::new(),
        user_playlists: Vec::new(),
        cover_path: playlist.cover_path,
        owner: locale.get(crate::i18n::Key::Local).to_string(),
        owner_artist_id: None,
        owner_avatar_path: None,
        creator_id: 0,
        song_count: songs.len() as u32,
        total_duration,
        like_count: String::new(),
        songs: song_views,
        palette,
        is_local: true,
        is_subscribed: false,
        watched_folder_path: watched_folder.as_ref().map(|folder| folder.path.clone()),
        watch_enabled: watched_folder
            .as_ref()
            .map(|folder| folder.enabled)
            .unwrap_or(false),
    };

    Ok(crate::app::PlaylistViewPayload { view, images })
}

// ============ Personal FM Mode Helpers ============

use crate::app::state::App;

impl App {
    /// The visible mode belongs to the confirmed playback, never navigation.
    pub fn is_fm_mode(&self) -> bool {
        self.playback.machine.origin().is_fm()
    }

    /// Check if more FM songs should be fetched
    /// Returns true if queue_index is within 3 songs of the end
    pub fn should_fetch_more_fm(&self) -> bool {
        if !self.is_fm_mode() {
            return false;
        }
        let queue_len = self.playback.queue.len();
        let current_idx = self.playback.current_index.unwrap_or(0);
        queue_len.saturating_sub(current_idx) <= 3
    }

    pub fn fetch_more_fm_songs(&mut self) -> Task<Message> {
        self.request_fm_refill(false)
    }

    pub fn fetch_more_fm_songs_and_play(&mut self) -> Task<Message> {
        self.request_fm_refill(true)
    }

    fn request_fm_refill(&mut self, play: bool) -> Task<Message> {
        let Some(client) = self.core.ncm_client.clone() else {
            return Task::none();
        };
        let Some((id, _)) = self.playback.machine.begin_fm_refill(play) else {
            return Task::none();
        };
        Task::perform(
            async move {
                client
                    .personal_fm_tracks()
                    .await
                    .map_err(crate::error::AppError::from)
            },
            move |result| Message::FmRefillLoaded(id, result),
        )
    }
}
