//! Cache management module
//!
//! Handles cache size calculation, cleanup, and automatic eviction.

pub use fs4::available_space;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracing::{debug, info, warn};

use rustle_application::ports::cache::{AudioCacheStore, CachePublisher};
use rustle_domain::audio::QualityLevel as NcmQualityLevel;

use crate::paths::{
    automix_cache_dir, avatars_cache_dir, banners_cache_dir, cache_dir, covers_cache_dir,
    lyrics_cache_dir, songs_cache_dir, vip_badges_cache_dir,
};

const AUDIO_MANIFEST_VERSION: u8 = 1;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub use crate::paths::playlists_cache_dir;
pub use rustle_application::ports::cache::PublishOutcome as PublishResult;

#[derive(Debug, Clone, Copy, Default)]
pub struct FileCacheStore;

pub fn audio_cache_store() -> std::sync::Arc<dyn AudioCacheStore> {
    std::sync::Arc::new(FileCacheStore)
}

pub fn cache_publisher() -> std::sync::Arc<dyn CachePublisher> {
    std::sync::Arc::new(FileCacheStore)
}

impl CachePublisher for FileCacheStore {
    fn unique_temp_path(&self, final_path: &Path) -> PathBuf {
        unique_temp_path(final_path)
    }

    fn cleanup_temp_file(&self, path: &Path) {
        cleanup_temp_file(path);
    }

    fn publish_or_reuse(
        &self,
        temp_path: &Path,
        final_path: &Path,
        expected_size: Option<u64>,
    ) -> std::io::Result<PublishResult> {
        publish_or_reuse(temp_path, final_path, expected_size)
    }
}

impl AudioCacheStore for FileCacheStore {
    fn write_audio_manifest(
        &self,
        path: &Path,
        song_id: u64,
        actual_quality: NcmQualityLevel,
        size: u64,
        format: &str,
    ) -> std::io::Result<()> {
        write_audio_manifest(path, song_id, actual_quality, size, format)
    }

    fn remove_audio_cache(&self, path: &Path) {
        remove_audio_cache(path);
    }
}

/// Build a process-unique temporary path next to the eventual destination.
/// The caller must close the file before publishing or cleaning it up.
pub fn unique_temp_path(final_path: &Path) -> PathBuf {
    let parent = final_path.parent().unwrap_or_else(|| Path::new("."));
    let name = final_path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("cache");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".{name}.{}.{}.{}.tmp",
        std::process::id(),
        nonce,
        counter
    ))
}

