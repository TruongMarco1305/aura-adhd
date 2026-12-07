//! AAC symbol cards, each with the cards that usually follow it. The app predicts on the device (REQ-02).
use crate::{ApiError, AuthUser};
use axum::extract::State;
use axum::Json;
use shared::{AacCard, AacCategory};
use sqlx::PgPool;

type Row = (i64, String, String, String, Option<String>);

fn to_card((id, category, label, icon, next): Row) -> Option<AacCard> {
    let next = next.unwrap_or_default().split(',').filter_map(|n| n.parse().ok()).collect();
    Some(AacCard { id, category: AacCategory::parse(&category)?, label, icon, next })
}

pub async fn cards(State(db): State<PgPool>, _user: AuthUser) -> Result<Json<Vec<AacCard>>, ApiError> {
    // string_agg orders its input by position.
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT c.id, c.category, c.label, c.icon,
                (SELECT string_agg(next_card_id::text, ',' ORDER BY position) FROM aac_next WHERE card_id = c.id)
         FROM aac_cards c ORDER BY c.id",
    )
    .fetch_all(&db)
    .await?;
    Ok(Json(rows.into_iter().filter_map(to_card).collect()))
}
