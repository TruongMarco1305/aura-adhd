use argon2::password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{FromRequestParts, State};
use axum::http::{header, request::Parts, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use shared::{AgeBand, ApiErrorBody, AuthResp, LoginReq, Profile, RegisterReq};
use sqlx::PgPool;

pub fn app(db: PgPool) -> Router {
    let api = Router::new()
        .route("/auth/register", post(register))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/me", get(me))
        .route("/parent/pin", get(pin::status).put(pin::set))
        .route("/parent/verify-pin", post(pin::verify))
        .route("/routine", get(routine::get).put(routine::put))
        .route("/aac/cards", get(aac::cards))
        .route("/stories", get(stories::list).post(stories::create))
        .route("/stories/{id}", get(stories::get).put(stories::update).delete(stories::delete))
        .route("/stories/{id}/approve", post(stories::approve))
        .route("/report/weekly", get(report::weekly))
        .route("/events", post(events::post))
        .route("/stars", get(events::stars));
    Router::new().nest("/api/v1", api).with_state(db)
}

mod aac;
mod draft;
mod events;
mod pin;
mod report;
mod routine;
mod stories;

pub async fn migrate(db: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!().run(db).await
}

// ---------- errors ----------

pub struct ApiError(StatusCode, &'static str);

const UNAUTHORIZED: ApiError = ApiError(StatusCode::UNAUTHORIZED, "Phiên đăng nhập không hợp lệ");
const BAD_LOGIN: ApiError = ApiError(StatusCode::UNAUTHORIZED, "Email hoặc mật khẩu không đúng");
const TOO_MANY_LOGINS: ApiError = ApiError(StatusCode::TOO_MANY_REQUESTS, "Đăng nhập sai quá nhiều lần. Bạn thử lại sau 15 phút nhé.");
/// Failed logins per email allowed in [`LOGIN_WINDOW_SECS`] before the email is blocked for the rest of the window.
const MAX_LOGIN_FAILURES: i64 = 10;
const LOGIN_WINDOW_SECS: i64 = 15 * 60;
/// NFR-SEC-03: a token stops working 30 days after login.
pub const SESSION_SECS: i64 = 30 * 86_400;

/// Hash checked for emails that don't exist, made with the same parameters as real ones.
static DUMMY_HASH: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    Argon2::default().hash_password(b"aura-dummy", &SaltString::generate(&mut OsRng)).expect("hash dummy").to_string()
});

fn bad_request(msg: &'static str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg)
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(ApiErrorBody { error: self.1.into() })).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        eprintln!("db error: {e}");
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, "Lỗi máy chủ")
    }
}

// ---------- auth extractor ----------

/// Logged-in user, from `Authorization: Bearer <token>`.
pub struct AuthUser {
    pub id: i64,
    pub token: String,
}

impl FromRequestParts<PgPool> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, db: &PgPool) -> Result<Self, ApiError> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(UNAUTHORIZED)?;
        let id: i64 = sqlx::query_scalar("SELECT user_id FROM sessions WHERE token = $1 AND created_at > unixepoch() - $2")
            .bind(token)
            .bind(SESSION_SECS)
            .fetch_optional(db)
            .await?
            .ok_or(UNAUTHORIZED)?;
        Ok(AuthUser { id, token: token.to_string() })
    }
}

// ---------- handlers ----------

async fn register(State(db): State<PgPool>, Json(req): Json<RegisterReq>) -> Result<(StatusCode, Json<AuthResp>), ApiError> {
    let email = req.email.trim().to_string();
    let alias = req.display_alias.trim().to_string();
    if email.len() > 254 || email.split('@').filter(|p| !p.is_empty()).count() != 2 {
        return Err(bad_request("Email không hợp lệ"));
    }
    if !(8..=128).contains(&req.password.chars().count()) {
        return Err(bad_request("Mật khẩu cần từ 8 đến 128 ký tự"));
    }
    if alias.is_empty() || alias.chars().count() > 30 {
        return Err(bad_request("Biệt danh của bé cần từ 1 đến 30 ký tự"));
    }

    let hash = hash_secret(req.password).await?;

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, display_alias, age_band) VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(&email)
    .bind(&hash)
    .bind(&alias)
    .bind(req.age_band.as_str())
    .fetch_one(&db)
    .await
    .map_err(|e| match e.as_database_error() {
        Some(d) if d.is_unique_violation() => ApiError(StatusCode::CONFLICT, "Email này đã được đăng ký"),
        _ => e.into(),
    })?;

    routine::seed(&db, id).await?;
    stories::seed(&db, id).await?;
    let token = new_session(&db, id).await?;
    let profile = Profile { email, display_alias: alias, age_band: req.age_band };
    Ok((StatusCode::CREATED, Json(AuthResp { token, profile })))
}

