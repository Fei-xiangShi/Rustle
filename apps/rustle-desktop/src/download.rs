//! Download manager types — queue, concurrency, progress tracking

mod error;
pub mod handler;
pub mod task;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::features::settings::MusicQuality;
use crate::metadata::SongMetadata;

pub use error::{DownloadError, DownloadResult};

/// Download status for a single task
#[derive(Debug, Clone)]
pub enum DownloadStatus {
    Pending,
    Active { progress: f32, speed: String },
    Completed(PathBuf),
    Failed(crate::error::AppError),
}

/// A single download task — operational fields + unified metadata
#[derive(Debug, Clone)]
pub struct DownloadTask {
    pub song_id: i64,
    pub ncm_id: u64,
    pub attempt: u64,
    pub downloaded: u64,
    pub missing: bool,
    pub eta: Option<u64>,
    sample: Option<(std::time::Instant, u64)>,
    pub quality: MusicQuality,
    pub actual_quality: Option<crate::api::NcmQualityLevel>,
    pub download_dir: PathBuf,
    pub file_size: u64,
    pub status: DownloadStatus,
    pub downloaded_at: Option<i64>,
    /// All descriptive metadata in one place — adding a field to SongMetadata
    /// automatically propagates through the entire download pipeline.
    pub metadata: SongMetadata,
}

/// Download queue manager
#[derive(Debug, Default)]
pub struct DownloadManager {
    next_attempt: u64,
    summary_pending: bool,
    saving_records: usize,
    history_incomplete: bool,
    pause: Option<tokio::sync::watch::Sender<bool>>,
    pub skipped: usize,
    pub finished: usize,
    pub errors: usize,
    pub pending: VecDeque<DownloadTask>,
    pub active: Vec<DownloadTask>,
    pub completed: Vec<DownloadTask>,
    pub failed: Vec<DownloadTask>,
    #[doc(hidden)]
    pub abort_handles: HashMap<i64, iced::task::Handle>,
}

impl DownloadManager {
    pub fn local_song(&self, id: i64) -> Option<crate::database::DbSong> {
        let task = self
            .completed
            .iter()
            .find(|task| task.song_id == id && !task.missing)?;
        let DownloadStatus::Completed(path) = &task.status else {
            return None;
        };
        let mut song = task.metadata.to_db_song(id);
        song.file_path = path.to_string_lossy().into_owned();
        song.file_size = task.file_size as i64;
        Some(song)
    }
    pub fn enqueue_song(
        &mut self,
        song_id: i64,
        ncm_id: u64,
        quality: MusicQuality,
        download_dir: PathBuf,
        metadata: SongMetadata,
    ) -> bool {
        // Block if already in pending or active.
        // For completed downloads, allow re-download if the file was deleted.
        let blocked = self
            .pending
            .iter()
            .map(|t| t.song_id)
            .chain(self.active.iter().map(|t| t.song_id))
            .chain(
                self.completed
                    .iter()
                    .filter(|t| t.song_id == song_id)
                    .filter_map(|t| {
                        match &t.status {
                            DownloadStatus::Completed(path) if path.exists() => Some(t.song_id),
                            DownloadStatus::Completed(_) => None, // file gone — allow re-download
                            _ => Some(t.song_id),
                        }
                    }),
            )
            .any(|id| id == song_id);
        if blocked {
            return false;
        }
        self.failed.retain(|t| t.song_id != song_id);
        self.summary_pending = true;
        self.pending.push_back(DownloadTask {
            song_id,
            ncm_id,
            attempt: 0,
            downloaded: 0,
            missing: false,
            eta: None,
            sample: None,
            quality,
            actual_quality: None,
            download_dir,
            file_size: 0,
            status: DownloadStatus::Pending,
            downloaded_at: None,
            metadata,
        });
        true
    }

    fn take_summary(&mut self) -> Option<(usize, usize, bool)> {
        if self.saving_records > 0
            || !self.summary_pending
            || !self.pending.is_empty()
            || !self.active.is_empty()
        {
            return None;
        }
        self.summary_pending = false;
        (self.finished + self.errors > 0).then_some((
            self.finished,
            self.errors,
            std::mem::take(&mut self.history_incomplete),
        ))
    }

    pub fn current_attempt(&self, song_id: i64, attempt: u64) -> bool {
        self.active
            .iter()
            .any(|task| task.song_id == song_id && task.attempt == attempt)
    }

