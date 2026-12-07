//! Social stories: a parent writes a topic, the server drafts the pages (see [`crate::draft`]), the parent edits and approves.
use crate::{bad_request, ApiError, AuthUser};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use shared::{NewStory, SentenceType, Story, StoryPage, StoryStatus, StorySummary, UpdateStory};
use sqlx::PgPool;

const NOT_FOUND: ApiError = ApiError(StatusCode::NOT_FOUND, "Không tìm thấy truyện");

#[derive(Deserialize)]
pub struct ListQuery {
    status: Option<String>,
}

pub async fn list(State(db): State<PgPool>, user: AuthUser, Query(q): Query<ListQuery>) -> Result<Json<Vec<StorySummary>>, ApiError> {
    let status = match q.status.as_deref() {
        None => None,
        Some(s) => Some(StoryStatus::parse(s).ok_or_else(|| bad_request("Trạng thái truyện không hợp lệ"))?.as_str()),
    };
    let rows: Vec<(i64, String, String, i64, bool)> = sqlx::query_as(
        "SELECT s.id, s.title, s.status,
                (SELECT count(*) FROM story_pages p WHERE p.story_id = s.id),
                EXISTS(SELECT 1 FROM events e WHERE e.user_id = s.user_id AND e.kind = 'story_read' AND e.detail = CAST(s.id AS TEXT))
         FROM stories s WHERE s.user_id = $1 AND ($2::text IS NULL OR s.status = $2) ORDER BY s.id",
    )
    .bind(user.id)
    .bind(status)
    .fetch_all(&db)
    .await?;
    let list = rows
        .into_iter()
        .filter_map(|(id, title, status, pages, read)| {
            Some(StorySummary { id, title, pages: pages as u32, status: StoryStatus::parse(&status)?, read })
        })
        .collect();
    Ok(Json(list))
}

pub async fn get(State(db): State<PgPool>, user: AuthUser, Path(id): Path<i64>) -> Result<Json<Story>, ApiError> {
    Ok(Json(load(&db, user.id, id).await?.ok_or(NOT_FOUND)?))
}

/// Stories one account may create in 24 hours (the sample story counts as one).
const MAX_STORIES_PER_DAY: i64 = 20;

pub async fn create(State(db): State<PgPool>, user: AuthUser, Json(req): Json<NewStory>) -> Result<(StatusCode, Json<Story>), ApiError> {
    let topic = req.topic.trim();
    let context = req.context.trim();
    if !(1..=80).contains(&topic.chars().count()) {
        return Err(bad_request("Chủ đề truyện cần từ 1 đến 80 ký tự"));
    }
    if context.chars().count() > 300 {
        return Err(bad_request("Bối cảnh tối đa 300 ký tự"));
    }
    // Each draft can cost a Gemini call, so one account can't make unlimited ones.
    let recent: i64 = sqlx::query_scalar("SELECT count(*) FROM stories WHERE user_id = $1 AND created_at > unixepoch() - 86400")
        .bind(user.id)
        .fetch_one(&db)
        .await?;
    if recent >= MAX_STORIES_PER_DAY {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "Hôm nay bạn đã tạo nhiều truyện rồi. Mai thử lại nhé."));
    }
    let alias: String = sqlx::query_scalar("SELECT display_alias FROM users WHERE id = $1").bind(user.id).fetch_one(&db).await?;
    let pages = crate::draft::draft(topic, context, &alias).await;
    let id = insert(&db, user.id, topic, context, StoryStatus::Pending, pages).await?;
    let story = load(&db, user.id, id).await?.ok_or(NOT_FOUND)?;
    Ok((StatusCode::CREATED, Json(story)))
}

/// Edits a draft; an approved story is what the child reads, so it is locked.
pub async fn update(State(db): State<PgPool>, user: AuthUser, Path(id): Path<i64>, Json(req): Json<UpdateStory>) -> Result<Json<Story>, ApiError> {
    let title = req.title.trim();
    if !(1..=80).contains(&title.chars().count()) {
        return Err(bad_request("Tên truyện cần từ 1 đến 80 ký tự"));
    }
    let types: Vec<_> = req.pages.iter().map(|p| p.sentence_type).collect();
    if types != SentenceType::ALL {
        return Err(bad_request("Truyện cần đủ 4 phần theo đúng thứ tự"));
    }
    if req.pages.iter().any(|p| !(1..=300).contains(&p.text.trim().chars().count())) {
        return Err(bad_request("Mỗi phần cần từ 1 đến 300 ký tự"));
    }

    let mut tx = db.begin().await?;
    let status: Option<String> = sqlx::query_scalar("SELECT status FROM stories WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .fetch_optional(&mut *tx)
        .await?;
    match status.as_deref().and_then(StoryStatus::parse) {
        None => return Err(NOT_FOUND),
        Some(StoryStatus::Approved) => return Err(ApiError(StatusCode::CONFLICT, "Truyện đã duyệt, không sửa được nữa")),
        Some(StoryStatus::Pending) => {}
    }
    sqlx::query("UPDATE stories SET title = $1 WHERE id = $2").bind(title).bind(id).execute(&mut *tx).await?;
    for (pos, page) in req.pages.iter().enumerate() {
        sqlx::query("UPDATE story_pages SET text = $1 WHERE story_id = $2 AND position = $3")
            .bind(page.text.trim())
            .bind(id)
            .bind(pos as i64)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(load(&db, user.id, id).await?.ok_or(NOT_FOUND)?))
}

pub async fn approve(State(db): State<PgPool>, user: AuthUser, Path(id): Path<i64>) -> Result<Json<Story>, ApiError> {
    let done = sqlx::query("UPDATE stories SET status = 'approved' WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .execute(&db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(NOT_FOUND);
    }
    Ok(Json(load(&db, user.id, id).await?.ok_or(NOT_FOUND)?))
}

/// Throws away a draft; approved stories stay.
pub async fn delete(State(db): State<PgPool>, user: AuthUser, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    let done = sqlx::query("DELETE FROM stories WHERE id = $1 AND user_id = $2 AND status = 'pending'")
        .bind(id)
        .bind(user.id)
        .execute(&db)
        .await?;
    if done.rows_affected() > 0 {
        return Ok(StatusCode::NO_CONTENT);
    }
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM stories WHERE id = $1 AND user_id = $2)")
        .bind(id)
        .bind(user.id)
        .fetch_one(&db)
        .await?;
    Err(if exists { ApiError(StatusCode::CONFLICT, "Truyện đã duyệt, không xóa được") } else { NOT_FOUND })
}

