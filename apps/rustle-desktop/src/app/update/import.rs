// src/app/update/import.rs
//! Import message handlers

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use iced::Task;

use crate::app::helpers::{
    load_playlists, load_songs, load_watched_folders, sync_playlist_from_import,
};
use crate::app::message::Message;
use crate::app::state::App;
use crate::database::{Database, NewPlaylist, NewSong, NewWatchedFolder};
use crate::features::import::{
    CoverCache, FolderWatcher, ScanConfig, ScanHandle, ScanProgress, ScanResult, ScanState,
    WatchEvent, is_audio_file, progress_channel, scan_and_import, scan_audio_file,
    spawn_debounced_processor, watch_channel,
};
use crate::i18n::Key;
use crate::ui::components::ImportingPlaylist;

pub(super) fn build_new_song(path: &Path, scan_result: ScanResult) -> NewSong {
    let cover_path = scan_result
        .cover_path
        .as_ref()
        .map(|cover| cover.to_string_lossy().to_string());

    NewSong {
        file_path: path.to_string_lossy().to_string(),
        title: scan_result.metadata.title,
        artist: scan_result.metadata.artist,
        album: scan_result.metadata.album,
        duration_secs: scan_result.metadata.duration_secs,
        track_number: scan_result.metadata.track_number,
        year: scan_result.metadata.year,
        genre: scan_result.metadata.genre,
        cover_path,
        file_hash: scan_result.file_hash,
        file_size: scan_result.file_size as i64,
        format: Some(scan_result.metadata.format),
        normalization_gain: scan_result.normalization_gain,
    }
}

async fn sync_watched_file(
    db: Arc<Database>,
    cache: Arc<CoverCache>,
    playlist_id: i64,
    path: PathBuf,
) -> Result<Option<i64>> {
    if !path.exists() || !is_audio_file(&path) {
        return Ok(None);
    }

    let scan_path = path.clone();
    let scan_result = tokio::task::spawn_blocking(move || {
        scan_audio_file(&scan_path, &ScanConfig::default(), Some(cache.as_ref()))
    })
    .await
    .context("Failed to join file scan task")??;

    let song_id = db
        .upsert_local_song(build_new_song(&path, scan_result))
        .await?;
    db.add_song_to_playlist(playlist_id, song_id).await?;
    db.touch_watched_folder_scan(playlist_id).await?;
    Ok(Some(playlist_id))
}

async fn delete_watched_file(
    db: Arc<Database>,
    playlist_id: Option<i64>,
    path: PathBuf,
) -> Result<Option<i64>> {
    db.mark_song_missing_by_path(&path.to_string_lossy())
        .await?;
    if let Some(playlist_id) = playlist_id {
        db.touch_watched_folder_scan(playlist_id).await?;
    }
    Ok(playlist_id)
}

async fn rename_watched_file(
    db: Arc<Database>,
    cache: Arc<CoverCache>,
    old_playlist_id: Option<i64>,
    new_playlist_id: Option<i64>,
    old_path: PathBuf,
    new_path: PathBuf,
) -> Result<Option<i64>> {
    let old_path_str = old_path.to_string_lossy().to_string();
    let new_path_str = new_path.to_string_lossy().to_string();

    match (old_playlist_id, new_playlist_id) {
        (Some(old_id), Some(new_id)) if old_id == new_id => {
            db.update_song_path(&old_path_str, &new_path_str).await?;
            db.touch_watched_folder_scan(old_id).await?;
            Ok(Some(old_id))
        }
        (Some(old_id), Some(new_id)) => {
            if !db
                .move_watched_song(&old_path_str, &new_path_str, old_id, new_id)
                .await?
            {
                sync_watched_file(db.clone(), cache, new_id, new_path).await?;
            }
            Ok(Some(new_id))
        }
        (Some(old_id), None) => {
            db.mark_song_missing_by_path(&old_path_str).await?;
            db.touch_watched_folder_scan(old_id).await?;
            Ok(Some(old_id))
        }
        (None, Some(new_id)) => sync_watched_file(db, cache, new_id, new_path).await,
        (None, None) => Ok(None),
    }
}

