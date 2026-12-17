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
    sample: Option<(std::time::Instant, u64)>,
    pub quality: MusicQuality,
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
    pub pending: VecDeque<DownloadTask>,
    pub active: Vec<DownloadTask>,
    pub completed: Vec<DownloadTask>,
    pub failed: Vec<DownloadTask>,
    #[doc(hidden)]
    pub abort_handles: HashMap<i64, iced::task::Handle>,
}

impl DownloadManager {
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
        self.pending.push_back(DownloadTask {
            song_id,
            ncm_id,
            attempt: 0,
            downloaded: 0,
            sample: None,
            quality,
            download_dir,
            file_size: 0,
            status: DownloadStatus::Pending,
            downloaded_at: None,
            metadata,
        });
        true
    }

    pub fn current_attempt(&self, song_id: i64, attempt: u64) -> bool {
        self.active
            .iter()
            .any(|task| task.song_id == song_id && task.attempt == attempt)
    }

    pub fn schedule(&mut self) -> Option<DownloadTask> {
        let active_running = self.active.len();
        if active_running >= 3 {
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
    }

    pub fn restore_from_rows(
        &mut self,
        rows: Vec<crate::database::DownloadRow>,
        dir: &std::path::Path,
    ) {
        let mut seen: std::collections::HashSet<_> =
            self.completed.iter().map(|task| task.song_id).collect();
        for row in rows {
            let mut path = std::path::PathBuf::from(&row.file_path);
            // Older download records could contain a relative path. Resolve those
            // against the current download directory so they remain visible locally.
            if !path.is_absolute() {
                path = dir.join(path);
            }
            if !path.is_file() || !seen.insert(row.song_id) {
                continue;
            }
            self.completed.push(DownloadTask {
                song_id: row.song_id,
                ncm_id: row.ncm_id.max(0) as u64,
                attempt: 0,
                downloaded: 0,
                sample: None,
                quality: parse_quality(&row.quality),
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
    }
}

fn current_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn parse_quality(value: &str) -> MusicQuality {
    MusicQuality::from_display_name(value).unwrap_or(MusicQuality::High)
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
                *speed = format!(
                    "{:.1} MB/s",
                    (downloaded - bytes) as f64 / 1_048_576. / elapsed
                );
                self.sample = Some((now, downloaded));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