    pub fn paused(&self) -> bool {
        self.pause.as_ref().is_some_and(|signal| *signal.borrow())
    }
    fn pause_signal(&mut self) -> &tokio::sync::watch::Sender<bool> {
        self.pause
            .get_or_insert_with(|| tokio::sync::watch::channel(false).0)
    }
    fn toggle_pause(&mut self) {
        let paused = !self.paused();
        self.pause_signal().send_replace(paused);
        for task in &mut self.active {
            task.sample = None;
            task.eta = None;
            if let DownloadStatus::Active { speed, .. } = &mut task.status {
                speed.clear();
            }
        }
    }
    pub fn schedule(&mut self) -> Option<DownloadTask> {
        let active_running = self.active.len();
        if self.paused() || active_running >= 3 {
            return None;
        }
        self.pending.pop_front().map(|task| {
            self.next_attempt = self.next_attempt.wrapping_add(1);
            let mut active_task = task;
            active_task.attempt = self.next_attempt;
            active_task.status = DownloadStatus::Active {
                progress: 0.0,
                speed: String::new(),
            };
            self.active.push(active_task.clone());
            active_task
        })
    }

    pub fn complete(&mut self, song_id: i64, path: PathBuf) {
        if let Some(pos) = self.active.iter().position(|t| t.song_id == song_id) {
            let mut task = self.active.remove(pos);
            self.finished += 1;
            task.status = DownloadStatus::Completed(path);
            task.downloaded_at = Some(current_timestamp());
            self.completed
                .retain(|previous| previous.song_id != song_id);
            self.completed.push(task);
        }
        self.abort_handles.remove(&song_id);
    }

    pub fn fail(&mut self, song_id: i64, error: crate::error::AppError) {
        if let Some(pos) = self.active.iter().position(|t| t.song_id == song_id) {
            let mut task = self.active.remove(pos);
            self.errors += 1;
            task.status = DownloadStatus::Failed(error);
            self.failed.push(task);
        }
        self.abort_handles.remove(&song_id);
    }

    pub fn cancel(&mut self, song_id: i64) {
        if let Some(handle) = self.abort_handles.remove(&song_id) {
            handle.abort();
        }
        self.pending.retain(|t| t.song_id != song_id);
        self.active.retain(|t| t.song_id != song_id);
        self.failed.retain(|t| t.song_id != song_id);
        if self.pending.is_empty() && self.active.is_empty() && self.paused() {
            self.toggle_pause();
        }
    }

    pub fn prepare_history(
        rows: Vec<crate::database::DownloadRow>,
        dir: &std::path::Path,
    ) -> Vec<DownloadTask> {
        let mut history = Vec::with_capacity(rows.len());
        let mut seen = std::collections::HashSet::with_capacity(rows.len());
        for row in rows {
            if !seen.insert(row.song_id) {
                continue;
            }
            let mut path = std::path::PathBuf::from(&row.file_path);
            // Older download records could contain a relative path. Resolve those
            // against the current download directory so they remain visible locally.
            if !path.is_absolute() {
                path = dir.join(path);
            }
            let quality = MusicQuality::from_display_name(&row.quality);
            history.push(DownloadTask {
                song_id: row.song_id,
                ncm_id: row.ncm_id.max(0) as u64,
                attempt: 0,
                downloaded: 0,
                missing: !path.is_file(),
                eta: None,
                sample: None,
                quality: quality.unwrap_or(MusicQuality::High),
                actual_quality: quality.and_then(|level| {
                    crate::api::NcmQualityLevel::from_api_rate(level.to_api_rate())
                }),
                download_dir: path.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
                file_size: row.file_size.max(0) as u64,
                status: DownloadStatus::Completed(path),
                downloaded_at: Some(row.downloaded_at),
                metadata: SongMetadata {
                    title: row.title,
                    artist: row.artist,
                    ..Default::default()
                },
            });
        }
        history
    }

    pub fn merge_history(&mut self, history: Vec<DownloadTask>) {
        if self.completed.is_empty() {
            self.completed = history;
            return;
        }
        let recent: std::collections::HashSet<_> =
            self.completed.iter().map(|task| task.song_id).collect();
        self.completed.extend(
            history
                .into_iter()
                .filter(|task| !recent.contains(&task.song_id)),
        );
    }
}

