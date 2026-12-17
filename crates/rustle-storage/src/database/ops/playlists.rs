//! Playlist CRUD operations

use crate::database::StorageResult as Result;
use sqlx::{Pool, Sqlite};

use super::current_timestamp;
use crate::database::{DbPlaylist, DbPlaylistSongWithDate, DbSong, NewPlaylist};

/// Create a new playlist
pub async fn create_playlist(pool: &Pool<Sqlite>, playlist: NewPlaylist) -> Result<i64> {
    let now = current_timestamp();

    let result = sqlx::query(
        "INSERT INTO playlists (name, description, cover_path, is_smart, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&playlist.name)
    .bind(&playlist.description)
    .bind(&playlist.cover_path)
    .bind(playlist.is_smart)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;

    Ok(result.last_insert_rowid())
}

/// Get all playlists
pub async fn get_all_playlists(pool: &Pool<Sqlite>) -> Result<Vec<DbPlaylist>> {
    let playlists = sqlx::query_as::<_, DbPlaylist>("SELECT * FROM playlists ORDER BY name")
        .fetch_all(pool)
        .await?;
    Ok(playlists)
}

/// Get playlist by id
pub async fn get_playlist(pool: &Pool<Sqlite>, id: i64) -> Result<Option<DbPlaylist>> {
    let playlist = sqlx::query_as::<_, DbPlaylist>("SELECT * FROM playlists WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(playlist)
}

/// Add song to playlist
pub async fn add_song_to_playlist(
    pool: &Pool<Sqlite>,
    playlist_id: i64,
    song_id: i64,
) -> Result<bool> {
    let now = current_timestamp();

    let mut tx = pool.begin().await?;
    let inserted = insert_membership(&mut tx, playlist_id, song_id, now).await?;
    tx.commit().await?;
    Ok(inserted)
}

async fn insert_membership(
    connection: &mut sqlx::SqliteConnection,
    playlist_id: i64,
    song_id: i64,
    now: i64,
) -> Result<bool> {
    let inserted=sqlx::query(
        "INSERT INTO playlist_songs (playlist_id, song_id, position, added_at)
         VALUES (?, ?, (SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_songs WHERE playlist_id = ?), ?)
         ON CONFLICT(playlist_id, song_id) DO NOTHING"
    ).bind(playlist_id).bind(song_id).bind(playlist_id).bind(now).execute(&mut *connection).await?.rows_affected()!=0;
    if inserted {
        sqlx::query("UPDATE playlists SET updated_at = ? WHERE id = ?")
            .bind(now)
            .bind(playlist_id)
            .execute(connection)
            .await?;
    }
    Ok(inserted)
}

pub async fn move_watched_song(
    pool: &Pool<Sqlite>,
    old_path: &str,
    new_path: &str,
    old_id: i64,
    new_id: i64,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let now = current_timestamp();
    let song_id=sqlx::query_scalar::<_,i64>("UPDATE songs SET file_path = ?, last_modified = ?, is_missing = 0 WHERE file_path = ? RETURNING id").bind(new_path).bind(now).bind(old_path).fetch_optional(&mut *tx).await?;
    let Some(song_id) = song_id else {
        return Ok(false);
    };
    insert_membership(&mut tx, new_id, song_id, now).await?;
    sqlx::query("DELETE FROM playlist_songs WHERE playlist_id = ? AND song_id = ?")
        .bind(old_id)
        .bind(song_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE playlists SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(old_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE watched_folders SET last_scanned = ? WHERE playlist_id IN (?, ?)")
        .bind(now)
        .bind(old_id)
        .bind(new_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Get songs in playlist
pub async fn get_playlist_songs(pool: &Pool<Sqlite>, playlist_id: i64) -> Result<Vec<DbSong>> {
    let songs = sqlx::query_as::<_, DbSong>(
        r#"
        SELECT s.* FROM songs s
        INNER JOIN playlist_songs ps ON s.id = ps.song_id
        WHERE ps.playlist_id = ? AND s.is_missing = 0
        ORDER BY ps.position
        "#,
    )
    .bind(playlist_id)
    .fetch_all(pool)
    .await?;
    Ok(songs)
}

/// Get songs in playlist with added_at date
pub async fn get_playlist_songs_with_date(
    pool: &Pool<Sqlite>,
    playlist_id: i64,
) -> Result<Vec<DbPlaylistSongWithDate>> {
    let songs = sqlx::query_as::<_, DbPlaylistSongWithDate>(
        r#"
        SELECT s.*, ps.added_at FROM songs s
        INNER JOIN playlist_songs ps ON s.id = ps.song_id
        WHERE ps.playlist_id = ? AND s.is_missing = 0
        ORDER BY ps.position
        "#,
    )
    .bind(playlist_id)
    .fetch_all(pool)
    .await?;
    Ok(songs)
}

pub async fn take_membership(
    pool: &Pool<Sqlite>,
    playlist_id: i64,
    song_id: i64,
) -> Result<Option<crate::database::RemovedMembership>> {
    let mut transaction = pool.begin().await?;
    let removed=sqlx::query_as("DELETE FROM playlist_songs WHERE playlist_id=? AND song_id=? RETURNING playlist_id,song_id,position,added_at").bind(playlist_id).bind(song_id).fetch_optional(&mut *transaction).await?;
    if removed.is_some() {
        sqlx::query("UPDATE playlists SET updated_at=? WHERE id=?")
            .bind(current_timestamp())
            .bind(playlist_id)
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await?;
    Ok(removed)
}

pub async fn restore_membership(
    pool: &Pool<Sqlite>,
    removed: crate::database::RemovedMembership,
) -> Result<bool> {
    let mut transaction = pool.begin().await?;
    let inserted=sqlx::query("INSERT INTO playlist_songs (playlist_id,song_id,position,added_at) VALUES (?,?,?,?) ON CONFLICT(playlist_id,song_id) DO NOTHING").bind(removed.playlist_id).bind(removed.song_id).bind(removed.position).bind(removed.added_at).execute(&mut *transaction).await?.rows_affected()!=0;
    if inserted {
        sqlx::query("UPDATE playlist_songs SET position=position+1 WHERE playlist_id=? AND song_id<>? AND position>=? AND EXISTS(SELECT 1 FROM playlist_songs WHERE playlist_id=? AND song_id<>? AND position=?)").bind(removed.playlist_id).bind(removed.song_id).bind(removed.position).bind(removed.playlist_id).bind(removed.song_id).bind(removed.position).execute(&mut *transaction).await?;
        sqlx::query("UPDATE playlists SET updated_at=? WHERE id=?")
            .bind(current_timestamp())
            .bind(removed.playlist_id)
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await?;
    Ok(inserted)
}

/// Delete playlist
pub async fn delete_playlist(pool: &Pool<Sqlite>, id: i64) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM watched_folders WHERE playlist_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let deleted = sqlx::query("DELETE FROM playlists WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(sqlx::Error::RowNotFound.into());
    }
    tx.commit().await?;
    Ok(())
}

/// Update playlist with all fields including cover
pub async fn update_playlist_full(
    pool: &Pool<Sqlite>,
    id: i64,
    name: &str,
    description: Option<&str>,
    cover_path: Option<&str>,
    watch_enabled: Option<bool>,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let now = current_timestamp();
    let updated=sqlx::query("UPDATE playlists SET name = ?, description = ?, cover_path = ?, updated_at = ? WHERE id = ?")
        .bind(name)
        .bind(description)
        .bind(cover_path)
        .bind(now)
        .bind(id)
        .execute(&mut *tx).await?;
    if updated.rows_affected() == 0 {
        return Err(sqlx::Error::RowNotFound.into());
    }
    if let Some(enabled) = watch_enabled {
        sqlx::query("UPDATE watched_folders SET enabled = ? WHERE playlist_id = ?")
            .bind(enabled)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
