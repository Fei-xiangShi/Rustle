//! Queue operations

use crate::database::StorageResult as Result;
use sqlx::{Pool, QueryBuilder, Sqlite, SqliteConnection};

use crate::database::{DbPlaybackState, DbSong};

/// Clear the current queue
pub async fn clear_queue(pool: &Pool<Sqlite>) -> Result<()> {
    sqlx::query("DELETE FROM queue").execute(pool).await?;
    Ok(())
}

/// Clear the current queue (transaction version)
pub async fn clear_queue_tx(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("DELETE FROM queue").execute(&mut *conn).await?;
    Ok(())
}

/// Set queue from a list of song ids (transaction version)
pub async fn set_queue_tx(
    conn: &mut SqliteConnection,
    song_ids: &[i64],
    source_playlist_id: Option<i64>,
) -> Result<()> {
    clear_queue_tx(conn).await?;

    const BATCH: usize = 250;
    for (batch, ids) in song_ids.chunks(BATCH).enumerate() {
        let mut query = QueryBuilder::<Sqlite>::new(
            "INSERT INTO queue (song_id, position, source_playlist_id) ",
        );
        query.push_values(ids.iter().enumerate(), |mut row, (index, id)| {
            row.push_bind(*id)
                .push_bind((batch * BATCH + index) as i64)
                .push_bind(source_playlist_id);
        });
        query
            .build()
            .persistent(ids.len() == BATCH)
            .execute(&mut *conn)
            .await?;
    }

    Ok(())
}

#[derive(sqlx::FromRow)]
struct QueueRow {
    position: i64,
    stored_count: i64,
    #[sqlx(flatten)]
    song: DbSong,
}

pub async fn get_queue(
    conn: &mut SqliteConnection,
    state: Option<&mut DbPlaybackState>,
) -> Result<Vec<DbSong>> {
    let rows = sqlx::query_as::<_, QueueRow>(
        r#"
        SELECT q.position, (SELECT COUNT(*) FROM queue) AS stored_count, s.* FROM songs s
        INNER JOIN queue q ON s.id = q.song_id
        WHERE s.is_missing = 0
        ORDER BY q.position
        "#,
    )
    .fetch_all(conn)
    .await?;

    if let Some(state) = state {
        state.queue_matches_storage = rows
            .first()
            .is_some_and(|row| row.stored_count == rows.len() as i64)
            && rows
                .iter()
                .enumerate()
                .all(|(index, row)| row.position == index as i64);
        let index = rows.iter().position(|row| {
            row.position == state.queue_position
                && state.current_song_id.is_none_or(|id| row.song.id == id)
        });
        let index = index.or_else(|| {
            let saved_id = state.current_song_id?;
            if state.playback_origin.is_some() {
                return None;
            }
            rows.iter().position(|row| row.song.id == saved_id)
        });
        state.queue_position = index.map_or(-1, |index| index as i64);
        if !state.queue_matches_storage
            && let Some(encoded) = state.queue_origins.as_deref()
            && let Ok(origins) = serde_json::from_str::<Vec<serde_json::Value>>(encoded)
        {
            let visible = rows
                .iter()
                .map(|row| origins.get(row.position as usize))
                .collect::<Option<Vec<_>>>();
            state.queue_origins = visible.and_then(|values| serde_json::to_string(&values).ok());
        }
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut song = row.song;
            if let Some(id) = song
                .file_path
                .strip_prefix("ncm://")
                .and_then(|value| value.parse::<i64>().ok())
                .filter(|id| *id > 0)
            {
                song.id = -id;
            }
            song
        })
        .collect())
}

/// Remove song from queue by position
pub async fn remove_from_queue(pool: &Pool<Sqlite>, position: i64) -> Result<()> {
    sqlx::query("DELETE FROM queue WHERE position = ?")
        .bind(position)
        .execute(pool)
        .await?;

    // Reorder remaining items
    sqlx::query("UPDATE queue SET position = position - 1 WHERE position > ?")
        .bind(position)
        .execute(pool)
        .await?;

    Ok(())
}