fn current_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl DownloadTask {
    fn progress(&mut self, downloaded: u64, total: u64, now: std::time::Instant) {
        if downloaded < self.downloaded {
            return;
        }
        self.downloaded = downloaded;
        self.file_size = total;
        if let DownloadStatus::Active { progress, speed } = &mut self.status {
            *progress = if total > 0 {
                (downloaded as f32 / total as f32).min(1.)
            } else {
                0.
            };
            let (start, bytes) = *self.sample.get_or_insert((now, downloaded));
            let elapsed = now.saturating_duration_since(start).as_secs_f64();
            if elapsed >= 0.5 {
                let rate = (downloaded - bytes) as f64 / elapsed;
                self.eta = (rate > 0. && total > downloaded)
                    .then(|| ((total - downloaded) as f64 / rate).ceil() as u64);
                *speed = if rate < 104857.6 {
                    format!("{:.1} KB/s", rate / 1024.)
                } else {
                    format!(
                        "{:.1} MB/s",
                        (downloaded - bytes) as f64 / 1_048_576. / elapsed
                    )
                };
                self.sample = Some((now, downloaded));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_records_remain_retryable_and_local_records_resolve_without_an_online_page() {
        let mut manager = DownloadManager::default();
        let path = crate::cache::unique_temp_path(&std::env::temp_dir().join("record"));
        std::fs::write(&path, b"test").unwrap();
        let record = |id: i64, file: &std::path::Path| crate::database::DownloadRow {
            song_id: -id,
            ncm_id: id,
            title: "sample".into(),
            artist: String::new(),
            file_path: file.to_string_lossy().into_owned(),
            file_size: 4,
            quality: "High".into(),
            downloaded_at: 1,
        };
        let missing = path.with_extension("missing");
        let history = DownloadManager::prepare_history(
            vec![
                record(1, path.file_name().unwrap().as_ref()),
                record(1, &missing),
                record(2, &missing),
            ],
            path.parent().unwrap(),
        );
        manager.merge_history(history);
        assert_eq!(manager.completed.len(), 2);
        manager.merge_history(DownloadManager::prepare_history(
            vec![record(1, &missing)],
            path.parent().unwrap(),
        ));
        assert_eq!(manager.completed.len(), 2);
        assert_eq!(
            manager.completed[0].actual_quality,
            Some(crate::api::NcmQualityLevel::ExHigh)
        );
        assert_eq!(
            manager.local_song(-1).unwrap().file_path,
            path.to_string_lossy()
        );
        assert!(manager.local_song(-2).is_none());
        assert!(manager.enqueue_song(
            -2,
            2,
            MusicQuality::High,
            PathBuf::new(),
            Default::default()
        ));
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn summary_waits_for_all_transfers_and_history_and_is_consumed_once() {
        let mut manager = DownloadManager::default();
        for id in 1..=2 {
            manager.enqueue_song(
                -id,
                id as u64,
                MusicQuality::High,
                PathBuf::new(),
                Default::default(),
            );
        }
        assert_eq!(manager.take_summary(), None);
        manager.schedule().unwrap();
        manager.schedule().unwrap();
        manager.complete(-1, PathBuf::new());
        assert_eq!(manager.take_summary(), None);
        manager.saving_records = 1;
        manager.fail(
            -2,
            crate::error::AppError::from_code(crate::error::ErrorCode::NetworkTimeout),
        );
        assert_eq!(manager.take_summary(), None);
        manager.saving_records = 0;
        manager.history_incomplete = true;
        assert_eq!(manager.take_summary(), Some((1, 1, true)));
        assert_eq!(manager.take_summary(), None);
    }

    #[test]
    fn cancelling_the_last_paused_download_does_not_stall_the_next_batch() {
        let mut manager = DownloadManager::default();
        manager.enqueue_song(
            -1,
            1,
            MusicQuality::High,
            PathBuf::new(),
            Default::default(),
        );
        manager.toggle_pause();
        manager.cancel(-1);
        assert_eq!(manager.take_summary(), None);
        assert!(!manager.paused());
    }
    #[test]
    fn pause_gates_queue_and_resets_estimates() {
        let mut manager = DownloadManager::default();
        manager.enqueue_song(
            -1,
            1,
            MusicQuality::High,
            PathBuf::new(),
            Default::default(),
        );
        let signal = manager.pause_signal().subscribe();
        manager.toggle_pause();
        assert!(*signal.borrow());
        assert!(manager.schedule().is_none());
        manager.toggle_pause();
        manager.schedule().unwrap();
        let now = std::time::Instant::now();
        manager.active[0].progress(10, 110, now);
        manager.active[0].progress(30, 110, now + std::time::Duration::from_secs(1));
        assert_eq!(manager.active[0].eta, Some(4));
        manager.toggle_pause();
        assert_eq!(manager.active[0].eta, None);
        assert_eq!(manager.active[0].downloaded, 30);
    }
    #[test]
    fn cancellation_invalidates_late_results_and_frees_capacity() {
        let mut manager = DownloadManager::default();
        for id in 1..=4 {
            assert!(manager.enqueue_song(
                -id,
                id as u64,
                MusicQuality::High,
                PathBuf::new(),
                Default::default()
            ));
        }
        let first = manager.schedule().unwrap();
        assert_eq!(std::iter::from_fn(|| manager.schedule()).count(), 2);
        manager.cancel(first.song_id);
        assert_eq!(manager.schedule().unwrap().song_id, -4);
        manager.cancel(-4);
        assert!(manager.enqueue_song(
            -1,
            1,
            MusicQuality::High,
            PathBuf::new(),
            Default::default()
        ));
        let mut retry = manager.schedule().unwrap();
        assert!(!manager.current_attempt(-1, first.attempt));
        assert!(manager.current_attempt(-1, retry.attempt));
        let now = std::time::Instant::now();
        retry.progress(1024, 0, now);
        retry.progress(
            1024 + 2 * 1_048_576,
            0,
            now + std::time::Duration::from_secs(2),
        );
        assert!(matches!(retry.status,DownloadStatus::Active{speed,..} if speed=="1.0 MB/s"));
    }
}
