//! Daily routine (thời gian biểu): one ordered list of activities per period.
use crate::{bad_request, ApiError, AuthUser};
use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use shared::{Activity, Period, Step, ACTIVITY_ICONS};
use sqlx::PgPool;

#[derive(Deserialize)]
pub struct PeriodQuery {
    period: Period,
}

pub async fn get(State(db): State<PgPool>, user: AuthUser, Query(q): Query<PeriodQuery>) -> Result<Json<Vec<Activity>>, ApiError> {
    Ok(Json(load(&db, user.id, q.period).await?))
}

/// Replaces the whole list for one period (add, edit, delete and reorder in one save).
pub async fn put(
    State(db): State<PgPool>,
    user: AuthUser,
    Query(q): Query<PeriodQuery>,
    Json(list): Json<Vec<Activity>>,
) -> Result<Json<Vec<Activity>>, ApiError> {
    validate(&list)?;
    save(&db, user.id, q.period, &list).await?;
    Ok(Json(load(&db, user.id, q.period).await?))
}

pub async fn load(db: &PgPool, user_id: i64, period: Period) -> Result<Vec<Activity>, ApiError> {
    let rows: Vec<(i64, String, String, String, String)> = sqlx::query_as(
        "SELECT id, name, start_time, icon, note FROM activities WHERE user_id = $1 AND period = $2 ORDER BY position",
    )
    .bind(user_id)
    .bind(period.as_str())
    .fetch_all(db)
    .await?;

    let mut list = Vec::with_capacity(rows.len());
    for (id, name, start_time, icon, note) in rows {
        let steps: Vec<(String, String, i64)> =
            sqlx::query_as("SELECT title, description, duration_secs FROM steps WHERE activity_id = $1 ORDER BY position")
                .bind(id)
                .fetch_all(db)
                .await?;
        let steps = steps
            .into_iter()
            .map(|(title, description, d)| Step { title, description, duration_secs: d as u32 })
            .collect();
        list.push(Activity { name, start_time, icon, note, steps });
    }
    Ok(list)
}