pub fn cleanup_temp_file(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(target_os = "windows")]
fn replace_closed_file(temp_path: &Path, final_path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let temp_wide = temp_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let final_wide = final_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    // SAFETY: Both vectors are NUL-terminated and remain allocated for the
    // synchronous call. The caller guarantees both files are closed; failure
    // is returned so the publishing layer can remove the temporary file.
    let moved = unsafe {
        MoveFileExW(
            temp_wide.as_ptr(),
            final_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
fn replace_closed_file(temp_path: &Path, final_path: &Path) -> std::io::Result<()> {
    fs::rename(temp_path, final_path)
}

/// Atomically replace the destination with a closed temporary file.
pub fn publish_replace(temp_path: &Path, final_path: &Path) -> std::io::Result<()> {
    replace_closed_file(temp_path, final_path).inspect_err(|_error| {
        cleanup_temp_file(temp_path);
    })
}

pub fn remove_audio_cache(path: &Path) {
    cleanup_temp_file(path);
    cleanup_temp_file(&audio_manifest_path(path));
}

/// Publish a closed temporary file, reusing a compatible existing destination
/// when possible. Unix rename is atomic; on Windows an existing destination is
/// handled as an explicit conflict because `rename` does not replace it.
pub fn publish_or_reuse(
    temp_path: &Path,
    final_path: &Path,
    expected_size: Option<u64>,
) -> std::io::Result<PublishResult> {
    let temp_size = fs::metadata(temp_path)?.len();
    if let Some(expected_size) = expected_size
        && temp_size != expected_size
    {
        cleanup_temp_file(temp_path);
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("temporary cache size {temp_size} does not match expected {expected_size}"),
        ));
    }
    let compatible_size = expected_size.unwrap_or(temp_size);
    let reusable = || {
        let metadata = fs::metadata(final_path).ok()?;
        if !metadata.is_file() || metadata.len() == 0 {
            return None;
        }
        Some(metadata.len() == compatible_size)
    };

    if reusable().unwrap_or(false) {
        cleanup_temp_file(temp_path);
        return Ok(PublishResult::Reused);
    }

    match fs::rename(temp_path, final_path) {
        Ok(()) => Ok(PublishResult::Published),
        Err(first_error) if final_path.exists() => {
            if reusable().unwrap_or(false) {
                cleanup_temp_file(temp_path);
                return Ok(PublishResult::Reused);
            }
            replace_closed_file(temp_path, final_path).map_err(|second_error| {
                cleanup_temp_file(temp_path);
                std::io::Error::new(
                    second_error.kind(),
                    format!(
                        "failed to replace cache destination after conflict: {second_error}; first rename error: {first_error}"
                    ),
                )
            })?;
            Ok(PublishResult::Published)
        }
        Err(error) => {
            cleanup_temp_file(temp_path);
            Err(error)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AudioCacheManifest {
    pub version: u8,
    pub song_id: u64,
    pub actual_quality: NcmQualityLevel,
    pub size: u64,
    /// Remote byte count before tags were embedded; absent in legacy caches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_size: Option<u64>,
    pub format: String,
}

fn is_manifest_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|value| value.to_str())
        .is_some_and(|name| name.ends_with(".manifest.json"))
}

pub fn audio_manifest_path(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("audio");
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{stem}.manifest.json"))
}

pub fn read_audio_manifest(path: &Path) -> Option<AudioCacheManifest> {
    let bytes = fs::read(audio_manifest_path(path)).ok()?;
    let manifest: AudioCacheManifest = serde_json::from_slice(&bytes).ok()?;
    (manifest.version == AUDIO_MANIFEST_VERSION).then_some(manifest)
}

pub fn is_audio_cache_complete(
    path: &Path,
    song_id: u64,
    actual_quality: NcmQualityLevel,
    expected_size: Option<u64>,
) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() == 0 {
        return false;
    }
    if let Some(manifest) = read_audio_manifest(path) {
        let cached_format = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        return manifest.song_id == song_id
            && expected_size
                .is_none_or(|size| size == manifest.source_size.unwrap_or(manifest.size))
            && manifest.actual_quality == actual_quality
            && manifest.size == metadata.len()
            && manifest.format.eq_ignore_ascii_case(cached_format);
    }
    // Legacy entries can be verified by authoritative size, but a malformed
    // manifest must not be bypassed just because an unrelated file has it.
    expected_size == Some(metadata.len()) && !audio_manifest_path(path).exists()
}

pub fn write_audio_manifest(
    path: &Path,
    song_id: u64,
    actual_quality: NcmQualityLevel,
    size: u64,
    format: &str,
) -> std::io::Result<()> {
    write_manifest(path, song_id, actual_quality, size, format, None)
}

pub fn write_tagged_audio_manifest(
    path: &Path,
    song_id: u64,
    actual_quality: NcmQualityLevel,
    source_size: u64,
    format: &str,
) -> std::io::Result<()> {
    write_manifest(
        path,
        song_id,
        actual_quality,
        fs::metadata(path)?.len(),
        format,
        Some(source_size),
    )
}

fn write_manifest(
    path: &Path,
    song_id: u64,
    actual_quality: NcmQualityLevel,
    size: u64,
    format: &str,
    source_size: Option<u64>,
) -> std::io::Result<()> {
    let manifest = AudioCacheManifest {
        version: AUDIO_MANIFEST_VERSION,
        song_id,
        actual_quality,
        size,
        source_size,
        format: format.to_string(),
    };
    let bytes = serde_json::to_vec(&manifest)
        .map_err(|error| std::io::Error::other(format!("serialize cache manifest: {error}")))?;
    let manifest_path = audio_manifest_path(path);
    if let Some(parent) = manifest_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp_path = unique_temp_path(&manifest_path);
    let write_result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(&bytes)?;
        file.sync_all()
    })();
    if let Err(error) = write_result {
        cleanup_temp_file(&temp_path);
        return Err(error);
    }
    publish_replace(&temp_path, &manifest_path)
}

