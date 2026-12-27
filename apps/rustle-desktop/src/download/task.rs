//! Audio download module
//!
//! Provides functions for downloading songs from NCM, reusing cached files,
//! verifying downloaded file integrity, and writing metadata tags.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tracing::info;

use crate::download::{DownloadError, DownloadResult as Result};
use crate::utils::{detect_audio_format, sanitize_filename};

const NETWORK_STALL: Duration = Duration::from_secs(30);

async fn network_step<Operation: Future>(
    operation: Operation,
    pause: &mut tokio::sync::watch::Receiver<bool>,
    mut remaining: Duration,
) -> Result<Operation::Output> {
    tokio::pin!(operation);
    loop {
        if *pause.borrow() {
            pause
                .wait_for(|paused| !*paused)
                .await
                .map_err(|_| DownloadError::Cancelled)?;
        }
        let started = tokio::time::Instant::now();
        tokio::select! {
            biased;
            changed = pause.changed() => {
                changed.map_err(|_| DownloadError::Cancelled)?;
                remaining = remaining.saturating_sub(started.elapsed());
            }
            result = tokio::time::timeout(remaining, &mut operation) => {
                return result.map_err(|_| DownloadError::Stalled);
            }
        }
    }
}

struct TemporaryDownload(PathBuf);

impl TemporaryDownload {
    fn create(path: PathBuf) -> std::io::Result<(fs::File, Self)> {
        let file = fs::File::create_new(&path)?;
        Ok((file, Self(path)))
    }

    fn commit(mut self) -> PathBuf {
        std::mem::take(&mut self.0)
    }
}

impl Drop for TemporaryDownload {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            crate::cache::cleanup_temp_file(&self.0);
        }
    }
}

/// Verify downloaded audio file integrity using lofty
pub fn verify_integrity(path: &Path) -> Result<()> {
    use lofty::prelude::*;
    use lofty::probe::Probe;

    let tagged_file = Probe::open(path)?
        .guess_file_type()
        .map_err(|e| DownloadError::io("probe audio format", e))?
        .read()?;

    let props = tagged_file.properties();
    let duration = props.duration().as_secs();
    if duration == 0 {
        return Err(DownloadError::ZeroDuration);
    }

    info!(
        "Verified audio file: {:?} ({}s)",
        path.file_name().unwrap_or_default(),
        duration
    );
    Ok(())
}

/// Download a song from URL, verify it, and write metadata tags.
///
/// `on_progress(downloaded, total)` is called with byte counts during download.
#[cfg(test)]
pub async fn download_song(
    ncm_id: u64,
    song_url: &str,
    download_dir: &Path,
    meta: &crate::metadata::SongMetadata,
    lyrics: Option<String>,
    on_progress: impl FnMut(u64, u64),
) -> Result<(PathBuf, u64)> {
    let (_control, pause) = tokio::sync::watch::channel(false);
    download_controlled(
        ncm_id,
        song_url,
        download_dir,
        meta,
        lyrics,
        pause,
        on_progress,
    )
    .await
}