impl App {
    /// Handle import-related messages
    pub fn handle_import(&mut self, message: &Message) -> Option<Task<Message>> {
        let locale = self.core.locale;
        match message {
            Message::FolderSelected(path) => {
                self.ui.dialogs.import_open = false;
                if let Some(path) = path {
                    return Some(Task::done(Message::StartScan(path.clone())));
                }
                Some(Task::none())
            }

            Message::StartScan(path) => Some(self.start_scan(path.clone())),

            Message::ImportPlaylistPrepared(result) => match result {
                Ok((path, playlist_id)) => {
                    if let Some(playlist) = &mut self.ui.importing_playlist
                        && !playlist.attach_prepared(*playlist_id)
                    {
                        return Some(self.discard_importing_playlist());
                    }
                    Some(self.begin_scan(path.clone(), *playlist_id))
                }
                Err(error) => {
                    self.ui.importing_playlist = None;
                    Some(Self::toast_error(
                        locale.import_playlist_failed(locale.error_summary(error)),
                    ))
                }
            },

            Message::CancelScan => {
                if let Some(playlist) = &mut self.ui.importing_playlist
                    && !playlist.completed
                {
                    // Creation is asynchronous too: retain cancellation until
                    // its provisional database ID arrives for cleanup.
                    playlist.begin_cancelling(locale);
                }
                if let Some(handle) = &self.library.scan_handle {
                    handle.cancel();
                }
                Some(Task::none())
            }

            Message::ScanProgressUpdate(progress) => {
                Some(self.process_scan_progress(progress.clone()))
            }

            Message::ImportedPlaylistCreated(result) => match result {
                Ok(playlist_id) => {
                    if let Some(playlist) = &mut self.ui.importing_playlist {
                        playlist.playlist_id = Some(*playlist_id);
                        playlist.finalized = true;
                    }

                    let toast = self
                        .ui
                        .importing_playlist
                        .as_ref()
                        .map(|playlist| {
                            let status = playlist
                                .status_text
                                .clone()
                                .unwrap_or_else(|| locale.get(Key::ImportComplete).to_string());
                            if playlist.errors > 0 || playlist.skipped > 0 {
                                Self::toast_warning(status)
                            } else {
                                Self::toast_success(status)
                            }
                        })
                        .unwrap_or_else(Task::none);

                    if let Some(db) = &self.core.db {
                        let db_for_playlists = db.clone();
                        let db_for_watched = db.clone();
                        return Some(Task::batch([
                            toast,
                            Task::perform(load_playlists(db_for_playlists), std::convert::identity),
                            Task::perform(
                                load_watched_folders(db_for_watched),
                                std::convert::identity,
                            ),
                        ]));
                    }
                    Some(Task::none())
                }
                Err(err) => Some(Task::batch([
                    self.discard_importing_playlist(),
                    Self::toast_error(locale.library_failed(locale.error_summary(err))),
                ])),
            },

            Message::WatchedFoldersLoaded(folders) => {
                self.library.watched_folders = folders.clone();
                Some(self.sync_folder_watcher())
            }

            Message::WatcherEvent(event) => Some(self.handle_watcher_event(event.clone())),

            Message::WatchedFileMoved(old_path, new_path, old_id, new_id) => {
                self.update_renamed_paths_in_memory(old_path, new_path);
                let affected = match self.ui.current_route {
                    crate::app::Route::Playlist(id)
                        if Some(id) == *old_id || Some(id) == *new_id =>
                    {
                        Some(id)
                    }
                    _ => None,
                };
                Some(Task::done(Message::WatchedFolderSyncCompleted(affected)))
            }
            Message::WatchedFolderSyncCompleted(playlist_id) => {
                if let Some(db) = &self.core.db {
                    let db_for_songs = db.clone();
                    let mut tasks = vec![Task::perform(
                        load_songs(db_for_songs),
                        std::convert::identity,
                    )];

                    if let Some(playlist_id) = playlist_id
                        && self
                            .ui
                            .playlist_page
                            .current
                            .as_ref()
                            .map(|playlist| playlist.id)
                            == Some(*playlist_id)
                    {
                        tasks.push(self.reload_local_playlist(*playlist_id));
                    }

                    return Some(Task::batch(tasks));
                }
                Some(Task::none())
            }

            Message::CoverCacheReady(cache) => {
                tracing::info!("Cover cache initialized");
                self.core.cover_cache = Some(cache.clone());
                Some(self.sync_folder_watcher())
            }

            _ => None,
        }
    }

