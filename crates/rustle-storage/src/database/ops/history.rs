//! Play history operations

use crate::database::StorageResult as Result;
use sqlx::{Pool, Sqlite};

use super::current_timestamp;
use crate::database::DbSong;

/// Record a play event
/// For NCM songs (negative ID), first ensure the song exists in the database
pub async fn record_play(
    pool: &Pool<Sqlite>,
    song_id: i64,
    listened_secs: i64,
    completed: bool,
) -> Result<()> {
    let now = current_timestamp();

    // For NCM songs (negative ID), we need to find the actual database ID
    let actual_song_id = if song_id < 0 {
        let ncm_id = (-song_id) as u64;
        let file_path = format!("ncm://{}", ncm_id);

        // Try to find existing song by file_path
        let existing = sqlx::query_scalar::<_, i64>("SELECT id FROM songs WHERE file_path = ?")
            .bind(&file_path)
            .fetch_optional(pool)
            .await?;

        match existing {
            Some(id) => id,
            None => {
                // Song doesn't exist in DB yet, skip recording
                tracing::debug!("NCM song {} not in database, skipping play record", ncm_id);
                return Ok(());
            }
        }
    } else {
        song_id
    };

    sqlx::query(
        "INSERT INTO play_history (song_id, played_at, listened_secs, completed) VALUES (?, ?, ?, ?)",
    )
    .bind(actual_song_id)
    .bind(now)
    .bind(listened_secs)
    .bind(completed)
    .execute(pool)
    .await?;

    Ok(())
}

/// Get recently played songs (unique songs ordered by most recent play)
/// For NCM songs (file_path starts with "ncm://"), the ID is converted to negative
pub async fn get_recently_played(pool: &Pool<Sqlite>, limit: i64) -> Result<Vec<DbSong>> {
    const PAGE: usize = 256;
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut transaction = pool.begin().await?;
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    let mut cursor = (i64::MAX, i64::MAX);
    while ids.len() < limit {
        let rows = sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT h.played_at, h.id, h.song_id FROM play_history h
             JOIN songs s ON s.id = h.song_id
             WHERE (h.played_at, h.id) < (?, ?) AND s.is_missing = 0
             ORDER BY h.played_at DESC, h.id DESC LIMIT ?",
        )
        .bind(cursor.0)
        .bind(cursor.1)
        .bind(PAGE as i64)
        .fetch_all(&mut *transaction)
        .await?;
        let exhausted = rows.len() < PAGE;
        for (played_at, row_id, song_id) in rows {
            cursor = (played_at, row_id);
            if seen.insert(song_id) {
                ids.push(song_id);
                if ids.len() == limit {
                    break;
                }
            }
        }
        if exhausted {
            break;
        }
    }
    let mut songs = Vec::with_capacity(ids.len());
    for batch in ids.chunks(PAGE) {
        let mut query = sqlx::QueryBuilder::<Sqlite>::new("WITH recent(pos, song_id) AS (");
        query.push_values(batch.iter().enumerate(), |mut row, (pos, id)| {
            row.push_bind(pos as i64).push_bind(*id);
        });
        query.push(
            ") SELECT s.* FROM recent JOIN songs s ON s.id = recent.song_id ORDER BY recent.pos",
        );
        songs.extend(
            query
                .build_query_as::<DbSong>()
                .persistent(batch.len() == PAGE)
                .fetch_all(&mut *transaction)
                .await?,
        );
    }
    transaction.commit().await?;

    // Convert NCM song IDs to negative for consistency with the app
    for song in &mut songs {
        if song.file_path.starts_with("ncm://")
            && let Ok(ncm_id) = song.file_path.trim_start_matches("ncm://").parse::<i64>()
        {
            song.id = -ncm_id;
        }
    }

    Ok(songs)
}