async fn login(State(db): State<PgPool>, Json(req): Json<LoginReq>) -> Result<Json<AuthResp>, ApiError> {
    let email = req.email.trim();
    let failures: i64 = sqlx::query_scalar("SELECT count(*) FROM login_failures WHERE lower(email) = lower($1) AND at > unixepoch() - $2")
        .bind(email)
        .bind(LOGIN_WINDOW_SECS)
        .fetch_one(&db)
        .await?;
    if failures >= MAX_LOGIN_FAILURES {
        return Err(TOO_MANY_LOGINS);
    }
    let row: Option<(i64, String, String, String, String)> =
        sqlx::query_as("SELECT id, password_hash, email, display_alias, age_band FROM users WHERE lower(email) = lower($1)")
            .bind(email)
            .fetch_optional(&db)
            .await?;
    // An unknown email costs as much time as a wrong password, so the response time doesn't reveal which emails exist.
    let ok = match &row {
        Some((_, hash, ..)) => verify_secret(req.password, hash.clone()).await,
        None => {
            verify_secret(req.password, DUMMY_HASH.clone()).await;
            false
        }
    };
    let Some((id, _, email, display_alias, band)) = row.filter(|_| ok) else {
        // Old rows go on every failure too, so guessing at random emails can't grow the table without end.
        sqlx::query("DELETE FROM login_failures WHERE at <= unixepoch() - $1").bind(LOGIN_WINDOW_SECS).execute(&db).await?;
        sqlx::query("INSERT INTO login_failures (email) VALUES ($1)").bind(email).execute(&db).await?;
        return Err(BAD_LOGIN);
    };
    sqlx::query("DELETE FROM login_failures WHERE lower(email) = lower($1) OR at <= unixepoch() - $2").bind(&email).bind(LOGIN_WINDOW_SECS).execute(&db).await?;

    let token = new_session(&db, id).await?;
    Ok(Json(AuthResp { token, profile: profile(email, display_alias, &band) }))
}

async fn logout(State(db): State<PgPool>, user: AuthUser) -> Result<StatusCode, ApiError> {
    sqlx::query("DELETE FROM sessions WHERE token = $1").bind(&user.token).execute(&db).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn me(State(db): State<PgPool>, user: AuthUser) -> Result<Json<Profile>, ApiError> {
    let (email, display_alias, band): (String, String, String) =
        sqlx::query_as("SELECT email, display_alias, age_band FROM users WHERE id = $1").bind(user.id).fetch_one(&db).await?;
    Ok(Json(profile(email, display_alias, &band)))
}

fn profile(email: String, display_alias: String, band: &str) -> Profile {
    // The column only ever holds values written from AgeBand.
    Profile { email, display_alias, age_band: AgeBand::parse(band).unwrap_or(AgeBand::Band6To10) }
}

/// Argon2id hash, on a blocking thread so it doesn't stall the server.
async fn hash_secret(secret: String) -> Result<String, ApiError> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(secret.as_bytes(), &SaltString::generate(&mut OsRng))
            .map(|h| h.to_string())
    })
    .await
    .expect("hash task panicked")
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "Lỗi máy chủ"))
}

async fn verify_secret(secret: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .map(|h| Argon2::default().verify_password(secret.as_bytes(), &h).is_ok())
            .unwrap_or(false)
    })
    .await
    .expect("verify task panicked")
}

async fn new_session(db: &PgPool, user_id: i64) -> Result<String, ApiError> {
    let token = uuid::Uuid::new_v4().simple().to_string();
    sqlx::query("INSERT INTO sessions (token, user_id) VALUES ($1, $2)")
        .bind(&token)
        .bind(user_id)
        .execute(db)
        .await?;
    Ok(token)
}
