mod common;
use common::*;

async fn create(app: &axum::Router, token: &str, topic: &str, context: &str) -> Value {
    let (s, story) = call(app, "POST", "/api/v1/stories", Some(token), Some(json!({ "topic": topic, "context": context }))).await;
    assert_eq!(s, StatusCode::CREATED);
    story
}

fn title_list(v: &Value) -> Vec<&str> {
    v.as_array().unwrap().iter().map(|s| s["title"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn new_account_has_one_approved_sample_story() {
    let app = setup().await;
    let token = register(&app).await;
    let (_, list) = call(&app, "GET", "/api/v1/stories", Some(&token), None).await;
    assert_eq!(title_list(&list), ["Đi cắt tóc cùng mẹ"]);
    assert_eq!((list[0]["status"].as_str(), list[0]["pages"].as_u64(), list[0]["read"].as_bool()), (Some("approved"), Some(4), Some(false)));
}

#[tokio::test]
async fn draft_edit_approve_flow_and_the_child_only_sees_approved() {
    let app = setup().await;
    let token = register(&app).await;
    let story = create(&app, &token, "Chia sẻ đồ chơi", "Bé chơi cùng bạn ở nhà.").await;
    let id = story["id"].as_i64().unwrap();
    assert_eq!(story["status"], "pending");
    let types: Vec<_> = story["pages"].as_array().unwrap().iter().map(|p| p["sentence_type"].as_str().unwrap()).collect();
    assert_eq!(types, ["descriptive", "perspective", "directive", "affirmative"]);
    assert_eq!(story["pages"][0]["text"], "Bé chơi cùng bạn ở nhà.");

    // The child's shelf (approved only) doesn't show the draft; the parent's list does.
    let (_, kid) = call(&app, "GET", "/api/v1/stories?status=approved", Some(&token), None).await;
    assert_eq!(title_list(&kid), ["Đi cắt tóc cùng mẹ"]);
    let (_, all) = call(&app, "GET", "/api/v1/stories", Some(&token), None).await;
    assert_eq!(title_list(&all), ["Đi cắt tóc cùng mẹ", "Chia sẻ đồ chơi"]);

    // Edit the draft.
    let mut edited = story.clone();
    edited["title"] = json!("Mình cùng chia sẻ");
    edited["pages"][3]["text"] = json!("Giỏi lắm!");
    let (s, saved) = call(&app, "PUT", &format!("/api/v1/stories/{id}"), Some(&token), Some(edited)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((saved["title"].as_str(), saved["pages"][3]["text"].as_str()), (Some("Mình cùng chia sẻ"), Some("Giỏi lắm!")));

    // Approve: now the child sees it, and it can't be edited or deleted any more.
    let (s, approved) = call(&app, "POST", &format!("/api/v1/stories/{id}/approve"), Some(&token), None).await;
    assert_eq!((s, approved["status"].as_str()), (StatusCode::OK, Some("approved")));
    let (_, kid) = call(&app, "GET", "/api/v1/stories?status=approved", Some(&token), None).await;
    assert_eq!(title_list(&kid), ["Đi cắt tóc cùng mẹ", "Mình cùng chia sẻ"]);
    assert_eq!(call(&app, "PUT", &format!("/api/v1/stories/{id}"), Some(&token), Some(saved)).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&app, "DELETE", &format!("/api/v1/stories/{id}"), Some(&token), None).await.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn drafts_can_be_deleted_and_finished_stories_are_marked_read() {
    let app = setup().await;
    let token = register(&app).await;
    let id = create(&app, &token, "Đi siêu thị", "").await["id"].as_i64().unwrap();
    assert_eq!(call(&app, "DELETE", &format!("/api/v1/stories/{id}"), Some(&token), None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, "GET", &format!("/api/v1/stories/{id}"), Some(&token), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, "DELETE", &format!("/api/v1/stories/{id}"), Some(&token), None).await.0, StatusCode::NOT_FOUND);

    let (_, list) = call(&app, "GET", "/api/v1/stories", Some(&token), None).await;
    let sample = list[0]["id"].as_i64().unwrap();
    let (_, st) = call(&app, "POST", "/api/v1/events", Some(&token), Some(json!([{ "kind": "story_read", "detail": sample.to_string() }]))).await;
    assert_eq!(st["stars"], 1);
    let (_, list) = call(&app, "GET", "/api/v1/stories", Some(&token), None).await;
    assert_eq!(list[0]["read"], true);
}

#[tokio::test]
async fn invalid_stories_are_rejected() {
    let app = setup().await;
    let token = register(&app).await;
    for body in [json!({ "topic": "  " }), json!({ "topic": "x".repeat(81) }), json!({ "topic": "ok", "context": "x".repeat(301) })] {
        assert_eq!(call(&app, "POST", "/api/v1/stories", Some(&token), Some(body)).await.0, StatusCode::BAD_REQUEST);
    }
    let story = create(&app, &token, "Đi bơi", "").await;
    let url = format!("/api/v1/stories/{}", story["id"]);
    let put = |v: Value| call(&app, "PUT", &url, Some(&token), Some(v));

    let mut bad = story.clone();
    bad["title"] = json!(" ");
    assert_eq!(put(bad).await.0, StatusCode::BAD_REQUEST);
    let mut bad = story.clone();
    bad["pages"].as_array_mut().unwrap().pop();
    assert_eq!(put(bad).await.0, StatusCode::BAD_REQUEST);
    let mut bad = story.clone();
    bad["pages"].as_array_mut().unwrap().swap(0, 1);
    assert_eq!(put(bad).await.0, StatusCode::BAD_REQUEST);
    let mut bad = story.clone();
    bad["pages"][2]["text"] = json!("x".repeat(301));
    assert_eq!(put(bad).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(call(&app, "GET", "/api/v1/stories?status=draft", Some(&token), None).await.0, StatusCode::BAD_REQUEST);

    // Failed edits leave the draft as it was.
    let (_, after) = call(&app, "GET", &url, Some(&token), None).await;
    assert_eq!(after, story);
}

#[tokio::test]
async fn stories_are_private_to_each_family() {
    let app = setup().await;
    let token = register(&app).await;
    let id = create(&app, &token, "Đi bơi", "").await["id"].as_i64().unwrap();

    let mut other = nam();
    other["email"] = json!("other@aura.test");
    let (_, reg) = call(&app, "POST", "/api/v1/auth/register", None, Some(other)).await;
    let other_token = reg["token"].as_str().unwrap();
    let url = format!("/api/v1/stories/{id}");
    assert_eq!(call(&app, "GET", &url, Some(other_token), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, "POST", &format!("{url}/approve"), Some(other_token), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, "DELETE", &url, Some(other_token), None).await.0, StatusCode::NOT_FOUND);
    let (_, list) = call(&app, "GET", "/api/v1/stories", Some(other_token), None).await;
    assert_eq!(title_list(&list), ["Đi cắt tóc cùng mẹ"]);
    assert_eq!(call(&app, "GET", "/api/v1/stories", None, None).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn one_account_cannot_draft_stories_without_limit() {
    let app = setup().await;
    let token = register(&app).await;
    // The sample story already counts as one of the 20.
    for i in 0..19 {
        let (s, _) = call(&app, "POST", "/api/v1/stories", Some(&token), Some(json!({ "topic": format!("Chuyện {i}"), "context": "" }))).await;
        assert_eq!(s, StatusCode::CREATED, "story {i}");
    }
    let (s, body) = call(&app, "POST", "/api/v1/stories", Some(&token), Some(json!({ "topic": "Chuyện nữa", "context": "" }))).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert!(body["error"].as_str().unwrap().contains("Mai thử lại"));
}
