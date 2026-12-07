//! The device's own SQLite database: an outbox of events not yet on the server, and the last answer
//! to every GET, so the child's screens work offline (REQ-08, REQ-10, NFR-REL-01).
use shared::EventReq;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};
use std::path::PathBuf;
use tokio::sync::OnceCell;

static DB: OnceCell<Option<SqlitePool>> = OnceCell::const_new();

fn path() -> PathBuf {
    if cfg!(target_os = "android") {
        // The app's private files dir; the package id is `identifier` in Dioxus.toml.
        PathBuf::from("/data/data/com.aura.app/files/aura-local.db")
    } else if cfg!(target_os = "ios") {
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Application Support/aura-local.db")
    } else {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".aura-local.db")
    }
}

/// `None` if the database can't be opened: the app then works online-only instead of failing.
async fn db() -> Option<&'static SqlitePool> {
    DB.get_or_init(|| async {
        let path = path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let opts = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
        let open = async {
            let pool = SqlitePool::connect_with(opts).await?;
            sqlx::migrate!().run(&pool).await?;
            Ok::<_, Box<dyn std::error::Error>>(pool)
        };
        open.await.map_err(|e| eprintln!("AURA local db {}: {e}", path.display())).ok()
    })
    .await
    .as_ref()
}

pub async fn cache_get(key: &str) -> Option<String> {
    sqlx::query_scalar("SELECT json FROM cache WHERE key = ?").bind(key).fetch_optional(db().await?).await.ok().flatten()
}

pub async fn cache_put(key: &str, json: &str) {
    if let Some(db) = db().await {
        let _ = sqlx::query("INSERT INTO cache (key, json) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET json = excluded.json")
            .bind(key)
            .bind(json)
            .execute(db)
            .await;
    }
}

pub async fn cache_remove(key: &str) {
    if let Some(db) = db().await {
        let _ = sqlx::query("DELETE FROM cache WHERE key = ?").bind(key).execute(db).await;
    }
}

/// Learned bigram counts: (prev card, next card) → times said.
pub async fn aac_pairs() -> std::collections::HashMap<(i64, i64), u32> {
    let Some(db) = db().await else { return Default::default() };
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as("SELECT prev, next, count FROM aac_pairs").fetch_all(db).await.unwrap_or_default();
    rows.into_iter().map(|(p, n, c)| ((p, n), c as u32)).collect()
}

/// Counts each neighbouring pair of a sentence the child said aloud.
pub async fn add_aac_sentence(ids: &[i64]) {
    let Some(db) = db().await else { return };
    for w in ids.windows(2) {
        let _ = sqlx::query("INSERT INTO aac_pairs (prev, next) VALUES (?, ?) ON CONFLICT(prev, next) DO UPDATE SET count = count + 1")
            .bind(w[0])
            .bind(w[1])
            .execute(db)
            .await;
    }
}

/// Stores the event on the device first; it reaches the server on the next sync.
/// Returns false only if the database is unavailable (the caller then sends it directly).
pub async fn enqueue(event: &EventReq) -> bool {
    let (Some(db), Some(id)) = (db().await, event.client_event_id.as_deref()) else { return false };
    let body = serde_json::to_string(event).expect("event serializes");
    sqlx::query("INSERT OR IGNORE INTO outbox (client_event_id, body) VALUES (?, ?)").bind(id).bind(body).execute(db).await.is_ok()
}

/// Oldest waiting events, as many as fit in `max_bytes` of JSON (NFR-RES-03: 50 KB batches).
pub async fn outbox_batch(max_bytes: usize) -> Vec<EventReq> {
    let Some(db) = db().await else { return vec![] };
    let rows: Vec<String> = sqlx::query_scalar("SELECT body FROM outbox ORDER BY created_at, rowid LIMIT 500").fetch_all(db).await.unwrap_or_default();
    take_within(rows, max_bytes).iter().filter_map(|b| serde_json::from_str(b).ok()).collect()
}

/// The first rows whose total size stays within `max_bytes` (always at least one, so a big row can't block the queue).
fn take_within(rows: Vec<String>, max_bytes: usize) -> Vec<String> {
    let mut used = 0;
    rows.into_iter()
        .enumerate()
        .take_while(|(i, r)| {
            used += r.len() + 1;
            *i == 0 || used <= max_bytes
        })
        .map(|(_, r)| r)
        .collect()
}

pub async fn outbox_remove(events: &[EventReq]) {
    let Some(db) = db().await else { return };
    for id in events.iter().filter_map(|e| e.client_event_id.as_deref()) {
        let _ = sqlx::query("DELETE FROM outbox WHERE client_event_id = ?").bind(id).execute(db).await;
    }
}

/// Stars the waiting events will earn, shown before the server has counted them.
pub async fn pending_stars() -> u32 {
    outbox_batch(usize::MAX).await.iter().map(|e| e.kind.stars()).sum()
}

const OWNER_KEY: &str = "device:owner";

/// Called on every sign-in: if the data on the device belongs to another account, forget it first.
pub async fn claim(email: String) {
    if cache_get(OWNER_KEY).await.as_deref() != Some(email.as_str()) {
        clear().await;
        cache_put(OWNER_KEY, &email).await;
    }
}

/// Forgets everything (sign out): the next account must not see this one's cache or send its events.
pub async fn clear() {
    if let Some(db) = db().await {
        let _ = sqlx::query("DELETE FROM outbox").execute(db).await;
        let _ = sqlx::query("DELETE FROM cache").execute(db).await;
        let _ = sqlx::query("DELETE FROM aac_pairs").execute(db).await;
    }
}

#[cfg(test)]
mod tests {
    use super::take_within;

    #[test]
    fn batches_stop_at_the_size_limit_but_never_starve() {
        let rows = |n: usize, len: usize| (0..n).map(|_| "x".repeat(len)).collect::<Vec<_>>();
        assert_eq!(take_within(rows(10, 9), 50).len(), 5); // 10 bytes each with the separator
        assert_eq!(take_within(rows(3, 100), 50).len(), 1);
        assert!(take_within(vec![], 50).is_empty());
    }
}