    /// Remove the provisional playlist on cancellation, empty input or failure.
    fn discard_importing_playlist(&mut self) -> Task<Message> {
        let id = self
            .ui
            .importing_playlist
            .take()
            .and_then(|playlist| playlist.playlist_id);
        if let (Some(db), Some(id)) = (&self.core.db, id) {
            self.library.playlists.retain(|playlist| playlist.id != id);
            let db = db.clone();
            return Task::perform(
                async move {
                    if let Err(error) = db.delete_playlist(id).await {
                        tracing::warn!(%error, id, "Failed to remove provisional import playlist");
                    }
                },
                |_| Message::Noop,
            );
        }
        Task::none()
    }

    /// Start a folder scan for importing music
    fn start_scan(&mut self, path: PathBuf) -> Task<Message> {
        let locale = self.core.locale;
        if self.ui.importing_playlist.is_some() {
            return Self::toast_warning(locale.get(Key::WaitForImport).to_string());
        }
        if self.core.cover_cache.is_none() {
            return Self::toast_warning(locale.get(Key::LibraryStarting).to_string());
        }
        if let Some(db) = &self.core.db {
            let root_path = path.canonicalize().unwrap_or(path);
            let folder_name = root_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(locale.get(Key::ImportedPlaylist))
                .to_string();
            self.ui.importing_playlist = Some(ImportingPlaylist::new(
                folder_name.clone(),
                root_path.clone(),
            ));

            let db = db.clone();
            let playlist_name = folder_name;
            return Task::perform(
                async move {
                    db.create_playlist(NewPlaylist {
                        name: playlist_name,
                        description: None,
                        cover_path: None,
                        is_smart: false,
                    })
                    .await
                    .map(|playlist_id| (root_path, playlist_id))
                    .map_err(crate::error::AppError::from)
                },
                Message::ImportPlaylistPrepared,
            );
        }
        Task::none()
    }

    fn begin_scan(&mut self, path: PathBuf, _playlist_id: i64) -> Task<Message> {
        if let (Some(db), Some(cache)) = (&self.core.db, &self.core.cover_cache) {
            let root_path = path.canonicalize().unwrap_or(path);
            let db = db.clone();
            let cache = cache.clone();
            let state = Arc::new(ScanState::new());
            let handle = ScanHandle::new(state.clone());

            self.library.scan_state = Some(state.clone());
            self.library.scan_handle = Some(handle);

            let (tx, mut rx) = progress_channel();
            let config = ScanConfig::default();
            let progress_tx = tx.clone();

            tokio::spawn(async move {
                if let Err(e) = scan_and_import(db, root_path, config, cache, state, tx).await {
                    tracing::error!("Scan error: {}", e);
                    let reason = if e
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
                    {
                        Key::FolderDenied
                    } else {
                        Key::ScanFailed
                    };
                    let _ = progress_tx.send(ScanProgress::Error(reason));
                }
            });

            return Task::run(
                async_stream::stream! {
                    while let Some(progress) = rx.recv().await {
                        yield progress;
                    }
                },
                Message::ScanProgressUpdate,
            );
        }
        Task::none()
    }