/// Information about a cached file
#[derive(Debug, Clone)]
struct CacheEntry {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

/// Cache statistics
#[derive(Debug, Clone, Default)]
pub struct CacheStats {
    /// Total size in bytes
    pub total_bytes: u64,
    /// Number of files
    pub file_count: usize,
    /// Size by category
    pub covers_bytes: u64,
    pub songs_bytes: u64,
    pub banners_bytes: u64,
    pub avatars_bytes: u64,
    pub vip_badges_bytes: u64,
    pub lyrics_bytes: u64,
    pub automix_bytes: u64,
    pub playlists_bytes: u64,
    pub root_bytes: u64,
}

#[derive(Debug, Clone, Copy)]
enum CacheCategory {
    Covers,
    Songs,
    Banners,
    Avatars,
    VipBadges,
    Lyrics,
    Automix,
    Playlists,
}

const CACHE_CATEGORIES: &[CacheCategory] = &[
    CacheCategory::Covers,
    CacheCategory::Songs,
    CacheCategory::Banners,
    CacheCategory::Avatars,
    CacheCategory::VipBadges,
    CacheCategory::Lyrics,
    CacheCategory::Automix,
    CacheCategory::Playlists,
];

impl CacheCategory {
    fn dir(self) -> PathBuf {
        match self {
            Self::Covers => covers_cache_dir(),
            Self::Songs => songs_cache_dir(),
            Self::Banners => banners_cache_dir(),
            Self::Avatars => avatars_cache_dir(),
            Self::VipBadges => vip_badges_cache_dir(),
            Self::Lyrics => lyrics_cache_dir(),
            Self::Automix => automix_cache_dir(),
            Self::Playlists => playlists_cache_dir(),
        }
    }
}

/// Get all cache directories from the single category registry.
fn cache_directories() -> impl Iterator<Item = PathBuf> {
    CACHE_CATEGORIES.iter().copied().map(CacheCategory::dir)
}

fn is_cache_root_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    path.extension().is_some_and(|ext| ext == "tmp")
        || (name.starts_with("qrimage_") && name.ends_with(".png"))
}

fn collect_root_entries() -> Vec<CacheEntry> {
    let root = cache_dir();
    if !root.exists() {
        return Vec::new();
    }
    let Ok(read_dir) = fs::read_dir(root) else {
        return Vec::new();
    };
    read_dir
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() || !is_cache_root_file(&path) {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            Some(CacheEntry {
                path,
                size: metadata.len(),
                modified: metadata.modified().unwrap_or(UNIX_EPOCH),
            })
        })
        .collect()
}

fn collect_all_entries() -> Vec<CacheEntry> {
    let mut entries = Vec::new();
    for category in CACHE_CATEGORIES {
        let dir = category.dir();
        entries.extend(collect_entries(&dir));
    }
    entries.extend(collect_root_entries());
    entries
}

/// Collect all cache entries from a directory
fn collect_entries(dir: &PathBuf) -> Vec<CacheEntry> {
    let mut entries = Vec::new();

    if !dir.exists() {
        return entries;
    }

    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            warn!("Failed to read cache directory {:?}: {}", dir, e);
            return entries;
        }
    };

    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let metadata = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };

        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);

        entries.push(CacheEntry {
            path,
            size: metadata.len(),
            modified,
        });
    }

    entries
}

/// Calculate cache statistics
pub fn calculate_cache_stats() -> CacheStats {
    let mut stats = CacheStats::default();

    for category in CACHE_CATEGORIES {
        let entries = collect_entries(&category.dir());
        stats.file_count += entries.len();
        let bytes = entries.iter().map(|entry| entry.size).sum::<u64>();
        match category {
            CacheCategory::Covers => stats.covers_bytes = bytes,
            CacheCategory::Songs => stats.songs_bytes = bytes,
            CacheCategory::Banners => stats.banners_bytes = bytes,
            CacheCategory::Avatars => stats.avatars_bytes = bytes,
            CacheCategory::VipBadges => stats.vip_badges_bytes = bytes,
            CacheCategory::Lyrics => stats.lyrics_bytes = bytes,
            CacheCategory::Automix => stats.automix_bytes = bytes,
            CacheCategory::Playlists => stats.playlists_bytes = bytes,
        }
    }

    for entry in collect_root_entries() {
        stats.root_bytes += entry.size;
        stats.file_count += 1;
    }

    stats.total_bytes = stats.covers_bytes
        + stats.songs_bytes
        + stats.banners_bytes
        + stats.avatars_bytes
        + stats.vip_badges_bytes
        + stats.lyrics_bytes
        + stats.automix_bytes
        + stats.playlists_bytes;
    stats.total_bytes += stats.root_bytes;

    stats
}

