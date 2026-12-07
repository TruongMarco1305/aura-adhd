#![allow(dead_code)] // each test file uses a different subset
use axum::body::Body;
pub use axum::http::StatusCode;
use axum::http::Request;
use axum::Router;
use http_body_util::BodyExt;
pub use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;

/// An empty, private schema in the test Postgres (`TEST_DATABASE_URL`), so tests don't see each other's rows.
pub async fn empty_db() -> PgPool {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://postgres:postgres@127.0.0.1:5432/aura_test".into());
    let schema = format!("t_{}", uuid::Uuid::new_v4().simple());
    let admin = PgPoolOptions::new().max_connections(1).connect(&url).await.expect("connect to the test Postgres (set TEST_DATABASE_URL)");
    sqlx::query(&format!("CREATE SCHEMA {schema}")).execute(&admin).await.unwrap();
    PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |conn, _| {
            let set = format!("SET search_path TO {schema}");
            Box::pin(async move { sqlx::query(&set).execute(conn).await.map(|_| ()) })
        })
        .connect(&url)
        .await
        .unwrap()
}

pub async fn setup_with_db() -> (Router, PgPool) {
    let db = empty_db().await;
    server::migrate(&db).await.unwrap();
    (server::app(db.clone()), db)
}

pub async fn setup() -> Router {
    setup_with_db().await.0
}

pub async fn call(app: &Router, method: &str, uri: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(uri).header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let body = body.map_or(Body::empty(), |b| Body::from(b.to_string()));
    let res = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

pub fn nam() -> Value {
    json!({ "email": "me@aura.test", "password": "matkhau123", "display_alias": "Nam", "age_band": "BAND_3_5" })
}

/// Registers the default account and returns its token.
pub async fn register(app: &Router) -> String {
    let (_, reg) = call(app, "POST", "/api/v1/auth/register", None, Some(nam())).await;
    reg["token"].as_str().unwrap().to_string()
}