async fn save(db: &PgPool, user_id: i64, period: Period, list: &[Activity]) -> Result<(), ApiError> {
    let mut tx = db.begin().await?;
    // Steps go with their activity (ON DELETE CASCADE).
    sqlx::query("DELETE FROM activities WHERE user_id = $1 AND period = $2")
        .bind(user_id)
        .bind(period.as_str())
        .execute(&mut *tx)
        .await?;
    for (pos, a) in list.iter().enumerate() {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO activities (user_id, period, position, name, start_time, icon, note) VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
        )
        .bind(user_id)
        .bind(period.as_str())
        .bind(pos as i64)
        .bind(a.name.trim())
        .bind(&a.start_time)
        .bind(&a.icon)
        .bind(a.note.trim())
        .fetch_one(&mut *tx)
        .await?;
        for (spos, s) in a.steps.iter().enumerate() {
            sqlx::query("INSERT INTO steps (activity_id, position, title, description, duration_secs) VALUES ($1, $2, $3, $4, $5)")
                .bind(id)
                .bind(spos as i64)
                .bind(s.title.trim())
                .bind(s.description.trim())
                .bind(s.duration_secs as i64)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

fn valid_time(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && [0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit())
        && t[..2].parse::<u8>().is_ok_and(|h| h < 24)
        && t[3..].parse::<u8>().is_ok_and(|m| m < 60)
}

fn validate(list: &[Activity]) -> Result<(), ApiError> {
    let len_ok = |s: &str, min: usize, max: usize| (min..=max).contains(&s.trim().chars().count());
    if list.len() > 20 {
        return Err(bad_request("Mỗi buổi có tối đa 20 hoạt động"));
    }
    for a in list {
        if !len_ok(&a.name, 1, 60) {
            return Err(bad_request("Tên hoạt động cần từ 1 đến 60 ký tự"));
        }
        if !valid_time(&a.start_time) {
            return Err(bad_request("Giờ bắt đầu cần có dạng HH:MM"));
        }
        if !ACTIVITY_ICONS.iter().any(|(k, _)| *k == a.icon) {
            return Err(bad_request("Biểu tượng không hợp lệ"));
        }
        if !len_ok(&a.note, 0, 200) {
            return Err(bad_request("Hướng dẫn thêm tối đa 200 ký tự"));
        }
        if a.steps.is_empty() || a.steps.len() > 10 {
            return Err(bad_request("Mỗi hoạt động cần từ 1 đến 10 bước nhỏ"));
        }
        for s in &a.steps {
            if !len_ok(&s.title, 1, 80) || !len_ok(&s.description, 0, 200) {
                return Err(bad_request("Tên bước cần từ 1 đến 80 ký tự, mô tả tối đa 200 ký tự"));
            }
            if s.duration_secs > 3600 {
                return Err(bad_request("Mỗi bước dài tối đa 60 phút"));
            }
        }
    }
    Ok(())
}

/// Sample routine from the design, given to every new account.
pub async fn seed(db: &PgPool, user_id: i64) -> Result<(), ApiError> {
    for period in Period::ALL {
        save(db, user_id, period, &default_routine(period)).await?;
    }
    Ok(())
}

fn default_routine(period: Period) -> Vec<Activity> {
    let act = |name: &str, time: &str, icon: &str, note: &str, steps: &[(&str, &str, u32)]| Activity {
        name: name.into(),
        start_time: time.into(),
        icon: icon.into(),
        note: note.into(),
        steps: steps.iter().map(|(t, d, s)| Step { title: (*t).into(), description: (*d).into(), duration_secs: *s }).collect(),
    };
    let brush = |time| {
        act("Đánh răng", time, "hygiene", "Lên, xuống, rồi tròn xoe.", &[
            ("Lấy bàn chải & cốc nước", "Chuẩn bị bàn chải và một cốc nước.", 30),
            ("Chải răng theo nhạc Pobi", "Chải nhẹ mặt ngoài, trong và mặt nhai.", 120),
            ("Súc miệng sạch bọt", "Súc miệng rồi cất bàn chải.", 30),
        ])
    };
    let meal = |name, time| {
        act(name, time, "meal", "", &[
            ("Rửa tay", "Rửa tay với xà phòng.", 0),
            ("Ngồi vào bàn", "Ngồi ngay ngắn cùng cả nhà.", 0),
            ("Ăn hết phần của mình", "Ăn chậm, nhai kỹ.", 0),
        ])
    };
    match period {
        Period::Morning => vec![
            act("Gấp chăn", "06:30", "chores", "", &[("Kéo chăn cho phẳng", "", 0), ("Gấp chăn làm đôi", "", 0)]),
            brush("06:40"),
            meal("Ăn sáng", "07:00"),
            act("Đi học", "07:30", "school", "", &[
                ("Mặc đồng phục", "", 0),
                ("Đi giày", "", 0),
                ("Đeo cặp sách", "", 0),
                ("Chào bố mẹ", "", 0),
            ]),
        ],
        Period::Noon => vec![
            meal("Ăn trưa", "11:30"),
            act("Ngủ trưa", "12:15", "sleep", "", &[("Đi vệ sinh", "", 0), ("Nằm lên giường", "", 0), ("Nhắm mắt nghỉ ngơi", "", 0)]),
        ],
        Period::Evening => vec![
            meal("Ăn tối", "18:00"),
            brush("19:30"),
            act("Đi ngủ", "20:00", "sleep", "", &[
                ("Thay đồ ngủ", "", 0),
                ("Đọc truyện cùng bố mẹ", "", 0),
                ("Tắt đèn", "", 0),
                ("Chúc ngủ ngon", "", 0),
            ]),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_format() {
        for ok in ["00:00", "06:40", "23:59"] {
            assert!(valid_time(ok), "{ok}");
        }
        for bad in ["24:00", "6:40", "06:60", "06-40", "+1:00", "0a:00", ""] {
            assert!(!valid_time(bad), "{bad}");
        }
    }

    #[test]
    fn default_routine_is_valid() {
        for p in Period::ALL {
            validate(&default_routine(p)).unwrap_or_else(|_| panic!("{p:?}"));
        }
    }
}