async fn load(db: &PgPool, user_id: i64, id: i64) -> Result<Option<Story>, ApiError> {
    let row: Option<(String, String, String, String)> =
        sqlx::query_as("SELECT title, topic, context, status FROM stories WHERE id = $1 AND user_id = $2")
            .bind(id)
            .bind(user_id)
            .fetch_optional(db)
            .await?;
    let Some((title, topic, context, status)) = row else { return Ok(None) };
    let pages: Vec<(String, String)> = sqlx::query_as("SELECT sentence_type, text FROM story_pages WHERE story_id = $1 ORDER BY position")
        .bind(id)
        .fetch_all(db)
        .await?;
    let pages = pages
        .into_iter()
        .filter_map(|(t, text)| {
            let sentence_type = SentenceType::ALL.into_iter().find(|s| type_key(*s) == t)?;
            Some(StoryPage { sentence_type, text })
        })
        .collect();
    Ok(StoryStatus::parse(&status).map(|status| Story { id, title, topic, context, status, pages }))
}

fn type_key(t: SentenceType) -> &'static str {
    match t {
        SentenceType::Descriptive => "descriptive",
        SentenceType::Perspective => "perspective",
        SentenceType::Directive => "directive",
        SentenceType::Affirmative => "affirmative",
    }
}

async fn insert(db: &PgPool, user_id: i64, topic: &str, context: &str, status: StoryStatus, pages: Vec<StoryPage>) -> Result<i64, ApiError> {
    let mut tx = db.begin().await?;
    let id: i64 = sqlx::query_scalar("INSERT INTO stories (user_id, title, topic, context, status) VALUES ($1, $2, $3, $4, $5) RETURNING id")
        .bind(user_id)
        .bind(topic)
        .bind(topic)
        .bind(context)
        .bind(status.as_str())
        .fetch_one(&mut *tx)
        .await?;
    for (pos, page) in pages.into_iter().enumerate() {
        sqlx::query("INSERT INTO story_pages (story_id, position, sentence_type, text) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(pos as i64)
            .bind(type_key(page.sentence_type))
            .bind(page.text)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// Sample story from the design's theme, already approved, so a new child's shelf isn't empty.
pub async fn seed(db: &PgPool, user_id: i64) -> Result<(), ApiError> {
    let (topic, context) = ("Đi cắt tóc cùng mẹ", "Mẹ và con cùng đến tiệm cắt tóc. Chú thợ cắt tóc rất hiền.");
    insert(db, user_id, topic, context, StoryStatus::Approved, draft_pages(topic, context)).await?;
    Ok(())
}

/// The offline fallback (NFR-REL-03): fixed templates filled with the topic; the parent edits them before approving.
pub fn draft_pages(topic: &str, context: &str) -> Vec<StoryPage> {
    let topic = topic.trim().to_lowercase();
    let context = context.trim();
    let descriptive = if context.is_empty() {
        format!("Hôm nay bé sẽ {topic}.")
    } else if context.ends_with(['.', '!', '?']) {
        context.to_string()
    } else {
        format!("{context}.")
    };
    let texts = [
        descriptive,
        format!("Nhiều bạn nhỏ thấy hơi hồi hộp khi {topic}. Cảm giác đó rất bình thường."),
        format!("Khi {topic}, bé hít thở thật chậm và làm theo lời người lớn."),
        "Bé làm được rồi! Bố mẹ và Pobi rất tự hào về bé.".to_string(),
    ];
    SentenceType::ALL.into_iter().zip(texts).map(|(sentence_type, text)| StoryPage { sentence_type, text }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_has_the_four_page_types_in_order() {
        let pages = draft_pages("Đi khám bác sĩ", "");
        assert_eq!(pages.iter().map(|p| p.sentence_type).collect::<Vec<_>>(), SentenceType::ALL);
        assert_eq!(pages[0].text, "Hôm nay bé sẽ đi khám bác sĩ.");
        assert!(pages[2].text.starts_with("Khi đi khám bác sĩ,"));
    }

    #[test]
    fn context_becomes_the_first_page_with_an_ending() {
        assert_eq!(draft_pages("x", "Bé đến phòng khám").first().unwrap().text, "Bé đến phòng khám.");
        assert_eq!(draft_pages("x", "Bé đến phòng khám!").first().unwrap().text, "Bé đến phòng khám!");
    }
}
