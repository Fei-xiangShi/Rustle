//! Context menu and song info/edit dialog handlers

use iced::Task;

use super::super::App;
use crate::app::state::SongEditDialogState;
use crate::app::{ContextMenuAction, Message};
use crate::database::DbSong;
use crate::i18n::Key;
use crate::ui::overlay::{ModalKind, OverlayKind};

impl App {
    pub fn handle_context_menu(&mut self, message: &Message) -> Option<Task<Message>> {
        let locale = self.core.locale;
        match message {
            Message::RightClickSong(song_id) => {
                let pos = self.core.mouse_position;
                let song = self.find_song_anywhere(*song_id);
                let (source, is_liked) = song
                    .as_ref()
                    .map(|s| {
                        let src = crate::utils::compute_source(
                            &s.file_path,
                            s.id,
                            Some(&s.artist),
                            Some(&s.title),
                        );
                        let liked = if s.id < 0 {
                            self.core
                                .user_info
                                .as_ref()
                                .map(|u| u.like_songs.contains(&((-s.id) as u64)))
                                .unwrap_or(false)
                        } else {
                            false
                        };
                        (src, liked)
                    })
                    .unwrap_or((crate::utils::Source::Online, false));
                self.ui.context_menu = Some(crate::app::state::ContextMenuState {
                    song_id: *song_id,
                    x: pos.x,
                    y: pos.y,
                    source,
                    is_liked,
                });
                Some(Task::none())
            }
            Message::CloseContextMenu => {
                self.ui.context_menu = None;
                Some(Task::none())
            }
            Message::ContextMenuAction(action, song_id) => {
                self.ui.context_menu = None;
                self.dispatch_menu_action(*action, *song_id)
            }
            // ── Song Info / Edit ──
            Message::EditSongTags(song_id) => Some(self.open_song_edit_dialog(*song_id)),
            Message::OpenSongEditDialog(data) => {
                let (s, meta, cover) = data.as_ref();
                let edit_state = SongEditDialogState {
                    saving: false,
                    song_id: s.id,
                    title: meta.title.clone(),
                    artist: meta.artist.clone(),
                    album: meta.album.clone(),
                    track_number: meta
                        .track_number
                        .map(|number| number.to_string())
                        .unwrap_or_default(),
                    year: meta
                        .year
                        .map(|number| number.to_string())
                        .unwrap_or_default(),
                    genre: meta.genre.clone().unwrap_or_default(),
                    cover_path: None,
                    cover_handle: cover.clone(),
                };
                use crate::ui::overlay::{ModalConfig, ModalKind, OverlayEntry, OverlayKind};
                self.ui
                    .overlay_stack
                    .push(OverlayEntry::new(OverlayKind::Modal(
                        ModalKind::SongEdit(edit_state),
                        ModalConfig::default().width(600.0),
                    )));
                Some(Task::none())
            }
            Message::SongEditFieldChanged {
                song_id,
                field,
                value,
            } => {
                if let Some(entry) = self.ui.overlay_stack.last_mut()
                    && let OverlayKind::Modal(ModalKind::SongEdit(edit), _) = &mut entry.kind
                    && edit.song_id == *song_id
                    && !edit.saving
                {
                    match field.as_str() {
                        "title" => edit.title = value.clone(),
                        "artist" => edit.artist = value.clone(),
                        "album" => edit.album = value.clone(),
                        "track_number" => edit.track_number = value.clone(),
                        "year" => edit.year = value.clone(),
                        "genre" => edit.genre = value.clone(),
                        _ => {}
                    }
                }
                Some(Task::none())
            }
            Message::SaveSongEdits(song_id) => self.save_song_edits(*song_id),
            Message::PickSongEditCover(song_id) => {
                let sid = *song_id;
                Some(Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    move |path| match path {
                        Some(p) => Message::SongEditCoverReplaced(sid, p),
                        None => Message::Noop,
                    },
                ))
            }
            Message::SongEditCoverReplaced(song_id, path) => {
                if let Some(entry) = self.ui.overlay_stack.last_mut()
                    && let OverlayKind::Modal(ModalKind::SongEdit(state), _) = &mut entry.kind
                    && state.song_id == *song_id
                {
                    state.cover_path = Some(path.clone());
                }
                Some(Task::none())
            }
            Message::SongEditsSaved(updated) => {
                if let Some(entry) = self.ui.overlay_stack.last()
                    && let OverlayKind::Modal(ModalKind::SongEdit(edit), _) = &entry.kind
                    && edit.song_id == updated.id
                {
                    self.ui.overlay_stack.pop();
                }
                let meta = crate::metadata::SongMetadata::from(updated.as_ref());
                if let Some(task) = self
                    .core
                    .download_manager
                    .completed
                    .iter_mut()
                    .find(|task| task.song_id == updated.id)
                {
                    task.metadata = meta.clone();
                }
                for song in std::sync::Arc::make_mut(&mut self.library.db_songs)
                    .iter_mut()
                    .chain(std::sync::Arc::make_mut(&mut self.library.page_songs))
                    .chain(self.playback.queue.iter_mut())
                    .chain(self.playback.current_song.iter_mut())
                    .filter(|song| song.id == updated.id)
                {
                    meta.merge_into(song);
                }
                let refresh = if let crate::app::Route::Playlist(id) = self.ui.current_route {
                    self.reload_local_playlist(id)
                } else {
                    Task::none()
                };
                Some(Task::batch([
                    refresh,
                    Self::toast_success(locale.get(Key::SongEditSaved)),
                ]))
            }
            Message::SongEditsFailed { song_id, error } => {
                if let Some(entry) = self.ui.overlay_stack.last_mut()
                    && let OverlayKind::Modal(ModalKind::SongEdit(edit), _) = &mut entry.kind
                    && edit.song_id == *song_id
                {
                    edit.saving = false;
                }
                Some(Self::toast_error(format!(
                    "{}: {}",
                    locale.get(Key::SongEditFailed),
                    locale.error_summary(error)
                )))
            }
            Message::NcmPlaylistRemoveResult(ncm_id, playlist_id, result) => match result {
                Ok(mutation) => {
                    if self.ui.current_route == crate::app::Route::NcmPlaylist(*playlist_id) {
                        if let Ok(song_id) = i64::try_from(*ncm_id) {
                            let song_id = -song_id;
                            if let Some(playlist) = self.ui.playlist_page.current.as_mut() {
                                playlist.songs.retain(|song| song.id != song_id);
                            }
                        }
                        self.ui
                            .home
                            .current_ncm_playlist_songs
                            .retain(|track| track.id != *ncm_id);
                        self.ui.playlist_page.remove_current_online_track(*ncm_id);
                    }
                    tracing::debug!(
                        ncm_song_id = ncm_id,
                        ncm_playlist_id = playlist_id,
                        changed_count = mutation.changed_count,
                        retried_after_code_512 = mutation.retried_after_code_512,
                        "ncm_playlist_track_removed"
                    );
                    Some(Self::toast_success(
                        locale.get(Key::RemovedFromPlaylist).to_string(),
                    ))
                }
                Err(error) => Some(Self::toast_error(
                    locale.delete_failed(locale.error_summary(error)),
                )),
            },
            _ => None,
        }
    }

    fn dispatch_menu_action(
        &mut self,
        action: ContextMenuAction,
        song_id: i64,
    ) -> Option<Task<Message>> {
        let locale = self.core.locale;
        match action {
            ContextMenuAction::PlayNow => Some(self.update(Message::PlaySong(song_id))),
            ContextMenuAction::PlayNext => {
                let preload = self.insert_next_in_queue(song_id);
                Some(Task::batch([
                    Self::toast_success(locale.get(Key::AddedNext).to_string()),
                    preload,
                ]))
            }
            ContextMenuAction::AddToFavorites => {
                // NCM songs use negative id -> positive ncm_id
                let ncm_id = if song_id < 0 { (-song_id) as u64 } else { 0 };
                if ncm_id > 0 {
                    Some(Task::done(Message::ToggleFavorite(ncm_id)))
                } else {
                    Some(Self::toast_info(
                        locale.get(Key::OnlineFavoritesOnly).to_string(),
                    ))
                }
            }
            ContextMenuAction::AddToPlaylist => self.open_playlist_picker(song_id),
            ContextMenuAction::ViewArtist => self.navigate_to_artist(song_id),
            ContextMenuAction::ViewAlbum => self.navigate_to_album(song_id),
            ContextMenuAction::ShowInFolder => Some(self.show_in_folder(song_id)),
            ContextMenuAction::Download => {
                // Enqueue song for download
                Some(Task::done(Message::DownloadSong(song_id)))
            }
            ContextMenuAction::EditSongTags => Some(self.open_song_edit_dialog(song_id)),
            ContextMenuAction::RemoveFromList => self.remove_song_from_list(song_id),
        }
    }

    // ── Helpers ──────────────────────────────────────

    pub(crate) fn current_ncm_track(&self, ncm_id: u64) -> Option<&crate::api::Track> {
        self.ui
            .playlist_page
            .current_online_track(ncm_id)
            .or_else(|| {
                self.ui
                    .search
                    .tracks
                    .iter()
                    .find(|track| track.id == ncm_id)
            })
            .or_else(|| {
                self.ui
                    .home
                    .current_ncm_playlist_songs
                    .iter()
                    .find(|track| track.id == ncm_id)
            })
    }

    fn insert_next_in_queue(&mut self, song_id: i64) -> Task<Message> {
        self.insert_songs_next(&[song_id])
    }
    pub(super) fn insert_songs_next(&mut self, ids: &[i64]) -> Task<Message> {
        let index = self.playback.current_index.map_or(0, |index| index + 1);
        if index > self.playback.queue.len() {
            return Task::none();
        }
        let mut changed = false;
        for &id in ids.iter().rev() {
            if let Some(song) = self.find_song_anywhere(id) {
                if id < 0
                    && let Some(track) = self.current_ncm_track(id.unsigned_abs()).cloned()
                {
                    self.extend_queue_artist_metadata(&[track]);
                }
                self.playback.queue.insert(index, song);
                changed = true;
            }
        }
        if !changed {
            return Task::none();
        }
        self.sync_current_queue_index();
        self.clear_scheduled_transition_state();
        self.persist_queue_snapshot();
        self.clear_shuffle_cache();
        self.cache_shuffle_indices();
        self.refresh_preload_window();
        self.preload_adjacent_tracks_with_ncm()
    }

    fn navigate_to_artist(&mut self, song_id: i64) -> Option<Task<Message>> {
        let locale = self.core.locale;
        // Try NCM artist id first
        let ncm_id = if song_id < 0 {
            Some((-song_id) as u64)
        } else {
            None
        };
        // Search NCM playlist songs for artist info
        if let Some(id) = ncm_id {
            let artist_id = self
                .current_ncm_track(id)
                .and_then(|s| s.primary_artist().map(|artist| artist.id));
            if let Some(aid) = artist_id {
                return Some(Task::done(Message::OpenArtist(aid)));
            }
        }
        // Fallback: search by artist name
        let song = self.find_song_anywhere(song_id);
        if let Some(s) = song
            && !s.artist.is_empty()
        {
            return Some(Task::done(Message::OpenArtistByName(s.artist)));
        }
        Some(Self::toast_info(locale.get(Key::MissingArtist).to_string()))
    }

    fn navigate_to_album(&mut self, song_id: i64) -> Option<Task<Message>> {
        let locale = self.core.locale;
        let ncm_id = if song_id < 0 {
            Some((-song_id) as u64)
        } else {
            None
        };
        if let Some(id) = ncm_id {
            let album_id = self
                .current_ncm_track(id)
                .and_then(|s| (s.album.id != 0).then_some(s.album.id));
            if let Some(aid) = album_id {
                return Some(Task::done(Message::OpenAlbum(aid)));
            }
        }
        Some(Self::toast_info(locale.get(Key::MissingAlbum).to_string()))
    }

    fn open_playlist_picker(&mut self, song_id: i64) -> Option<Task<Message>> {
        use crate::ui::overlay::{ModalConfig, ModalKind, OverlayEntry, OverlayKind};
        let is_ncm = song_id < 0;
        let ncm_playlists = if is_ncm {
            let owned: Vec<_> = self
                .ui
                .home
                .user_playlists
                .iter()
                .filter(|pl| !pl.subscribed)
                .cloned()
                .collect();
            Some(owned)
        } else {
            None
        };
        self.ui
            .overlay_stack
            .push(OverlayEntry::new(OverlayKind::Modal(
                ModalKind::PlaylistPicker {
                    song_id,
                    ncm_playlists,
                },
                ModalConfig::default().width(360.0),
            )));
        Some(Task::none())
    }

    fn remove_song_from_list(&mut self, song_id: i64) -> Option<Task<Message>> {
        let locale = self.core.locale;
        let mut removed = false;
        // 1. Remove from current playlist if viewing one
        match self.ui.current_route {
            crate::app::Route::Playlist(playlist_id) => {
                let Some(db) = self.core.db.clone() else {
                    return Some(Self::toast_error(locale.get(Key::StorageError)));
                };
                return Some(Task::perform(
                    async move { db.take_membership(playlist_id, song_id).await },
                    move |result| match result {
                        Ok(Some(removed)) => Message::SongRemoved(removed),
                        Ok(None) => Message::Noop,
                        Err(error) => Message::WriteFailed(error.into()),
                    },
                ));
            }
            crate::app::Route::NcmPlaylist(playlist_id) => {
                if let Some(ref client) = self.core.ncm_client {
                    let client = client.clone();
                    let ncm_id = (-song_id) as u64;
                    return Some(Task::perform(
                        async move {
                            client
                                .mutate_playlist_tracks(
                                    playlist_id,
                                    &[ncm_id],
                                    crate::api::PlaylistTrackOperation::Delete,
                                )
                                .await
                                .map_err(crate::error::AppError::from)
                        },
                        move |result| Message::NcmPlaylistRemoveResult(ncm_id, playlist_id, result),
                    ));
                }
                return Some(Task::done(Message::SignInNeeded));
            }
            _ => {}
        }
        // 2. Fallback: remove from playback queue
        if let Some(pos) = self.playback.queue.iter().position(|s| s.id == song_id) {
            self.playback.queue.remove(pos);
            self.prune_queue_artist_metadata();
            self.sync_current_queue_index();
            self.cancel_removed_playback_target();
            self.persist_queue_snapshot();
            self.clear_shuffle_cache();
            self.cache_shuffle_indices();
            self.refresh_preload_window();
            removed = true;
        }
        if removed {
            Some(Task::batch([
                Self::toast_success(locale.get(Key::RemovedFromList).to_string()),
                self.preload_adjacent_tracks_with_ncm(),
            ]))
        } else {
            Some(Self::toast_info(locale.get(Key::NotInQueue).to_string()))
        }
    }

    pub(super) fn find_song_anywhere(&self, song_id: i64) -> Option<DbSong> {
        if matches!(self.ui.current_route, crate::app::Route::Downloads)
            && let Some(song) = self.core.download_manager.local_song(song_id)
        {
            return Some(song);
        }
        if let Some(s) = self
            .library
            .db_songs
            .iter()
            .chain(self.library.page_songs.iter())
            .find(|s| s.id == song_id)
        {
            return Some(s.clone());
        }
        if let Some(s) = self.playback.queue.iter().find(|s| s.id == song_id) {
            return Some(s.clone());
        }
        if self.playback.current_song.as_ref().map(|s| s.id) == Some(song_id) {
            return self.playback.current_song.clone();
        }
        if song_id < 0 {
            let ncm_id = (-song_id) as u64;
            if let Some(info) = self.current_ncm_track(ncm_id) {
                let mut song = Self::ncm_track_to_db_song(info);
                if let Some(file) = crate::utils::audio_index::snapshot().locate(
                    &song.file_path,
                    song.id,
                    Some(&song.artist),
                    Some(&song.title),
                ) {
                    song.file_path = file.path.to_string_lossy().into_owned();
                }
                return Some(song);
            }
        }
        None
    }

    fn show_in_folder(&mut self, song_id: i64) -> Task<Message> {
        let locale = self.core.locale;
        let song = self.find_song_anywhere(song_id);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let Some(song) = song else {
                        return Message::ShowErrorToast(locale.get(Key::MissingFile).into());
                    };
                    let index = crate::utils::audio_index::snapshot();
                    let path = index
                        .locate(
                            &song.file_path,
                            song.id,
                            Some(&song.artist),
                            Some(&song.title),
                        )
                        .map(|file| file.path.clone())
                        .unwrap_or_else(|| song.file_path.into());
                    if !path.is_absolute() || !path.is_file() {
                        return Message::ShowErrorToast(locale.get(Key::FileMoved).into());
                    }
                    match crate::platform::open_in_file_manager(&path) {
                        Ok(()) => Message::Noop,
                        Err(error) => {
                            tracing::warn!(%error, "Cannot reveal audio file");
                            Message::ShowErrorToast(locale.get(Key::CannotReveal).into())
                        }
                    }
                })
                .await
                .unwrap_or_else(|_| {
                    Message::ShowErrorToast(locale.get(Key::CannotOpenFolder).into())
                })
            },
            |message| message,
        )
    }

    fn open_song_edit_dialog(&mut self, song_id: i64) -> Task<Message> {
        let locale = self.core.locale;
        let song = self.find_song_anywhere(song_id);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let Some(mut s) = song else {
                        return Message::ShowErrorToast(locale.get(Key::SongNotFound).into());
                    };
                    if let Some(file) = crate::utils::audio_index::snapshot().locate(
                        &s.file_path,
                        s.id,
                        Some(&s.artist),
                        Some(&s.title),
                    ) {
                        s.file_path = file.path.to_string_lossy().into_owned();
                    }
                    let meta = crate::metadata::SongMetadata::resolve(&s);
                    let cover = meta.cover_handle(&s.file_path);
                    Message::OpenSongEditDialog(Box::new((s, meta, cover)))
                })
                .await
                .unwrap_or_else(|_| Message::ShowErrorToast(locale.get(Key::ReadSongFailed).into()))
            },
            |msg| msg,
        )
    }

    fn save_song_edits(&mut self, song_id: i64) -> Option<Task<Message>> {
        let locale = self.core.locale;
        let OverlayKind::Modal(ModalKind::SongEdit(edit), _) = &self.ui.overlay_stack.last()?.kind
        else {
            return Some(Task::none());
        };
        if edit.song_id != song_id || edit.saving {
            return Some(Task::none());
        }
        let edit = edit.clone();
        let Ok((track_number, year)) = edit.numbers() else {
            return Some(Task::none());
        };
        let Some(mut song) = self.find_song_anywhere(song_id) else {
            return Some(Self::toast_error(locale.get(Key::ReadSongFailed)));
        };
        let Some(db) = self.core.db.clone() else {
            return Some(Self::toast_error(locale.get(Key::StorageError)));
        };
        let path = crate::utils::audio_index::snapshot()
            .locate(
                &song.file_path,
                song.id,
                Some(&song.artist),
                Some(&song.title),
            )
            .map(|file| file.path.clone())
            .unwrap_or_else(|| song.file_path.clone().into());
        if let Some(entry) = self.ui.overlay_stack.last_mut()
            && let OverlayKind::Modal(ModalKind::SongEdit(state), _) = &mut entry.kind
        {
            state.saving = true;
        }
        Some(Task::perform(
            async move {
                let result = tokio::task::spawn_blocking(move || {
                    let cover_data = edit
                        .cover_path
                        .as_ref()
                        .map(std::fs::read)
                        .transpose()
                        .map_err(|error| {
                            rustle_media::error::MediaError::io("read replacement cover", error)
                        })?;
                    let cover_mime = cover_data.as_ref().map(|data| {
                        match crate::utils::detect_image_format(data) {
                            "png" => "image/png",
                            "webp" => "image/webp",
                            "gif" => "image/gif",
                            _ => "image/jpeg",
                        }
                        .to_owned()
                    });
                    crate::features::import::save_metadata(
                        &path,
                        &crate::features::import::MetadataEdits {
                            title: Some(edit.title),
                            artist: Some(edit.artist),
                            album: Some(edit.album),
                            track_number,
                            year,
                            genre: Some(edit.genre),
                            cover_data,
                            cover_mime,
                            lyrics: None,
                        },
                    )?;
                    let metadata = crate::features::import::extract_metadata(&path)?;
                    crate::metadata::SongMetadata::from(metadata).merge_into(&mut song);
                    Ok::<_, rustle_media::error::MediaError>(song)
                })
                .await;
                match result {
                    Ok(Ok(updated)) => match db.refresh_song_metadata(&updated).await {
                        Ok(()) => Message::SongEditsSaved(Box::new(updated)),
                        Err(error) => Message::SongEditsFailed {
                            song_id,
                            error: error.into(),
                        },
                    },
                    Ok(Err(error)) => Message::SongEditsFailed {
                        song_id,
                        error: error.into(),
                    },
                    Err(error) => {
                        tracing::warn!(%error, "Song edit worker failed");
                        Message::SongEditsFailed {
                            song_id,
                            error: crate::error::AppError::new(
                                crate::error::ErrorCode::StorageQueryFailed,
                                "Song edit worker failed",
                            ),
                        }
                    }
                }
            },
            |message| message,
        ))
    }
}

impl SongEditDialogState {
    pub(crate) fn numbers(&self) -> Result<(Option<u32>, Option<u32>), ()> {
        Ok((
            optional_number(&self.track_number, u32::MAX)?,
            optional_number(&self.year, 9999)?,
        ))
    }
}

fn optional_number(input: &str, max: u32) -> Result<Option<u32>, ()> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    input
        .parse::<u32>()
        .ok()
        .filter(|number| (1..=max).contains(number))
        .map(Some)
        .ok_or(())
}

#[test]
fn numeric_drafts_distinguish_invalid_from_empty() {
    assert_eq!(optional_number(" ", 9999), Ok(None));
    assert_eq!(optional_number("003", 9999), Ok(Some(3)));
    for invalid in ["0", "10000", "abc", "-1"] {
        assert!(optional_number(invalid, 9999).is_err());
    }
}