    fn matching_watched_playlist(&self, path: &Path) -> Option<i64> {
        self.library
            .watched_folders
            .iter()
            .filter(|folder| folder.enabled)
            .filter_map(|folder| {
                let playlist_id = folder.playlist_id?;
                let root = Path::new(&folder.path);
                if path.starts_with(root) {
                    Some((folder.path.len(), playlist_id))
                } else {
                    None
                }
            })
            .max_by_key(|(path_len, _)| *path_len)
            .map(|(_, playlist_id)| playlist_id)
    }

    fn start_folder_watcher_service(&mut self) -> Result<Task<Message>> {
        let (raw_tx, raw_rx) = watch_channel();
        let (debounced_tx, mut debounced_rx) = watch_channel();

        tokio::spawn(async move {
            spawn_debounced_processor(raw_rx, 750, debounced_tx).await;
        });

        self.library.folder_watcher = Some(FolderWatcher::new(raw_tx)?);

        Ok(Task::run(
            async_stream::stream! {
                while let Some(event) = debounced_rx.recv().await {
                    yield event;
                }
            },
            Message::WatcherEvent,
        ))
    }

    fn sync_folder_watcher(&mut self) -> Task<Message> {
        let locale = self.core.locale;
        if self.core.db.is_none() || self.core.cover_cache.is_none() {
            return Task::none();
        }

        let desired_paths: HashSet<PathBuf> = self
            .library
            .watched_folders
            .iter()
            .filter(|folder| folder.enabled)
            .filter_map(|folder| {
                let path = PathBuf::from(&folder.path);
                match path.canonicalize() {
                    Ok(path) => Some(path),
                    Err(err) => {
                        tracing::warn!(
                            "Skipping watched folder {} because it is unavailable: {}",
                            folder.path,
                            err
                        );
                        None
                    }
                }
            })
            .collect();

        let mut tasks = Vec::new();
        if self.library.folder_watcher.is_none() {
            if desired_paths.is_empty() {
                return Task::none();
            }

            match self.start_folder_watcher_service() {
                Ok(task) => tasks.push(task),
                Err(err) => {
                    tracing::error!("Failed to start folder watcher service: {}", err);
                    return Self::toast_warning(locale.get(Key::WatcherFailed).to_string());
                }
            }
        }

        if let Some(watcher) = &mut self.library.folder_watcher {
            let current_paths: HashSet<PathBuf> = watcher.watched_paths().into_iter().collect();

            for path in desired_paths.difference(&current_paths) {
                if let Err(err) = watcher.watch(path) {
                    tracing::error!("Failed to watch folder {}: {}", path.display(), err);
                }
            }

            for path in current_paths.difference(&desired_paths) {
                if let Err(err) = watcher.unwatch(path) {
                    tracing::error!("Failed to unwatch folder {}: {}", path.display(), err);
                }
            }
        }

        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    fn handle_watcher_event(&mut self, event: WatchEvent) -> Task<Message> {
        let locale = self.core.locale;
        let Some(db) = self.core.db.clone() else {
            return Task::none();
        };

        match event {
            WatchEvent::FileCreated(path) | WatchEvent::FileModified(path) => {
                let Some(playlist_id) = self.matching_watched_playlist(&path) else {
                    return Task::none();
                };
                let Some(cache) = self.core.cover_cache.clone() else {
                    return Task::none();
                };

                Task::perform(
                    async move {
                        match sync_watched_file(db, cache, playlist_id, path).await {
                            Ok(playlist_id) => playlist_id,
                            Err(err) => {
                                tracing::error!("Failed to sync watched file: {}", err);
                                None
                            }
                        }
                    },
                    Message::WatchedFolderSyncCompleted,
                )
            }
            WatchEvent::FileDeleted(path) => {
                let playlist_id = self.matching_watched_playlist(&path);
                Task::perform(
                    async move {
                        match delete_watched_file(db, playlist_id, path).await {
                            Ok(playlist_id) => playlist_id,
                            Err(err) => {
                                tracing::error!("Failed to remove deleted watched file: {}", err);
                                None
                            }
                        }
                    },
                    Message::WatchedFolderSyncCompleted,
                )
            }
            WatchEvent::FileRenamed(old_path, new_path) => {
                let old_playlist_id = self.matching_watched_playlist(&old_path);
                let new_playlist_id = self.matching_watched_playlist(&new_path);
                if old_playlist_id.is_none() && new_playlist_id.is_none() {
                    return Task::none();
                }

                let Some(cache) = self.core.cover_cache.clone() else {
                    return Task::none();
                };

                Task::perform(
                    async move {
                        match rename_watched_file(
                            db,
                            cache,
                            old_playlist_id,
                            new_playlist_id,
                            old_path.clone(),
                            new_path.clone(),
                        )
                        .await
                        {
                            Ok(_) => Message::WatchedFileMoved(
                                old_path,
                                new_path,
                                old_playlist_id,
                                new_playlist_id,
                            ),
                            Err(error) => {
                                tracing::error!(%error,"Watched rename failed");
                                Message::ShowErrorToast(locale.get(Key::StorageError).into())
                            }
                        }
                    },
                    |message| message,
                )
            }
            WatchEvent::Error(err) => {
                tracing::warn!(%err, "Library watcher interrupted");
                Self::toast_warning(locale.get(Key::WatchInterrupted))
            }
        }
    }

    fn update_renamed_paths_in_memory(&mut self, old_path: &Path, new_path: &Path) {
        let old_path_str = old_path.to_string_lossy().to_string();
        let new_path_str = new_path.to_string_lossy().to_string();

        if let Some(song) = &mut self.playback.current_song
            && song.file_path == old_path_str
        {
            song.file_path = new_path_str.clone();
        }

        for song in std::sync::Arc::make_mut(&mut self.library.db_songs)
            .iter_mut()
            .chain(std::sync::Arc::make_mut(&mut self.library.page_songs))
        {
            if song.file_path == old_path_str {
                song.file_path = new_path_str.clone();
            }
        }

        for song in self.playback.queue.iter_mut() {
            if song.file_path == old_path_str {
                song.file_path = new_path_str.clone();
            }
        }
    }

    /// Process scan progress updates
    fn process_scan_progress(&mut self, progress: ScanProgress) -> Task<Message> {
        let locale = self.core.locale;
        match &progress {
            ScanProgress::Started { total_files } => {
                tracing::info!("Scan started: {} files", total_files);
                if let Some(playlist) = &mut self.ui.importing_playlist {
                    playlist.total = *total_files;
                    playlist.set_status(locale.get(Key::Scanning));
                }
            }
            ScanProgress::Processing {
                current,
                total,
                file_name,
            } => {
                if let Some(playlist) = &mut self.ui.importing_playlist {
                    playlist.update_progress(*current, *total);
                    playlist.set_status(locale.processing(file_name));
                }
            }
            ScanProgress::Imported {
                current,
                total,
                title,
                artist,
                cover_path,
            } => {
                tracing::debug!("Imported ({}/{}): {} - {}", current, total, artist, title);
                if let Some(playlist) = &mut self.ui.importing_playlist {
                    playlist.update_progress(*current, *total);
                    playlist.set_status(format!("{}/{}", current, total));
                    if let Some(cover) = cover_path {
                        playlist.set_cover(cover.clone());
                    }
                }
            }
            ScanProgress::Skipped {
                current,
                total,
                file_name,
                reason,
            } => {
                if let Some(playlist) = &mut self.ui.importing_playlist {
                    playlist.update_progress(*current, *total);
                    let explanation = reason.localized(locale);
                    playlist.record_skip(locale, file_name, &explanation);
                    if matches!(
                        reason,
                        crate::features::import::SkipReason::DatabaseError(_)
                    ) {
                        playlist.record_error();
                    }
                    playlist.set_status(locale.skipped(file_name, explanation));
                }
                tracing::debug!(?reason, "Skipped file {}", file_name);
            }
            ScanProgress::Error(reason) => {
                self.library.scan_state = None;
                self.library.scan_handle = None;
                return Task::batch([
                    self.discard_importing_playlist(),
                    Self::toast_error(locale.get(*reason)),
                ]);
            }
            ScanProgress::Completed {
                imported,
                skipped,
                errors,
                duration_secs,
            } => {
                tracing::info!(
                    "Scan completed: {} imported, {} skipped, {} errors in {:.2}s",
                    imported,
                    skipped,
                    errors,
                    duration_secs
                );

                let scanned_paths = self
                    .library
                    .scan_state
                    .as_ref()
                    .and_then(|state| state.get_scanned_paths())
                    .unwrap_or_default();

                self.library.scan_state = None;
                self.library.scan_handle = None;

                let is_success = *imported > 0;
                let total_processed = *imported + *skipped + *errors;
                let toast_task = if total_processed == 0 {
                    Self::toast_error(locale.get(Key::NoAudio).to_string())
                } else if *errors == 0 && *skipped == 0 {
                    Self::toast_success(locale.imported(imported))
                } else if *errors == 0 {
                    Self::toast_warning(locale.import_skips(imported, skipped))
                } else {
                    Self::toast_warning(locale.import_errors(imported, skipped, errors))
                };

                if let Some(playlist) = &mut self.ui.importing_playlist
                    && total_processed > 0
                {
                    playlist.complete(locale, *imported, *skipped, *errors);
                }

                if is_success
                    && let (Some(db), Some(playlist)) = (&self.core.db, &self.ui.importing_playlist)
                {
                    let db_for_library = db.clone();
                    let db_for_songs = db.clone();
                    let name = playlist.name.clone();
                    let cover_path = playlist.cover_path.clone();
                    let root_path = playlist.root_path.clone();
                    let playlist_id = playlist.playlist_id;

                    let tasks = vec![
                        Task::perform(
                            async move {
                                let create_result = async {
                                    let watched_path =
                                        root_path.canonicalize().unwrap_or(root_path);
                                    let watched_path_str =
                                        watched_path.to_string_lossy().to_string();
                                    let playlist_id = playlist_id.ok_or_else(|| {
                                        anyhow::anyhow!("Missing import playlist ID")
                                    })?;
                                    sync_playlist_from_import(
                                        db_for_library.clone(),
                                        playlist_id,
                                        name,
                                        cover_path,
                                        scanned_paths,
                                    )
                                    .await?;
                                    db_for_library
                                        .upsert_watched_folder(NewWatchedFolder {
                                            path: watched_path_str,
                                            playlist_id: Some(playlist_id),
                                            enabled: true,
                                        })
                                        .await?;
                                    crate::database::StorageResult::Ok(playlist_id)
                                }
                                .await;

                                create_result.map_err(crate::error::AppError::from)
                            },
                            Message::ImportedPlaylistCreated,
                        ),
                        Task::perform(load_songs(db_for_songs), std::convert::identity),
                    ];

                    return Task::batch(tasks);
                }

                return Task::batch([self.discard_importing_playlist(), toast_task]);
            }
            ScanProgress::Cancelled => {
                tracing::info!("Scan cancelled");
                self.library.scan_state = None;
                self.library.scan_handle = None;
                return Task::batch([
                    self.discard_importing_playlist(),
                    Self::toast_info(locale.get(Key::ImportCancelled).to_string()),
                ]);
            }
        }

        self.library.scan_progress = Some(progress);
        Task::none()
    }
}