pub async fn download_controlled(
    ncm_id: u64,
    song_url: &str,
    download_dir: &Path,
    meta: &crate::metadata::SongMetadata,
    lyrics: Option<String>,
    mut pause: tokio::sync::watch::Receiver<bool>,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<(PathBuf, u64)> {
    // Ensure the download directory exists.
    tokio::fs::create_dir_all(download_dir)
        .await
        .map_err(|error| DownloadError::io("create download directory", error))?;

    // Build filename and paths.
    let stem = format!(
        "{} - {}",
        sanitize_filename(&meta.artist),
        sanitize_filename(&meta.title)
    );
    let stem = crate::utils::truncate_utf8_to_bytes(&stem, 210);
    let temp_anchor = download_dir.join("download");
    let tmp = crate::cache::unique_temp_path(&temp_anchor);
    // Download audio stream.
    let client = reqwest::Client::new();
    let response = network_step(client.get(song_url).send(), &mut pause, NETWORK_STALL)
        .await?
        .map_err(reqwest::Error::without_url)?;

    let status = response.status();
    if !status.is_success() {
        return Err(DownloadError::HttpStatus(status));
    }

    let total = response.content_length().unwrap_or(0);
    let directory = download_dir.to_owned();
    let mut writer = tokio::task::spawn_blocking(move || {
        if total > 0
            && rustle_storage::cache::available_space(&directory).is_ok_and(|bytes| bytes < total)
        {
            return Err(DownloadError::io(
                "check download space",
                std::io::ErrorKind::StorageFull.into(),
            ));
        }
        TemporaryDownload::create(tmp)
            .map_err(|error| DownloadError::io("create temporary download", error))
    })
    .await
    .map_err(|error| {
        DownloadError::io(
            "join temporary download creation",
            std::io::Error::other(error),
        )
    })??;
    let mut header = Vec::with_capacity(16);
    let mut downloaded: u64 = 0;
    let mut stream = response.bytes_stream();

    use futures_util::StreamExt;
    while let Some(chunk) = network_step(stream.next(), &mut pause, NETWORK_STALL).await? {
        let chunk = chunk.map_err(reqwest::Error::without_url)?;
        header.extend_from_slice(&chunk[..chunk.len().min(16 - header.len())]);
        let length = chunk.len();
        writer = tokio::task::spawn_blocking(move || {
            writer.0.write_all(&chunk)?;
            Ok::<_, std::io::Error>(writer)
        })
        .await
        .map_err(|error| {
            DownloadError::io(
                "join temporary download write",
                std::io::Error::other(error),
            )
        })?
        .map_err(|error| DownloadError::io("write temporary download", error))?;
        downloaded += length as u64;
        on_progress(downloaded, total);
    }

    if downloaded == 0 {
        return Err(DownloadError::Empty);
    }
    if total > 0 && downloaded != total {
        return Err(DownloadError::SizeMismatch {
            actual: downloaded,
            expected: total,
        });
    }

    let ext = detect_audio_format(&header).ok_or(DownloadError::UnsupportedFormat)?;
    let temporary_guard = tokio::task::spawn_blocking(move || {
        let (file, guard) = writer;
        let result = file.sync_all();
        drop(file);
        result.map(|()| guard)
    })
    .await
    .map_err(|error| {
        DownloadError::io("join temporary download sync", std::io::Error::other(error))
    })?
    .map_err(|error| DownloadError::io("sync temporary download", error))?;

    // Finish the private file before exposing it to the library or reporting success.
    let mut edits = crate::cache::prepare_song_tags(ncm_id, meta).await?;
    edits.lyrics = lyrics;
    let temporary_guard = tokio::task::spawn_blocking(move || {
        verify_integrity(&temporary_guard.0)?;
        crate::features::import::save_metadata(&temporary_guard.0, &edits)?;
        verify_integrity(&temporary_guard.0)?;
        Ok::<_, DownloadError>(temporary_guard)
    })
    .await
    .map_err(|e| DownloadError::io("join audio tagging", std::io::Error::other(e)))??;
    let directory = download_dir.to_owned();
    let stem = stem.to_owned();
    let (published, file_size) = tokio::task::spawn_blocking(move || {
        let file_size = std::fs::metadata(&temporary_guard.0)?.len();
        publish_unique(&temporary_guard.0, &directory, &stem, ext).map(|file| (file, file_size))
    })
    .await
    .map_err(|error| DownloadError::io("join publication", std::io::Error::other(error)))?
    .map_err(|error| DownloadError::io("publish tagged download", error))?;
    let dest = published.commit();
    info!(
        "Downloaded: {:?} ({} bytes, {})",
        dest.file_name().unwrap_or_default(),
        file_size,
        ext
    );
    Ok((dest, file_size))
}

fn publish_unique(
    source: &Path,
    dir: &Path,
    stem: &str,
    extension: &str,
) -> std::io::Result<TemporaryDownload> {
    for number in 1_u64.. {
        let name = if number == 1 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem} ({number}).{extension}")
        };
        let target = dir.join(name);
        match fs::hard_link(source, &target) {
            Ok(()) => return Ok(TemporaryDownload(target)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => match copy_exclusive(source, &target) {
                Ok(()) => return Ok(TemporaryDownload(target)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            },
        }
    }
    unreachable!()
}

fn copy_exclusive(source: &Path, target: &Path) -> std::io::Result<()> {
    let mut input = fs::File::open(source)?;
    let mut output = fs::File::create_new(target)?;
    let result = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(target);
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn network_timeout_excludes_pause_and_reports_network_not_storage() {
        let (control, mut pause) = tokio::sync::watch::channel(true);
        let operation = network_step(std::future::ready(42), &mut pause, Duration::from_millis(5));
        tokio::pin!(operation);
        assert!(
            tokio::time::timeout(Duration::from_millis(25), &mut operation)
                .await
                .is_err()
        );
        control.send(false).unwrap();
        assert_eq!(operation.await.unwrap(), 42);

        let mut running = control.subscribe();
        let error = network_step(
            std::future::pending::<()>(),
            &mut running,
            Duration::from_millis(5),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code(), crate::error::ErrorCode::NetworkTimeout);
    }

    #[tokio::test]
    async fn pausing_an_inflight_request_preserves_it_until_resume() {
        let (control, mut pause) = tokio::sync::watch::channel(false);
        let (ready, response) = tokio::sync::oneshot::channel();
        let (started, started_rx) = tokio::sync::oneshot::channel();
        let request = tokio::spawn(async move {
            network_step(
                async move {
                    started.send(()).unwrap();
                    response.await.unwrap()
                },
                &mut pause,
                NETWORK_STALL,
            )
            .await
        });
        started_rx.await.unwrap();
        control.send(true).unwrap();
        ready.send(42).unwrap();
        tokio::task::yield_now().await;
        assert!(!request.is_finished());
        control.send(false).unwrap();
        assert_eq!(request.await.unwrap().unwrap(), 42);
    }

    #[tokio::test]
    async fn closed_pause_control_never_resumes_download() {
        let (control, mut pause) = tokio::sync::watch::channel(true);
        drop(control);
        let error = network_step(std::future::ready(()), &mut pause, NETWORK_STALL)
            .await
            .unwrap_err();
        assert_eq!(error.code(), crate::error::ErrorCode::OperationCancelled);
    }

    #[test]
    fn failed_creation_never_claims_an_existing_download() {
        let path = crate::cache::unique_temp_path(&std::env::temp_dir().join("occupied"));
        fs::write(&path, b"existing").unwrap();
        assert!(TemporaryDownload::create(path.clone()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"existing");
        fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn discarded_publication_removes_only_the_unclaimed_copy() {
        let root = crate::cache::unique_temp_path(&std::env::temp_dir().join("discard"));
        fs::create_dir(&root).unwrap();
        let original = root.join("song.mp3");
        fs::write(&original, b"original").unwrap();
        let directory = root.clone();
        let worker = tokio::task::spawn_blocking(move || {
            let (mut file, source) = TemporaryDownload::create(directory.join("partial")).unwrap();
            file.write_all(b"new").unwrap();
            drop(file);
            publish_unique(&source.0, &directory, "song", "mp3").unwrap()
        });
        let pending = worker.await.unwrap();
        assert_eq!(fs::read(&pending.0).unwrap(), b"new");
        drop(pending);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        assert_eq!(fs::read(original).unwrap(), b"original");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fallback_never_truncates_an_existing_file() {
        let dir = crate::cache::unique_temp_path(&std::env::temp_dir().join("copy"));
        fs::create_dir(&dir).unwrap();
        let source = dir.join("source");
        let target = dir.join("target");
        fs::write(&source, b"first").unwrap();
        copy_exclusive(&source, &target).unwrap();
        fs::write(&source, b"second").unwrap();
        assert_eq!(
            copy_exclusive(&source, &target).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(target).unwrap(), b"first");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn simultaneous_publications_preserve_existing_and_new_files() {
        let dir = crate::cache::unique_temp_path(&std::env::temp_dir().join("publish"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("song.mp3"), b"original").unwrap();
        std::thread::scope(|scope| {
            for value in ["first", "second"] {
                let root = &dir;
                scope.spawn(move || {
                    let temp = root.join(value);
                    fs::write(&temp, value).unwrap();
                    let dest = publish_unique(&temp, root, "song", "mp3").unwrap().commit();
                    fs::remove_file(temp).unwrap();
                    assert_eq!(fs::read_to_string(dest).unwrap(), value);
                });
            }
        });
        assert_eq!(fs::read(dir.join("song.mp3")).unwrap(), b"original");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    async fn partial_response(length: u64, stall: bool) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).await.unwrap();
                request.push(byte[0]);
            }
            let response = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\npartial");
            socket.write_all(response.as_bytes()).await.unwrap();
            if stall {
                std::future::pending::<()>().await;
            }
        });
        (url, server)
    }

    #[tokio::test]
    async fn insufficient_space_stops_before_writing_audio() {
        let (url, server) = partial_response(i64::MAX as u64, false).await;
        let root = crate::cache::unique_temp_path(&std::env::temp_dir().join("full-download"));
        let error = download_song(
            1,
            &url,
            &root,
            &crate::metadata::SongMetadata::default(),
            None,
            |_, _| panic!("unexpected write"),
        )
        .await
        .unwrap_err();
        server.await.unwrap();
        assert_eq!(
            error.code(),
            crate::error::ErrorCode::StorageInsufficientSpace
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        fs::remove_dir(root).unwrap();
    }

    #[tokio::test]
    async fn truncated_response_is_not_published_and_does_not_expose_url() {
        let (url, server) = partial_response(100_000, false).await;
        let root = crate::cache::unique_temp_path(&std::env::temp_dir().join("truncated-download"));
        let error = download_song(
            1,
            &format!("{url}/?token=private-value"),
            &root,
            &crate::metadata::SongMetadata::default(),
            None,
            |_, _| {},
        )
        .await
        .unwrap_err();
        server.await.unwrap();
        assert!(matches!(
            error,
            DownloadError::Request(_) | DownloadError::SizeMismatch { .. }
        ));
        assert!(!format!("{error:?}").contains("private-value"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        fs::remove_dir(root).unwrap();
    }

    #[tokio::test]
    async fn aborting_a_download_removes_its_partial_file() {
        let (url, server) = partial_response(100_000, true).await;
        let root = crate::cache::unique_temp_path(&std::env::temp_dir().join("cancel-download"));
        let directory = root.clone();
        let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel();
        let (pause, signal) = tokio::sync::watch::channel(true);
        let download = tokio::spawn(async move {
            download_controlled(
                1,
                &url,
                &directory,
                &crate::metadata::SongMetadata::default(),
                None,
                signal,
                |_, _| {
                    let _ = progress_tx.send(());
                },
            )
            .await
        });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), progress_rx.recv())
                .await
                .is_err()
        );
        pause.send(false).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), progress_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        download.abort();
        assert!(download.await.unwrap_err().is_cancelled());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        server.abort();
        let _ = server.await;
        std::fs::remove_dir(root).unwrap();
    }
}
