//! S6-03 overview, S6-12 saved; also the draft every routine editor screen writes to.
use super::shell::ParentShell;
use crate::api::{self, ApiError};
use crate::auth::{self, use_auth};
use crate::components::*;
use crate::Route;
use dioxus::prelude::*;
use shared::{Activity, Period};

pub const SUBTITLE: &str = "Tạo và điều chỉnh các hoạt động hằng ngày của bé.";

/// One period's routine being edited; screens edit it in place, `save` sends it to the server.
#[derive(Clone, Default, PartialEq)]
pub struct Draft {
    /// Login it was loaded for, so another account never sees it.
    pub token: String,
    pub period: Option<Period>,
    pub list: Vec<Activity>,
    pub dirty: bool,
    /// Last unsaved change was a drag (S6-15 says "Đã đổi thứ tự").
    pub reordered: bool,
    pub just_saved: bool,
    /// The saved list is on this device only; the server has not received it yet.
    pub pending: bool,
}

pub fn use_draft() -> Signal<Draft> {
    use_context()
}

pub fn token() -> String {
    auth::session(use_auth()).map(|s| s.token).unwrap_or_default()
}

async fn ensure_loaded(mut draft: Signal<Draft>, token: String, period: Period) -> Result<(), ApiError> {
    if draft.peek().token == token && draft.peek().period == Some(period) {
        return Ok(());
    }
    let list = api::get_routine(&token, period).await?;
    draft.set(Draft { token, period: Some(period), list, ..Draft::default() });
    Ok(())
}

/// Moves item `from` to index `to`, shifting the others.
pub fn reorder<T>(list: &mut Vec<T>, from: usize, to: usize) {
    let item = list.remove(from);
    list.insert(to.min(list.len()), item);
}

// shortcut: assumes every row is 60px + 8px gap (as in the design); measure rows if names start wrapping
const ROW_PX: f64 = 68.0;

/// Index a dragged row lands on after moving `dy` pixels.
pub fn drop_index(from: usize, dy: f64, len: usize) -> usize {
    ((from as f64 + (dy / ROW_PX).round()).max(0.0) as usize).min(len.saturating_sub(1))
}

/// Where a new activity goes: before the first one that starts later.
pub fn insert_index(list: &[Activity], start_time: &str) -> usize {
    list.iter().position(|a| a.start_time.as_str() > start_time).unwrap_or(list.len())
}

pub async fn save(mut draft: Signal<Draft>) -> Result<(), ApiError> {
    let d = draft.peek().clone();
    let Some(period) = d.period else { return Ok(()) };
    let list = api::put_routine(&d.token, period, &d.list).await?;
    let pending = api::routine_pending().await;
    let mut w = draft.write();
    w.pending = pending;
    w.list = list;
    w.dirty = false;
    w.reordered = false;
    w.just_saved = true;
    Ok(())
}

