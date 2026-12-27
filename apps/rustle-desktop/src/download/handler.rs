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
            Message::ToggleDownloads => {
                self.core.download_manager.toggle_pause();
                Some(self.fill_download_slots())
            }
            Message::RetryDownloads => Some(Task::done(Message::DownloadEnqueue(
                self.core
                    .download_manager
                    .failed
                    .iter()
                    .map(|task| (task.ncm_id, task.metadata.clone()))
                    .collect(),
            ))),
            Message::DownloadFilesChecked(files) => {
                let results: std::collections::HashMap<_, _> = files
                    .iter()
                    .map(|(id, path, missing)| (*id, (path, *missing)))
                    .collect();
                for task in &mut self.core.download_manager.completed {
                    if let Some((path, missing)) = results.get(&task.song_id)
                        && matches!(&task.status,super::DownloadStatus::Completed(current) if current==*path)
                    {
                        task.missing = *missing;
                    }
                }
                Some(Task::none())
            }
            Message::RevealDownload(id) => {
                let path = self
                    .core
                    .download_manager
                    .completed
                    .iter()
                    .find(|task| task.song_id == *id)
                    .and_then(|task| match &task.status {
                        super::DownloadStatus::Completed(path) => Some(path.clone()),
                        _ => None,
                    })?;
                Some(Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            path.is_file() && crate::platform::open_in_file_manager(&path).is_ok()
                        })
                        .await
                        .unwrap_or(false)
                    },
                    move |ok| {
                        if ok {
                            Message::Noop
                        } else {
                            Message::ShowErrorToast(locale.get(Key::CannotReveal).into())
                        }
                    },
                ))
            }
            Message::DownloadSong(song_id) => self.download_single(*song_id),
            Message::DownloadPlaylist(id) => self.download_playlist(*id),
            Message::DownloadEnqueue(items) => {
                if self.core.ncm_client.is_none() {
                    return Some(Task::done(Message::SignInNeeded));
                }
                let quality = self.core.settings.storage.download_quality;
                let dir = self.core.settings.storage.effective_download_dir();
                let manager = &mut self.core.download_manager;
                if !manager.summary_pending {
                    manager.skipped = 0;
                    manager.finished = 0;
                    manager.errors = 0;
                }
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
                self.core.download_manager.skipped += items.len() - count;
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
                Some(self.finish_download_step())
            }
            Message::DownloadProgress(id, attempt, downloaded, total, now, level) => {
                if let Some(task) = self
                    .core
                    .download_manager
                    .active
                    .iter_mut()
                    .find(|task| task.song_id == *id && task.attempt == *attempt)
                {
                    task.actual_quality = Some(*level);
                    task.progress(*downloaded, *total, *now);
                }
                Some(Task::none())
            }
            Message::DownloadCompleted(id, attempt, path, file_size, level) => {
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
                let file_size = *file_size;
                task.file_size = file_size;
                task.actual_quality = Some(*level);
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
                let ncm_id = task.ncm_id;
                self.core.download_manager.complete(song_id, file);
                if let Some(playlist) = &mut self.ui.playlist_page.current {
                    for item in playlist.songs.iter_mut().filter(|item| item.id == song_id) {
                        item.source = crate::utils::Source::Local;
                    }
                }
                self.core.download_manager.saving_records += 1;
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
                        |result| Message::DownloadRecordSaved(result.map_err(Into::into)),
                    )
                } else {
                    Task::done(Message::DownloadRecordSaved(Err(AppError::from_code(
                        crate::error::ErrorCode::StorageOpenFailed,
                    ))))
                };
                Some(Task::batch([persist, self.fill_download_slots()]))
            }
            Message::DownloadRecordSaved(result) => {
                let manager = &mut self.core.download_manager;
                manager.saving_records = manager.saving_records.saturating_sub(1);
                if let Err(error) = result {
                    warn!(%error, "Cannot save download history");
                    manager.history_incomplete = true;
                }
                Some(self.finish_download_step())
            }
            Message::DownloadError(id, attempt, error) => {
                if !self.core.download_manager.current_attempt(*id, *attempt) {
                    return Some(Task::none());
                }
                warn!(%error,"Download failed for song {id}");
                self.core.download_manager.fail(*id, error.clone());
                Some(self.finish_download_step())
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
            _ => None,
        }
    }

    fn download_single(&mut self, song_id: i64) -> Option<Task<crate::app::Message>> {
        let locale = self.core.locale;
        if let Some(task) = self
            .core
            .download_manager
            .failed
            .iter()
            .chain(
                self.core
                    .download_manager
                    .completed
                    .iter()
                    .filter(|task| task.missing),
            )
            .find(|task| task.song_id == song_id)
        {
            return Some(Task::done(Message::DownloadEnqueue(vec![(
                task.ncm_id,
                task.metadata.clone(),
            )])));
        }
        if song_id >= 0 {
            return None;
        }
        let ncm_id = song_id.unsigned_abs();
        let song_info = self.current_ncm_track(ncm_id);
        let Some(info) = song_info else {
            return Some(Self::toast_info(locale.get(Key::NoDownloads)));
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
            return Some(Self::toast_info(locale.get(Key::NoDownloads)));
        }
        Some(Task::done(Message::DownloadEnqueue(
            tracks
                .iter()
                .map(|track| (track.id, SongMetadata::from(track)))
                .collect(),
        )))
    }

    fn finish_download_step(&mut self) -> Task<Message> {
        let Some((done, failed, history_incomplete)) = self.core.download_manager.take_summary()
        else {
            return self.fill_download_slots();
        };
        let locale = self.core.locale;
        let label = if failed == 0 {
            locale.download_success(done)
        } else {
            locale.download_summary(done, failed)
        };
        let label = if history_incomplete {
            format!("{label} · {}", locale.get(Key::HistoryIncomplete))
        } else {
            label
        };
        Task::done(Message::DownloadSummary(
            label,
            failed > 0 || history_incomplete,
        ))
    }

    fn fill_download_slots(&mut self) -> Task<Message> {
        let Some(client) = self.core.ncm_client.clone() else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        let scheduled: Vec<_> =
            std::iter::from_fn(|| self.core.download_manager.schedule()).collect();
        let batch = std::sync::Arc::new(tokio::sync::OnceCell::new());
        let ids: Vec<_> = scheduled.iter().map(|task| task.ncm_id).collect();
        let shared = scheduled.first().is_some_and(|first| {
            scheduled.len() > 1 && scheduled.iter().all(|task| task.quality == first.quality)
        });
        for task in scheduled {
            let batch = batch.clone();
            let ids = ids.clone();
            let mut pause = self.core.download_manager.pause_signal().subscribe();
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
                    pause
                        .wait_for(|paused| !*paused)
                        .await
                        .map_err(|_| crate::download::DownloadError::Cancelled)?;
                    let prefetched = if shared && quality != crate::api::NcmQualityLevel::Dolby {
                        batch
                            .get_or_init(|| async {
                                client
                                    .resolve_track_urls(&ids, quality)
                                    .await
                                    .unwrap_or_default()
                            })
                            .await
                            .iter()
                            .find(|track| track.id == ncm_id)
                            .cloned()
                    } else {
                        None
                    };
                    let resolved = match prefetched {
                        Some(track) => track,
                        None => client
                            .resolve_track_url(ncm_id, quality)
                            .await
                            .map_err(AppError::from)?,
                    };
                    if resolved.is_trial || resolved.url.is_empty() {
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
                    let (path, file_size) = task::download_controlled(
                        ncm_id,
                        &resolved.url,
                        &download_dir,
                        &meta,
                        lyrics,
                        pause,
                        |downloaded, total| {
                            let now = std::time::Instant::now();
                            if sample.is_none_or(|last| now.duration_since(last).as_millis() >= 150)
                                || downloaded == total
                            {
                                sample = Some(now);
                                let _ = tx.send(Message::DownloadProgress(
                                    song_id,
                                    attempt,
                                    downloaded,
                                    total,
                                    now,
                                    resolved.level,
                                ));
                            }
                        },
                    )
                    .await
                    .map_err(AppError::from)?;
                    Ok((path, file_size, resolved.level))
                },
                move |result| match result {
                    Ok((path, file_size, level)) => Message::DownloadCompleted(
                        song_id,
                        attempt,
                        path.to_string_lossy().into_owned(),
                        file_size,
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
