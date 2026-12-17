use std::path::PathBuf;

use iced::Task;
use tokio::sync::mpsc;
use tracing::warn;

use crate::app::App;
use crate::app::Message;
use crate::download::task;
use crate::error::AppError;
use crate::features::settings::MusicQuality;
use crate::i18n::Key;
use crate::metadata::SongMetadata;

impl App {
    pub fn handle_download(
        &mut self,
        message: &crate::app::Message,
    ) -> Option<Task<crate::app::Message>> {
        let locale = self.core.locale;

        match message {
            Message::DownloadSong(song_id) => self.download_single(*song_id),
            Message::DownloadPlaylist(id) => self.download_playlist(*id),
            Message::DownloadEnqueue(items) => {
                if self.core.ncm_client.is_none() {
                    return Some(Self::toast_error(locale.get(Key::LoginRequired)));
                }
                let quality = self.core.settings.storage.download_quality;
                let dir = self.core.settings.storage.effective_download_dir();
                let mut count = 0;
                for (id, meta) in items {
                    if let Ok(song_id) = i64::try_from(*id)
                        && song_id > 0
                        && self.core.download_manager.enqueue_song(
                            -song_id,
                            *id,
                            quality,
                            dir.clone(),
                            meta.clone(),
                        )
                    {
                        count += 1;
                    }
                }
                let notice = if count == 0 {
                    locale.get(Key::AlreadyQueued).to_owned()
                } else if items.len() == 1 {
                    locale.download_added(&items[0].1.artist, &items[0].1.title)
                } else if count < items.len() {
                    locale.queue_skipped(count, items.len() - count)
                } else {
                    locale.queued_downloads(count)
                };
                Some(Task::batch([
                    self.fill_download_slots(),
                    Self::toast_info(notice),
                ]))
            }
            Message::DownloadCancel(song_id) => {
                self.core.download_manager.cancel(*song_id);
                Some(self.fill_download_slots())
            }
            Message::DownloadProgress(id, attempt, downloaded, total, now) => {
                if let Some(task) = self
                    .core
                    .download_manager
                    .active
                    .iter_mut()
                    .find(|task| task.song_id == *id && task.attempt == *attempt)
                {
                    task.progress(*downloaded, *total, *now);
                }
                Some(Task::none())
            }
            Message::DownloadCompleted(id, attempt, path, level) => {
                let song_id = *id;
                let Some(task) = self
                    .core
                    .download_manager
                    .active
                    .iter_mut()
                    .find(|task| task.song_id == song_id && task.attempt == *attempt)
                else {
                    return Some(Task::none());
                };
                let file = PathBuf::from(path);
                let file_size = file.metadata().map_or(task.downloaded, |meta| meta.len());
                task.file_size = file_size;
                task.quality = MusicQuality::all()
                    .into_iter()
                    .find(|quality| {
                        crate::api::NcmQualityLevel::from_api_rate(quality.to_api_rate())
                            == Some(*level)
                    })
                    .unwrap_or(task.quality);
                let quality = format!("{:?}", task.quality);
                let title = task.metadata.title.clone();
                let artist = task.metadata.artist.clone();
                let label = format!("{artist} - {title}");
                let ncm_id = task.ncm_id;
                self.core.download_manager.complete(song_id, file);
                if let Some(playlist) = &mut self.ui.playlist_page.current {
                    for item in playlist.songs.iter_mut().filter(|item| item.id == song_id) {
                        item.source = crate::utils::Source::Local;
                    }
                }
                let persist = if let Some(db) = self.core.db.clone() {
                    let path = path.clone();
                    Task::perform(
                        async move {
                            db.insert_download(crate::database::NewDownload {
                                song_id,
                                ncm_id,
                                title: &title,
                                artist: &artist,
                                file_path: &path,
                                file_size,
                                quality: &quality,
                            })
                            .await
                        },
                        move |result| match result {
                            Ok(()) => Message::ShowSuccessToast(label),
                            Err(error) => Message::WriteFailed(error.into()),
                        },
                    )
                } else {
                    Self::toast_error(locale.get(Key::DownloadSaveFailed))
                };
                Some(Task::batch([persist, self.fill_download_slots()]))
            }
            Message::DownloadError(id, attempt, error) => {
                if !self.core.download_manager.current_attempt(*id, *attempt) {
                    return Some(Task::none());
                }
                warn!(%error,"Download failed for song {id}");
                self.core.download_manager.fail(*id, error.clone());
                Some(Task::batch([
                    self.fill_download_slots(),
                    Self::toast_error(locale.download_error(error).to_owned()),
                ]))
            }
            Message::SwitchDownloadTab(tab) => {
                self.ui.download_tab = *tab;
                Some(Task::none())
            }
            Message::DeleteDownloadHistory(song_id) => {
                let song_id = *song_id;
                let Some(db) = self.core.db.clone() else {
                    return Some(Self::toast_error(locale.get(Key::StorageError)));
                };
                Some(Task::perform(
                    async move { db.delete_download(song_id).await },
                    move |result| match result {
                        Ok(()) => Message::HistoryDeleted(song_id),
                        Err(error) => Message::WriteFailed(error.into()),
                    },
                ))
            }
            Message::HistoryDeleted(id) => {
                self.core
                    .download_manager
                    .completed
                    .retain(|task| task.song_id != *id);
                Some(Self::toast_info(locale.get(Key::DownloadRemoved)))
            }
            Message::DownloadsLoaded(rows) => {
                self.core.download_manager.restore_from_rows(
                    rows.clone(),
                    &self.core.settings.storage.effective_download_dir(),
                );
                Some(Task::none())
            }
            _ => None,
        }
    }