#[component]
pub fn ParentSchedule() -> Element {
    let mut draft = use_draft();
    let nav = navigator();
    let token = token();
    let mut period = use_signal(|| draft.peek().period.unwrap_or(Period::Morning));
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);

    let my_token = token.clone();
    use_resource(move || {
        let token = token.clone();
        let p = period();
        async move {
            if let Err(e) = ensure_loaded(draft, token, p).await {
                error.set(Some(e.message));
            }
        }
    });

    let save_all = move |_| async move {
        busy.set(true);
        let res = save(draft).await;
        busy.set(false);
        if let Err(e) = res {
            error.set(Some(e.message));
        }
    };

    // Row being dragged: (index, pointer y at start, current offset).
    let mut drag = use_signal(|| None::<(usize, f64, f64)>);
    let mut move_row = move |from: usize, to: usize| {
        let mut d = draft.write();
        let to = to.min(d.list.len().saturating_sub(1));
        if from != to {
            reorder(&mut d.list, from, to);
            d.dirty = true;
            d.reordered = true;
        }
    };
    let drop_row = move |_| {
        if let Some((i, _, dy)) = drag.take() {
            let len = draft.peek().list.len();
            move_row(i, drop_index(i, dy, len));
        }
    };
    let discard = move |_| {
        let token = draft.peek().token.clone();
        let p = period();
        error.set(None);
        spawn(async move {
            draft.write().token.clear(); // forces a reload from the server
            if let Err(e) = ensure_loaded(draft, token, p).await {
                error.set(Some(e.message));
            }
        });
    };

    let d = draft();
    if d.just_saved {
        return rsx! {
            ParentShell { title: "Thời gian biểu", subtitle: SUBTITLE, tab: 0,
                action: rsx! {
                    button { class: "btn-primary block", onclick: move |_| { nav.push(Route::Routine {}); }, "Xem thời gian biểu của bé" }
                },
                section { class: "saved",
                    img { src: POBI_HAPPY, alt: "" }
                    h2 { "Đã cập nhật thời gian biểu" }
                    p { "Các hoạt động và từng bước nhỏ đã được lưu. Bé có thể bắt đầu theo thời gian biểu mới." }
                    if d.pending {
                        p { class: "hint", role: "status", "Đã lưu trên máy. Chưa có mạng nên sẽ tự đồng bộ lên máy chủ khi kết nối lại." }
                    }
                    button { class: "link center", onclick: move |_| draft.write().just_saved = false, "Tiếp tục chỉnh sửa" }
                }
            }
        };
    }

    // The draft is the source of truth; the resource can finish before this render subscribes to it.
    let shown = d.token == my_token && d.period == Some(period());
    rsx! {
        ParentShell { title: "Thời gian biểu", subtitle: SUBTITLE, tab: 0,
            action: rsx! {
                button { class: "btn-primary block", disabled: !d.dirty || busy(), onclick: save_all,
                    if busy() { "Đang lưu..." } else { "Lưu thay đổi" }
                }
            },
            div { class: "chips", role: "tablist",
                for p in Period::ALL {
                    button { class: if p == period() { "chip active" } else { "chip" }, role: "tab",
                        onclick: move |_| {
                            if p == period() {
                                return;
                            }
                            if draft.peek().dirty {
                                error.set(Some("Bạn lưu thay đổi trước khi đổi buổi nhé.".into()));
                            } else {
                                error.set(None);
                                period.set(p);
                            }
                        },
                        Icon { src: period_icon(p), size: 18 }
                        "{p.label()}"
                    }
                }
            }
            if let Some(msg) = error() {
                p { class: "form-error", role: "alert", "{msg}" }
            }
            if shown {
                div { class: "list-summary",
                    span {
                        if d.dirty && d.reordered { "Đã đổi thứ tự · Chưa lưu" }
                        else if d.dirty { "{d.list.len()} hoạt động · Chưa lưu" }
                        else { "{d.list.len()} hoạt động · {period().label()}" }
                    }
                    if d.dirty {
                        button { class: "link small", onclick: discard, "Bỏ thay đổi" }
                    } else {
                        span { "Kéo để sắp xếp" }
                    }
                }
                ul { class: "activity-list",
                    onpointermove: move |e| {
                        if let Some((i, y0, _)) = drag() {
                            drag.set(Some((i, y0, e.client_coordinates().y - y0)));
                        }
                    },
                    onpointerup: drop_row,
                    onpointercancel: drop_row,
                    onpointerleave: drop_row,
                    for (i, a) in d.list.iter().enumerate() {
                        li { class: if drag().is_some_and(|(j, ..)| j == i) { "activity-row dragging" } else { "activity-row" },
                            key: "{i}",
                            // Always set a value: an empty style leaves the old transform in place.
                            style: match drag() { Some((j, _, dy)) if j == i => format!("transform: translateY({dy}px)"), _ => "transform: none".into() },
                            span { class: "drag-handle", "aria-hidden": "true",
                                onpointerdown: move |e| drag.set(Some((i, e.client_coordinates().y, 0.0))),
                                Icon { src: ICON_REORDER, size: 20 }
                            }
                            // Screen readers can't drag: same move, as buttons.
                            button { class: "sr-only", onclick: move |_| move_row(i, i.saturating_sub(1)), "Chuyển {a.name} lên trên" }
                            button { class: "sr-only", onclick: move |_| move_row(i, i + 1), "Chuyển {a.name} xuống dưới" }
                            span { class: "activity-icon", Icon { src: activity_icon(&a.icon) } }
                            div { class: "activity-text",
                                h3 { "{a.name}" }
                                p { "{a.summary()}" }
                            }
                            button { class: "icon-btn", "aria-label": "Sửa {a.name}",
                                onclick: move |_| { nav.push(Route::ActivityEdit { id: i as i64 }); },
                                Icon { src: ICON_EDIT, size: 20 }
                            }
                        }
                    }
                }
                button { class: "btn-outline block add-activity", onclick: move |_| { nav.push(Route::ActivityNew {}); },
                    "+ Thêm hoạt động"
                }
                div { class: "note-card",
                    Icon { src: ICON_CHECKLIST, size: 20 }
                    p { "Đồng bộ từng bước và thời lượng với thời gian biểu của bé." }
                }
            } else {
                Loading {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorder_moves_one_item() {
        let mut v = vec!['a', 'b', 'c', 'd'];
        reorder(&mut v, 2, 3); // Ăn sáng below Đi học (S6-15)
        assert_eq!(v, ['a', 'b', 'd', 'c']);
        reorder(&mut v, 3, 0);
        assert_eq!(v, ['c', 'a', 'b', 'd']);
        reorder(&mut v, 1, 99);
        assert_eq!(v, ['c', 'b', 'd', 'a']);
    }

    #[test]
    fn drop_index_rounds_and_clamps() {
        assert_eq!(drop_index(2, 70.0, 4), 3);
        assert_eq!(drop_index(2, 20.0, 4), 2);
        assert_eq!(drop_index(1, -500.0, 4), 0);
        assert_eq!(drop_index(1, 500.0, 4), 3);
    }

    #[test]
    fn new_activity_goes_in_time_order() {
        let at = |t: &str| Activity { start_time: t.into(), ..Activity::default() };
        let list = [at("06:30"), at("06:40"), at("07:00"), at("07:30")];
        assert_eq!(insert_index(&list, "07:15"), 3); // Uống nước (S6-17)
        assert_eq!(insert_index(&list, "06:00"), 0);
        assert_eq!(insert_index(&list, "21:00"), 4);
        assert_eq!(insert_index(&list, "07:00"), 3); // same time: after the existing one
    }
}