/// Clear all cache
pub fn clear_all_cache() -> ClearResult {
    let mut result = ClearResult::default();

    for dir in cache_directories() {
        if !dir.exists() {
            continue;
        }

        let entries = collect_entries(&dir);
        for entry in entries {
            match fs::remove_file(&entry.path) {
                Ok(_) => {
                    result.files_deleted += 1;
                    result.bytes_freed += entry.size;
                }
                Err(e) => {
                    warn!("Failed to delete cache file {:?}: {}", entry.path, e);
                    result.errors += 1;
                }
            }
        }
    }
    for entry in collect_root_entries() {
        match fs::remove_file(&entry.path) {
            Ok(_) => {
                result.files_deleted += 1;
                result.bytes_freed += entry.size;
            }
            Err(e) => {
                warn!("Failed to delete cache root file {:?}: {}", entry.path, e);
                result.errors += 1;
            }
        }
    }

    info!(
        "Cache cleared: {} files deleted, {} MB freed, {} errors",
        result.files_deleted,
        result.bytes_freed / (1024 * 1024),
        result.errors
    );

    result
}

/// Files touched more recently than this are never evicted: they are either
/// still being written (temp files) or belong to the track that is playing or
/// preloading, whose mtime is refreshed by [`touch_cache_entry`] on every hit.
const EVICTION_GRACE: Duration = Duration::from_secs(10 * 60);

/// Mark a cache entry (and its audio manifest, if any) as recently used so
/// size-limit eviction behaves as LRU rather than oldest-written-first.
pub fn touch_cache_entry(path: &Path) {
    let now = SystemTime::now();
    for target in [path.to_path_buf(), audio_manifest_path(path)] {
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&target) {
            let _ = file.set_modified(now);
        }
    }
}

/// Enforce cache size limit by deleting least recently used files
///
/// Returns the number of bytes freed
pub fn enforce_cache_limit(max_cache_mb: u64) -> ClearResult {
    evict_entries(
        collect_all_entries(),
        max_cache_mb.saturating_mul(1024 * 1024),
        SystemTime::now(),
    )
}

fn evict_entries(all_entries: Vec<CacheEntry>, max_bytes: u64, now: SystemTime) -> ClearResult {
    let mut result = ClearResult::default();
    // Calculate current total size
    let current_size: u64 = all_entries.iter().map(|e| e.size).sum();

    if current_size <= max_bytes {
        debug!(
            "Cache size {} MB is within limit {} MB",
            current_size / (1024 * 1024),
            max_bytes / (1024 * 1024)
        );
        return result;
    }

    // Audio manifests are evicted together with their data file; evicting a
    // manifest alone would silently invalidate a still-present audio file.
    let manifests: HashMap<PathBuf, CacheEntry> = all_entries
        .iter()
        .filter(|entry| is_manifest_path(&entry.path))
        .map(|entry| (entry.path.clone(), entry.clone()))
        .collect();
    let mut grouped: HashMap<PathBuf, Vec<CacheEntry>> = HashMap::new();
    for entry in all_entries.iter().filter(|e| !is_manifest_path(&e.path)) {
        let manifest_path = audio_manifest_path(&entry.path);
        let key = if manifests.contains_key(&manifest_path) {
            manifest_path
        } else {
            entry.path.clone()
        };
        grouped.entry(key).or_default().push(entry.clone());
    }
    for (path, manifest) in manifests {
        // Append the sidecar last, including when several extensions share it.
        grouped.entry(path).or_default().push(manifest);
    }
    let mut groups: Vec<_> = grouped
        .into_values()
        .map(|group| {
            (
                group.iter().map(|entry| entry.modified).max().unwrap(),
                group,
            )
        })
        .collect();

    // Least recently used first
    groups.sort_by_key(|(recency, _)| *recency);

    let mut freed: u64 = 0;
    let target_free = current_size - max_bytes;

    // Delete least recently used files until we're under the limit
    for (recency, group) in groups {
        if freed >= target_free {
            break;
        }
        if now.duration_since(recency).unwrap_or_default() < EVICTION_GRACE {
            continue;
        }
        // A hit after the directory scan still receives the full grace period.
        if group.iter().any(|entry| {
            fs::metadata(&entry.path)
                .and_then(|meta| meta.modified())
                .is_ok_and(|modified| {
                    now.duration_since(modified).unwrap_or_default() < EVICTION_GRACE
                })
        }) {
            continue;
        }

        for entry in group {
            match fs::remove_file(&entry.path) {
                Ok(_) => {
                    freed += entry.size;
                    result.files_deleted += 1;
                    result.bytes_freed += entry.size;
                }
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        continue;
                    }
                    warn!("Failed to delete cache file {:?}: {}", entry.path, e);
                    result.errors += 1;
                    // Never invalidate remaining audio when deleting its data
                    // failed (for example because Windows still has it open).
                    break;
                }
            }
        }
    }

    info!(
        "Cache cleanup: {} files deleted, {} MB freed (target was {} MB)",
        result.files_deleted,
        result.bytes_freed / (1024 * 1024),
        target_free / (1024 * 1024)
    );

    result
}