    fn download_single(&mut self, song_id: i64) -> Option<Task<crate::app::Message>> {
        let locale = self.core.locale;
        let ncm_id = if song_id < 0 {
            song_id.unsigned_abs()
        } else {
            return None;
        };
        if let Some(task) = self
            .core
            .download_manager
            .failed
            .iter()
            .find(|task| task.song_id == song_id)
        {
            return Some(Task::done(Message::DownloadEnqueue(vec![(
                task.ncm_id,
                task.metadata.clone(),
            )])));
        }
        let song_info = self.current_ncm_track(ncm_id);
        let Some(info) = song_info else {
            return Some(Self::toast_error(locale.get(Key::NoDownloads)));
        };
        Some(Task::done(Message::DownloadEnqueue(vec![(
            ncm_id,
            SongMetadata::from(info),
        )])))
    }

    fn download_playlist(&mut self, playlist_id: i64) -> Option<Task<crate::app::Message>> {
        let locale = self.core.locale;
        let tracks = self
            .ui
            .playlist_page
            .online_tracks_for(playlist_id, self.ui.playlist_page.ncm_load_generation)
            .unwrap_or_default();
        if tracks.is_empty() {
            return Some(Self::toast_error(locale.get(Key::NoDownloads)));
        }
        Some(Task::done(Message::DownloadEnqueue(
            tracks
                .iter()
                .map(|track| (track.id, SongMetadata::from(track)))
                .collect(),
        )))
    }

    fn fill_download_slots(&mut self) -> Task<Message> {
        let Some(client) = self.core.ncm_client.clone() else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        while let Some(task) = self.core.download_manager.schedule() {
            let attempt = task.attempt;
            let client = client.clone();
            let quality = crate::api::NcmQualityLevel::from_api_rate(task.quality.to_api_rate())
                .expect("canonical download quality");
            let download_dir = task.download_dir.clone();
            let ncm_id = task.ncm_id;
            let song_id = task.song_id;

            let meta = task.metadata.clone();

            let (tx, mut rx) = mpsc::unbounded_channel();
            let (download_task, handle) = Task::perform(
                async move {
                    let resolved = client
                        .resolve_track_url(ncm_id, quality)
                        .await
                        .map_err(AppError::from)?;
                    if resolved.url.is_empty() {
                        return Err(AppError::new(
                            crate::error::ErrorCode::AudioSourceUnavailable,
                            "Missing download URL",
                        ));
                    }
                    let lyrics = {
                        let lyric_meta = crate::features::lyrics::OnlineLyricsMetadata {
                            title: meta.title.clone(),
                            artist: meta.artist.clone(),
                            album: meta.album.clone(),
                            duration_ms: meta.duration.as_millis() as u64,
                        };
                        crate::features::lyrics::fetch_lyrics(&client, ncm_id, lyric_meta, None)
                            .await
                            .ok()
                            .map(|lines| {
                                lines
                                    .into_iter()
                                    .map(|line| {
                                        line.words.into_iter().map(|w| w.word).collect::<String>()
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                    };
                    let mut sample = None;
                    let path = task::download_song(
                        ncm_id,
                        &resolved.url,
                        &download_dir,
                        &meta,
                        lyrics,
                        |downloaded, total| {
                            let now = std::time::Instant::now();
                            if sample.is_none_or(|last| now.duration_since(last).as_millis() >= 150)
                                || downloaded == total
                            {
                                sample = Some(now);
                                let _ = tx.send(Message::DownloadProgress(
                                    song_id, attempt, downloaded, total, now,
                                ));
                            }
                        },
                    )
                    .await
                    .map_err(AppError::from)?;
                    Ok((path, resolved.level))
                },
                move |result| match result {
                    Ok((path, level)) => Message::DownloadCompleted(
                        song_id,
                        attempt,
                        path.to_string_lossy().into_owned(),
                        level,
                    ),
                    Err(error) => Message::DownloadError(song_id, attempt, error),
                },
            )
            .abortable();
            self.core
                .download_manager
                .abort_handles
                .insert(song_id, handle);

            let progress_stream = Task::run(
                async_stream::stream! { while let Some(msg) = rx.recv().await { yield msg; } },
                |msg| msg,
            );
            tasks.extend([download_task, progress_stream]);
        }
        Task::batch(tasks)
    }
}
