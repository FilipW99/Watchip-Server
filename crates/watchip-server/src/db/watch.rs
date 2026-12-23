//! Per-user watch progress.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::{AssertSqlSafe, SqlitePool};

use crate::util::now;

/// Portion of an item that counts as "watched".
const WATCHED_RATIO: f64 = 0.9;
/// Progress below this many seconds isn't worth resuming.
const MIN_RESUME_SECS: f64 = 30.0;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct WatchState {
    pub item_id: i64,
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    pub watched: bool,
    pub play_count: i64,
    pub last_watched_at: i64,
}

pub async fn for_items(
    pool: &SqlitePool,
    user_id: i64,
    item_ids: &[i64],
) -> sqlx::Result<HashMap<i64, WatchState>> {
    if item_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; item_ids.len()].join(",");
    let sql = format!(
        "SELECT item_id, position_secs, duration_secs, watched, play_count, last_watched_at
         FROM watch_state WHERE user_id = ? AND item_id IN ({placeholders})"
    );
    let mut query = sqlx::query_as::<_, WatchState>(AssertSqlSafe(sql)).bind(user_id);
    for id in item_ids {
        query = query.bind(id);
    }
    Ok(query
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|state| (state.item_id, state))
        .collect())
}

/// Records playback progress. Marks the item watched once most of it
/// played, or from `watched_from` on (where its end credits start).
pub async fn report_progress(
    pool: &SqlitePool,
    user_id: i64,
    item_id: i64,
    position_secs: f64,
    duration_secs: Option<f64>,
    watched_from: Option<f64>,
) -> sqlx::Result<WatchState> {
    let finished = duration_secs
        .filter(|d| *d > 0.0)
        .is_some_and(|d| position_secs >= d * WATCHED_RATIO)
        || watched_from.is_some_and(|from| from > 0.0 && position_secs >= from);
    let position = if finished || position_secs < MIN_RESUME_SECS {
        0.0
    } else {
        position_secs
    };
    let now = now();
    // play_count goes up once, when the item first crosses the watched mark.
    sqlx::query_as(
        "INSERT INTO watch_state (user_id, item_id, position_secs, duration_secs, watched, play_count, last_watched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)
         ON CONFLICT (user_id, item_id) DO UPDATE SET
            position_secs = excluded.position_secs,
            duration_secs = COALESCE(excluded.duration_secs, duration_secs),
            play_count = play_count + (CASE WHEN excluded.watched = 1 AND watched = 0 THEN 1 ELSE 0 END),
            watched = CASE WHEN excluded.watched = 1 THEN 1
                           WHEN excluded.position_secs > 0 THEN 0
                           ELSE watched END,
            last_watched_at = excluded.last_watched_at
         RETURNING item_id, position_secs, duration_secs, watched, play_count, last_watched_at",
    )
    .bind(user_id)
    .bind(item_id)
    .bind(position)
    .bind(duration_secs)
    .bind(finished)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// Marks an item (and, for shows and seasons, every episode below it) as
/// watched or unwatched.
pub async fn set_watched(
    pool: &SqlitePool,
    user_id: i64,
    item_id: i64,
    watched: bool,
) -> sqlx::Result<()> {
    let now = now();
    sqlx::query(
        "WITH RECURSIVE tree(id) AS (
            SELECT ?1
            UNION ALL
            SELECT i.id FROM items i JOIN tree t ON i.parent_id = t.id
         )
         INSERT INTO watch_state (user_id, item_id, position_secs, watched, play_count, last_watched_at)
         SELECT ?2, i.id, 0, ?3, ?3, ?4 FROM items i JOIN tree t ON t.id = i.id
         WHERE i.kind IN ('movie', 'episode')
         ON CONFLICT (user_id, item_id) DO UPDATE SET
            position_secs = 0,
            play_count = play_count + (CASE WHEN excluded.watched = 1 AND watched = 0 THEN 1 ELSE 0 END),
            watched = excluded.watched,
            last_watched_at = excluded.last_watched_at",
    )
    .bind(item_id)
    .bind(user_id)
    .bind(watched)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Items with resumable progress, most recent first.
pub async fn continue_watching(
    pool: &SqlitePool,
    user_id: i64,
    limit: i64,
) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar(
        "SELECT w.item_id FROM watch_state w JOIN items i ON i.id = w.item_id
         WHERE w.user_id = ? AND w.watched = 0 AND w.position_secs > 0
         ORDER BY w.last_watched_at DESC LIMIT ?",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// For each show the user is watching, the first unwatched episode after the
/// most recently watched one.
pub async fn next_up(pool: &SqlitePool, user_id: i64, limit: i64) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar(
        "WITH eps AS (
            SELECT e.id, sh.id AS show_id, s.season_number AS sn, e.episode_number AS en
            FROM items e
            JOIN items s ON s.id = e.parent_id
            JOIN items sh ON sh.id = s.parent_id
            WHERE e.kind = 'episode' AND s.season_number > 0
         ),
         last_watched AS (
            SELECT eps.show_id, eps.sn, eps.en, w.last_watched_at,
                   ROW_NUMBER() OVER (PARTITION BY eps.show_id ORDER BY w.last_watched_at DESC, eps.sn DESC, eps.en DESC) AS rn
            FROM watch_state w JOIN eps ON eps.id = w.item_id
            WHERE w.user_id = ?1 AND w.watched = 1
         )
         SELECT next_id FROM (
            SELECT (
                SELECT n.id FROM eps n
                LEFT JOIN watch_state nw ON nw.item_id = n.id AND nw.user_id = ?1
                WHERE n.show_id = lw.show_id
                  AND (n.sn > lw.sn OR (n.sn = lw.sn AND n.en > lw.en))
                  AND COALESCE(nw.watched, 0) = 0
                  AND COALESCE(nw.position_secs, 0) = 0
                ORDER BY n.sn, n.en LIMIT 1
            ) AS next_id,
            lw.last_watched_at AS watched_at
            FROM last_watched lw
            WHERE lw.rn = 1
         )
         WHERE next_id IS NOT NULL
         ORDER BY watched_at DESC
         LIMIT ?2",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Episode totals and watched counts for shows and seasons.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct EpisodeCounts {
    pub total: i64,
    pub watched: i64,
}

pub async fn episode_counts(
    pool: &SqlitePool,
    user_id: i64,
    parent_ids: &[i64],
) -> sqlx::Result<HashMap<i64, EpisodeCounts>> {
    let mut counts = HashMap::new();
    if parent_ids.is_empty() {
        return Ok(counts);
    }
    let placeholders = vec!["?"; parent_ids.len()].join(",");
    // Seasons count their episodes; shows count their seasons' episodes.
    let queries = [
        format!(
            "SELECT e.parent_id, COUNT(*), COALESCE(SUM(w.watched), 0)
             FROM items e LEFT JOIN watch_state w ON w.item_id = e.id AND w.user_id = ?
             WHERE e.kind = 'episode' AND e.parent_id IN ({placeholders})
             GROUP BY e.parent_id"
        ),
        format!(
            "SELECT s.parent_id, COUNT(*), COALESCE(SUM(w.watched), 0)
             FROM items s JOIN items e ON e.parent_id = s.id
             LEFT JOIN watch_state w ON w.item_id = e.id AND w.user_id = ?
             WHERE s.kind = 'season' AND s.parent_id IN ({placeholders})
             GROUP BY s.parent_id"
        ),
    ];
    for sql in &queries {
        let mut query =
            sqlx::query_as::<_, (i64, i64, i64)>(AssertSqlSafe(sql.as_str())).bind(user_id);
        for id in parent_ids {
            query = query.bind(id);
        }
        for (id, total, watched) in query.fetch_all(pool).await? {
            counts.insert(id, EpisodeCounts { total, watched });
        }
    }
    Ok(counts)
}