/// Result of a cache clear operation
#[derive(Debug, Clone, Default)]
pub struct ClearResult {
    pub files_deleted: usize,
    pub bytes_freed: u64,
    pub errors: usize,
}

impl ClearResult {
    /// Get bytes freed in megabytes
    pub fn mb_freed(&self) -> u64 {
        self.bytes_freed / (1024 * 1024)
    }
}

/// Clean up orphan .tmp files from incomplete downloads
///
/// This should be called at application startup to remove any temp files
/// left behind from interrupted downloads.
pub fn cleanup_temp_files(download_dir: Option<&Path>) -> ClearResult {
    cleanup_temp_files_before(download_dir, SystemTime::now())
}

pub fn cleanup_temp_files_before(download_dir: Option<&Path>, cutoff: SystemTime) -> ClearResult {
    let mut result = ClearResult::default();

    // Clean cache directories
    for dir in cache_directories() {
        cleanup_temp_files_in_dir(&dir, false, cutoff, &mut result);
    }
    cleanup_temp_files_in_dir(&cache_dir(), false, cutoff, &mut result);

    // The download directory is user-visible, so only remove temp files that
    // were created by `unique_temp_path`, never arbitrary user `.tmp` files.
    if let Some(download_dir) = download_dir {
        cleanup_temp_files_in_dir(download_dir, true, cutoff, &mut result);
    }

    if result.files_deleted > 0 {
        info!(
            "Temp file cleanup: {} files deleted, {} bytes freed",
            result.files_deleted, result.bytes_freed
        );
    }

    result
}

