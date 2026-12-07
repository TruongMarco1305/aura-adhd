//! Parent gate PIN: 4 digits, locked for 60 seconds after 5 wrong tries.
use crate::{bad_request, hash_secret, verify_secret, ApiError, AuthUser};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use shared::{PinReq, PinStatus};
use sqlx::PgPool;

pub const MAX_ATTEMPTS: i64 = shared::PIN_MAX_ATTEMPTS as i64;
pub const LOCK_SECS: i64 = shared::PIN_LOCK_SECS as i64;

fn check_format(pin: &str) -> Result<(), ApiError> {
    if pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(bad_request("Mã PIN gồm đúng 4 chữ số"))
    }
}

async fn load(db: &PgPool, user_id: i64) -> Result<PinStatus, ApiError> {
    let (has_pin, failures, locked_secs): (bool, i64, i64) = sqlx::query_as(
        "SELECT pin_hash IS NOT NULL, pin_failures, GREATEST(pin_locked_until - unixepoch(), 0) FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(db)
    .await?;
    Ok(PinStatus {
        has_pin,
        unlocked: false,
        attempts_left: (MAX_ATTEMPTS - failures).clamp(0, MAX_ATTEMPTS) as u8,
        locked_secs: locked_secs as u64,
    })
}

pub async fn status(State(db): State<PgPool>, user: AuthUser) -> Result<Json<PinStatus>, ApiError> {
    Ok(Json(load(&db, user.id).await?))
}

/// First-time setup only; an existing PIN is never overwritten here.
pub async fn set(State(db): State<PgPool>, user: AuthUser, Json(req): Json<PinReq>) -> Result<StatusCode, ApiError> {
    check_format(&req.pin)?;
    let hash = hash_secret(req.pin).await?;
    let done = sqlx::query("UPDATE users SET pin_hash = $1, pin_failures = 0 WHERE id = $2 AND pin_hash IS NULL")
        .bind(hash)
        .bind(user.id)
        .execute(&db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError(StatusCode::CONFLICT, "Mã PIN đã được tạo trước đó"));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn verify(State(db): State<PgPool>, user: AuthUser, Json(req): Json<PinReq>) -> Result<Json<PinStatus>, ApiError> {
    check_format(&req.pin)?;
    let current = load(&db, user.id).await?;
    if !current.has_pin {
        return Err(ApiError(StatusCode::CONFLICT, "Chưa tạo mã PIN"));
    }
    if current.locked_secs > 0 {
        return Ok(Json(current));
    }

    // Count the attempt before checking, so parallel guesses can't get past the limit.
    let (attempt, hash): (i64, String) =
        sqlx::query_as("UPDATE users SET pin_failures = pin_failures + 1 WHERE id = $1 RETURNING pin_failures, pin_hash")
            .bind(user.id)
            .fetch_one(&db)
            .await?;

    if attempt <= MAX_ATTEMPTS && verify_secret(req.pin, hash).await {
        sqlx::query("UPDATE users SET pin_failures = 0 WHERE id = $1").bind(user.id).execute(&db).await?;
        return Ok(Json(PinStatus { has_pin: true, unlocked: true, attempts_left: MAX_ATTEMPTS as u8, locked_secs: 0 }));
    }
    if attempt >= MAX_ATTEMPTS {
        sqlx::query("UPDATE users SET pin_failures = 0, pin_locked_until = unixepoch() + $1 WHERE id = $2")
            .bind(LOCK_SECS)
            .bind(user.id)
            .execute(&db)
            .await?;
    }
    Ok(Json(load(&db, user.id).await?))
}
