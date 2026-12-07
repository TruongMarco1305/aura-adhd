//! What the child did (steps, activities, calm sessions…): stars now, the weekly report later.
use crate::{bad_request, ApiError, AuthUser};
use axum::extract::State;
use axum::Json;
use shared::{EventKind, EventReq, Stars};
use sqlx::PgPool;

/// The app sends at most ~50 KB per batch; this caps a hand-made request.
const MAX_BATCH: usize = 500;
/// How far back a device clock may date an event that was waiting offline.
const MAX_AGE_SECS: i64 = 30 * 86_400;

/// A batch of events from the app's outbox. Events whose `client_event_id` was already stored are skipped.
pub async fn post(State(db): State<PgPool>, user: AuthUser, Json(batch): Json<Vec<EventReq>>) -> Result<Json<Stars>, ApiError> {
    if batch.len() > MAX_BATCH {
        return Err(bad_request("Quá nhiều sự kiện trong một lần gửi"));
    }
    for e in &batch {
        if e.detail.chars().count() > 200 {
            return Err(bad_request("Nội dung sự kiện tối đa 200 ký tự"));
        }
        if e.client_event_id.as_ref().is_some_and(|id| id.is_empty() || id.len() > 64) {
            return Err(bad_request("Mã sự kiện không hợp lệ"));
        }
    }
    let now: i64 = sqlx::query_scalar("SELECT unixepoch()").fetch_one(&db).await?;
    let mut tx = db.begin().await?;
    for e in &batch {
        // A wrong device clock can't put events in the future or far in the past.
        let at = e.created_at.map_or(now, |t| t.clamp(now - MAX_AGE_SECS, now));
        sqlx::query("INSERT INTO events (user_id, kind, detail, client_event_id, created_at) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING")
            .bind(user.id)
            .bind(e.kind.as_str())
            .bind(e.detail.trim())
            .bind(&e.client_event_id)
            .bind(at)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(count_stars(&db, user.id).await?))
}

pub async fn stars(State(db): State<PgPool>, user: AuthUser) -> Result<Json<Stars>, ApiError> {
    Ok(Json(count_stars(&db, user.id).await?))
}

async fn count_stars(db: &PgPool, user_id: i64) -> Result<Stars, ApiError> {
    let counts: Vec<(String, i64)> =
        sqlx::query_as("SELECT kind, count(*) FROM events WHERE user_id = $1 GROUP BY kind").bind(user_id).fetch_all(db).await?;
    let stars = counts
        .iter()
        .filter_map(|(kind, n)| EventKind::ALL.iter().find(|k| k.as_str() == kind).map(|k| k.stars() * *n as u32))
        .sum();
    Ok(Stars { stars })
}