/// Whether `name` matches the `.{name}.{pid}.{nonce}.{counter}.tmp` format
/// produced by [`unique_temp_path`].
fn is_app_temp_file_name(name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix('.')
        .and_then(|value| value.strip_suffix(".tmp"))
    else {
        return false;
    };
    let mut parts = stem.rsplitn(4, '.');
    let numeric = |part: Option<&str>| {
        part.is_some_and(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
    };
    numeric(parts.next())
        && numeric(parts.next())
        && numeric(parts.next())
        && parts.next().is_some_and(|value| !value.is_empty())
}

fn cleanup_temp_files_in_dir(
    dir: &Path,
    app_temp_only: bool,
    cutoff: SystemTime,
    result: &mut ClearResult,
) {
    if !dir.exists() {
        return;
    }

    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            warn!("Failed to read directory {:?}: {}", dir, e);
            return;
        }
    };

    let root = !app_temp_only && dir == cache_dir();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let is_tmp = if app_temp_only {
            path.file_name()
                .and_then(|value| value.to_str())
                .is_some_and(is_app_temp_file_name)
        } else {
            path.extension().map(|e| e == "tmp").unwrap_or(false)
        };
        let is_qr = root
            && path
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.starts_with("qrimage_") && name.ends_with(".png"));
        if is_tmp || is_qr {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_file() || !metadata.modified().is_ok_and(|time| time < cutoff) {
                continue;
            }
            let size = metadata.len();
            match fs::remove_file(&path) {
                Ok(_) => {
                    info!("Cleaned up orphan temp file: {:?} ({} bytes)", path, size);
                    result.files_deleted += 1;
                    result.bytes_freed += size;
                }
                Err(e) => {
                    warn!("Failed to delete temp file {:?}: {}", path, e);
                    result.errors += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_temp_name_matches_unique_temp_path_only() {
        let generated = unique_temp_path(Path::new("dir/Song - Artist.flac"));
        let name = generated.file_name().unwrap().to_str().unwrap();
        assert!(is_app_temp_file_name(name));
        assert!(!is_app_temp_file_name("user-notes.tmp"));
        assert!(!is_app_temp_file_name(".hidden.tmp"));
        assert!(!is_app_temp_file_name(".song.flac.12.ab.3.tmp"));
    }

    fn test_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rustle-cache-{label}-{nonce}"));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn eviction_entry(path: &Path) -> CacheEntry {
        let metadata = fs::metadata(path).unwrap();
        CacheEntry {
            path: path.to_owned(),
            size: metadata.len(),
            modified: metadata.modified().unwrap(),
        }
    }

    #[test]
    fn download_cleanup_preserves_unrelated_user_temp_files() {
        let root = test_root("user-temp-cleanup");
        let user_file = root.join("notes.tmp");
        let app_file = unique_temp_path(&root.join("song.flac"));
        fs::write(&user_file, b"user content").unwrap();
        fs::write(&app_file, b"incomplete").unwrap();
        let mut result = ClearResult::default();
        cleanup_temp_files_in_dir(&root, true, UNIX_EPOCH, &mut result);
        assert!(app_file.exists());
        cleanup_temp_files_in_dir(
            &root,
            true,
            SystemTime::now() + Duration::from_secs(2),
            &mut result,
        );
        assert_eq!(result.files_deleted, 1);
        assert_eq!(fs::read(&user_file).unwrap(), b"user content");
        assert!(!app_file.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_audio_deletion_preserves_its_manifest() {
        let root = test_root("eviction-failure");
        let audio = root.join("7.flac");
        // A directory reliably makes remove_file fail on every platform,
        // without changing permissions or depending on open-handle semantics.
        fs::create_dir(&audio).unwrap();
        let manifest = audio_manifest_path(&audio);
        fs::write(&manifest, b"manifest").unwrap();
        let result = evict_entries(
            vec![eviction_entry(&audio), eviction_entry(&manifest)],
            0,
            SystemTime::now() + EVICTION_GRACE + Duration::from_secs(1),
        );
        assert_eq!(result.errors, 1);
        assert_eq!(result.files_deleted, 0);
        assert!(manifest.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_manifest_is_deleted_once_after_all_audio_extensions() {
        let root = test_root("eviction-extensions");
        let first = root.join("7.flac");
        let second = root.join("7.mp3");
        let manifest = audio_manifest_path(&first);
        for path in [&first, &second, &manifest] {
            fs::write(path, b"cache").unwrap();
        }
        let result = evict_entries(
            [&first, &second, &manifest]
                .map(|path| eviction_entry(path))
                .to_vec(),
            0,
            SystemTime::now() + EVICTION_GRACE + Duration::from_secs(1),
        );
        assert_eq!(result.errors, 0);
        assert_eq!(result.files_deleted, 3);
        assert_eq!(result.bytes_freed, 15);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn later_maintenance_evicts_entries_after_the_grace_expires() {
        let root = test_root("eviction-retry");
        let audio = root.join("7.flac");
        let manifest = audio_manifest_path(&audio);
        fs::write(&audio, b"audio").unwrap();
        fs::write(&manifest, b"manifest").unwrap();
        let entries = vec![eviction_entry(&audio), eviction_entry(&manifest)];
        let now = SystemTime::now();
        assert_eq!(evict_entries(entries.clone(), 0, now).files_deleted, 0);
        let retry = evict_entries(entries, 0, now + EVICTION_GRACE + Duration::from_secs(1));
        assert_eq!(retry.files_deleted, 2);
        assert!(!audio.exists());
        assert!(!manifest.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_cache_hit_after_the_scan_preserves_the_whole_group() {
        let root = test_root("eviction-hit");
        let audio = root.join("7.flac");
        let manifest = audio_manifest_path(&audio);
        let old = SystemTime::now() - EVICTION_GRACE - Duration::from_secs(5);
        for path in [&audio, &manifest] {
            fs::write(path, b"cache").unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let entries = vec![eviction_entry(&audio), eviction_entry(&manifest)];
        touch_cache_entry(&audio);
        assert_eq!(
            evict_entries(entries, 0, SystemTime::now()).files_deleted,
            0
        );
        assert!(audio.exists());
        assert!(manifest.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unique_temp_paths_are_distinct_and_scoped_to_destination() {
        let root = test_root("temp");
        let destination = root.join("songs").join("42_standard.mp3");
        let first = unique_temp_path(&destination);
        let second = unique_temp_path(&destination);
        assert_ne!(first, second);
        assert_eq!(first.parent(), destination.parent());
        assert_eq!(
            first.extension().and_then(|value| value.to_str()),
            Some("tmp")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn publish_reuses_matching_destination_and_replaces_conflicting_one() {
        let root = test_root("publish");
        let destination = root.join("audio.mp3");
        fs::write(&destination, b"old").unwrap();

        let temp = unique_temp_path(&destination);
        fs::write(&temp, b"new").unwrap();
        assert_eq!(
            publish_or_reuse(&temp, &destination, Some(3)).unwrap(),
            PublishResult::Reused
        );
        assert_eq!(fs::read(&destination).unwrap(), b"old");
        assert!(!temp.exists());

        let temp = unique_temp_path(&destination);
        fs::write(&temp, b"newer").unwrap();
        assert_eq!(
            publish_or_reuse(&temp, &destination, Some(5)).unwrap(),
            PublishResult::Published
        );
        assert_eq!(fs::read(&destination).unwrap(), b"newer");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn publish_without_expected_size_compares_the_temporary_file_size() {
        let root = test_root("publish-derived-size");
        let destination = root.join("image.bin");
        fs::write(&destination, b"old").unwrap();

        let temp = unique_temp_path(&destination);
        fs::write(&temp, b"newer").unwrap();
        assert_eq!(
            publish_or_reuse(&temp, &destination, None).unwrap(),
            PublishResult::Published
        );
        assert_eq!(fs::read(&destination).unwrap(), b"newer");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn publish_rejects_a_temporary_file_with_the_wrong_size() {
        let root = test_root("publish-size-mismatch");
        let destination = root.join("audio.bin");
        let temp = unique_temp_path(&destination);
        fs::write(&temp, b"short").unwrap();

        assert_eq!(
            publish_or_reuse(&temp, &destination, Some(10))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
        assert!(!temp.exists());
        assert!(!destination.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn publish_replace_updates_same_sized_mutable_cache() {
        let root = test_root("replace");
        let destination = root.join("mutable.json");
        fs::write(&destination, b"old").unwrap();
        let temp = unique_temp_path(&destination);
        fs::write(&temp, b"new").unwrap();

        publish_replace(&temp, &destination).unwrap();

        assert_eq!(fs::read(&destination).unwrap(), b"new");
        assert!(!temp.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn audio_manifest_is_the_fallback_when_api_size_is_unknown() {
        let root = test_root("manifest");
        let path = root.join("7_lossless.flac");
        fs::write(&path, b"audio").unwrap();
        assert!(!is_audio_cache_complete(
            &path,
            7,
            NcmQualityLevel::Lossless,
            None
        ));
        write_audio_manifest(&path, 7, NcmQualityLevel::Lossless, 5, "flac").unwrap();
        assert!(is_audio_cache_complete(
            &path,
            7,
            NcmQualityLevel::Lossless,
            None
        ));
        assert!(!is_audio_cache_complete(
            &path,
            7,
            NcmQualityLevel::Lossless,
            Some(4)
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn matching_size_does_not_override_a_wrong_or_corrupt_audio_manifest() {
        let root = test_root("manifest-identity");
        let path = root.join("7_lossless.flac");
        fs::write(&path, b"audio").unwrap();
        write_audio_manifest(&path, 8, NcmQualityLevel::Lossless, 5, "flac").unwrap();
        assert!(!is_audio_cache_complete(
            &path,
            7,
            NcmQualityLevel::Lossless,
            Some(5)
        ));
        fs::write(audio_manifest_path(&path), b"broken").unwrap();
        assert!(!is_audio_cache_complete(
            &path,
            7,
            NcmQualityLevel::Lossless,
            Some(5)
        ));
        fs::remove_file(audio_manifest_path(&path)).unwrap();
        assert!(is_audio_cache_complete(
            &path,
            7,
            NcmQualityLevel::Lossless,
            Some(5)
        ));
        let _ = fs::remove_dir_all(root);
    }
}
