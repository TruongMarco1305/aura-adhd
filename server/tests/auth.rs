mod common;
use common::*;

#[tokio::test]
async fn register_login_me_logout() {
    let app = setup().await;

    let (s, reg) = call(&app, "POST", "/api/v1/auth/register", None, Some(nam())).await;
    assert_eq!(s, StatusCode::CREATED);
    let token = reg["token"].as_str().unwrap().to_string();
    assert_eq!(reg["profile"]["display_alias"], "Nam");

    let (s, me) = call(&app, "GET", "/api/v1/me", Some(&token), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(me, json!({ "email": "me@aura.test", "display_alias": "Nam", "age_band": "BAND_3_5" }));

    let (s, _) = call(&app, "POST", "/api/v1/auth/login", None, Some(json!({ "email": "me@aura.test", "password": "sai-mat-khau" }))).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = call(&app, "POST", "/api/v1/auth/login", None, Some(json!({ "email": "ai@aura.test", "password": "matkhau123" }))).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // Email match ignores case and surrounding spaces.
    let (s, login) = call(&app, "POST", "/api/v1/auth/login", None, Some(json!({ "email": " ME@aura.test ", "password": "matkhau123" }))).await;
    assert_eq!(s, StatusCode::OK);
    let token2 = login["token"].as_str().unwrap().to_string();
    assert_ne!(token, token2);

    let (s, _) = call(&app, "POST", "/api/v1/auth/logout", Some(&token), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = call(&app, "GET", "/api/v1/me", Some(&token), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // Logging out one device keeps the other session.
    let (s, _) = call(&app, "GET", "/api/v1/me", Some(&token2), None).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn register_rejects_bad_input_and_duplicates() {
    let app = setup().await;
    let cases = [
        ("email", json!("khong-co-a-cong")),
        ("email", json!("@aura.test")),
        ("password", json!("ngan")),
        ("display_alias", json!("   ")),
        ("display_alias", json!("x".repeat(31))),
    ];
    for (field, value) in cases {
        let mut body = nam();
        body[field] = value.clone();
        let (s, err) = call(&app, "POST", "/api/v1/auth/register", None, Some(body)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{field} = {value}");
        assert!(err["error"].is_string());
    }

    // Only the two age bands exist; an exact age is refused (NFR-SEC-02).
    for band in [json!("BAND_11_18"), json!(5)] {
        let mut body = nam();
        body["age_band"] = band.clone();
        assert!(call(&app, "POST", "/api/v1/auth/register", None, Some(body)).await.0.is_client_error(), "{band}");
    }

    assert_eq!(call(&app, "POST", "/api/v1/auth/register", None, Some(nam())).await.0, StatusCode::CREATED);
    let mut dup = nam();
    dup["email"] = json!("ME@AURA.TEST");
    assert_eq!(call(&app, "POST", "/api/v1/auth/register", None, Some(dup)).await.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn protected_routes_need_a_valid_token() {
    let app = setup().await;
    assert_eq!(call(&app, "GET", "/api/v1/me", None, None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "GET", "/api/v1/me", Some("khong-ton-tai"), None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "POST", "/api/v1/auth/logout", None, None).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn ten_wrong_passwords_block_the_email_for_fifteen_minutes() {
    let (app, db) = setup_with_db().await;
    register(&app).await;
    let login = |pw: &str| json!({ "email": "me@aura.test", "password": pw });
    for _ in 0..10 {
        assert_eq!(call(&app, "POST", "/api/v1/auth/login", None, Some(login("sai-mat-khau"))).await.0, StatusCode::UNAUTHORIZED);
    }
    // Even the right password is refused now, and so is a guess at another case of the email.
    let (s, err) = call(&app, "POST", "/api/v1/auth/login", None, Some(login("matkhau123"))).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert!(err["error"].is_string());
    let (s, _) = call(&app, "POST", "/api/v1/auth/login", None, Some(json!({ "email": "ME@aura.test", "password": "matkhau123" }))).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    // Another email is unaffected (unknown emails count too, but separately).
    assert_eq!(call(&app, "POST", "/api/v1/auth/login", None, Some(json!({ "email": "ai@aura.test", "password": "x" }))).await.0, StatusCode::UNAUTHORIZED);

    // After the window, the right password works and clears the count.
    sqlx::query("UPDATE login_failures SET at = at - 15 * 60").execute(&db).await.unwrap();
    assert_eq!(call(&app, "POST", "/api/v1/auth/login", None, Some(login("matkhau123"))).await.0, StatusCode::OK);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM login_failures WHERE email = 'me@aura.test'").fetch_one(&db).await.unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn sessions_expire_after_thirty_days() {
    let (app, db) = setup_with_db().await;
    let token = register(&app).await;
    assert_eq!(call(&app, "GET", "/api/v1/me", Some(&token), None).await.0, StatusCode::OK);
    sqlx::query("UPDATE sessions SET created_at = unixepoch() - 30 * 86400").execute(&db).await.unwrap();
    assert_eq!(call(&app, "GET", "/api/v1/me", Some(&token), None).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn old_accounts_keep_working_after_the_privacy_migration() {
    // A database from before migration 0008, with a real name and an exact age.
    let db = empty_db().await;
    let migrator = sqlx::migrate!();
    for m in migrator.iter().filter(|m| m.version < 8) {
        sqlx::raw_sql(&m.sql).execute(&db).await.unwrap();
    }
    sqlx::query("INSERT INTO users (email, password_hash, child_name, child_age) VALUES ('a@x.vn', 'h', 'Bin', 4), ('b@x.vn', 'h', 'Na', 9)")
        .execute(&db)
        .await
        .unwrap();
    for m in migrator.iter().filter(|m| m.version >= 8) {
        sqlx::raw_sql(&m.sql).execute(&db).await.unwrap();
    }
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT display_alias, age_band FROM users ORDER BY id").fetch_all(&db).await.unwrap();
    assert_eq!(rows, [("Bin".into(), "BAND_3_5".into()), ("Na".into(), "BAND_6_10".into())]);
    let cols: Vec<String> = sqlx::query_scalar("SELECT column_name::text FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = 'users'").fetch_all(&db).await.unwrap();
    assert!(!cols.iter().any(|c| c == "child_age" || c == "child_name"), "{cols:?}");
}

#[tokio::test]
async fn failed_logins_clear_out_old_rows_and_unknown_emails_still_fail() {
    let (app, db) = setup_with_db().await;
    sqlx::query("INSERT INTO login_failures (email, at) VALUES ('old@aura.test', unixepoch() - 7200)").execute(&db).await.unwrap();
    let (s, _) = call(&app, "POST", "/api/v1/auth/login", None, Some(json!({ "email": "nobody@aura.test", "password": "matkhau123" }))).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let emails: Vec<String> = sqlx::query_scalar("SELECT email FROM login_failures").fetch_all(&db).await.unwrap();
    assert_eq!(emails, ["nobody@aura.test"]);
}
