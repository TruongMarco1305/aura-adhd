//! S6-04 create a story, S6-05 review the draft, S6-06 approved.
use super::shell::ParentShell;
use crate::auth::{self, use_auth};
use crate::components::*;
use crate::{api, Route};
use dioxus::prelude::*;
use shared::{NewStory, Story, StoryPage, StoryStatus, StorySummary, UpdateStory};

const SUBTITLE: &str = "Cùng bé làm quen với điều mới.";

fn token() -> String {
    auth::session(use_auth()).map(|s| s.token).unwrap_or_default()
}

#[component]
pub fn ParentStories() -> Element {
    let nav = navigator();
    let token = token();
    let mut topic = use_signal(String::new);
    let mut context = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut list = use_signal(|| None::<Vec<StorySummary>>);

    let t = token.clone();
    use_resource(move || {
        let t = t.clone();
        async move {
            match api::list_stories(&t, false).await {
                Ok(l) => list.set(Some(l)),
                Err(e) => error.set(Some(e.message)),
            }
        }
    });

    let create = move |_| {
        let token = token.clone();
        async move {
            if topic().trim().is_empty() {
                error.set(Some("Bạn nhập chủ đề truyện nhé.".into()));
                return;
            }
            busy.set(true);
            error.set(None);
            let res = api::create_story(&token, &NewStory { topic: topic(), context: context() }).await;
            busy.set(false);
            match res {
                Ok(s) => {
                    nav.push(Route::StoryEdit { id: s.id });
                }
                Err(e) => error.set(Some(e.message)),
            }
        }
    };

    rsx! {
        ParentShell { title: "Tạo truyện cho bé", subtitle: SUBTITLE, tab: 1,
            action: rsx! {
                button { class: "btn-primary block", disabled: busy(), onclick: create,
                    if busy() { "Đang tạo..." } else { "Tạo truyện" }
                }
            },
            section { class: "form",
                label { class: "form-field",
                    span { "Chủ đề" }
                    input { class: "box", value: "{topic}", maxlength: "80", placeholder: "Ví dụ: Đi khám bác sĩ", oninput: move |e| topic.set(e.value()) }
                }
                label { class: "form-field",
                    span { "Bối cảnh thêm (không bắt buộc)" }
                    textarea { class: "box area", value: "{context}", maxlength: "300", rows: "3",
                        placeholder: "Ví dụ: Hôm nay bé cùng bố mẹ đến phòng khám. (Đừng ghi tên thật hay số điện thoại.)", oninput: move |e| context.set(e.value()) }
                }
            }
            if busy() {
                div { class: "note-card", role: "status",
                    Icon { src: ICON_TIMER, size: 20 }
                    div {
                        h3 { "Đang tạo câu chuyện…" }
                        p { "Vui lòng chờ trong giây lát. Bạn sẽ được xem và sửa nội dung trước khi duyệt." }
                    }
                }
            }
            div { class: "note-card",
                Icon { src: ICON_LOCK_CLOSED, size: 20 }
                div {
                    h3 { "Chỉ hiển thị khi phụ huynh duyệt" }
                    p { "Truyện cần được bạn kiểm tra trước khi xuất bản cho bé." }
                }
            }
            if let Some(msg) = error() {
                p { class: "form-error", role: "alert", "{msg}" }
            }
            match list() {
                Some(l) if !l.is_empty() => rsx! {
                    section { class: "form",
                        h2 { "Truyện của bé" }
                        ul { class: "activity-list",
                            for s in l {
                                li { class: "activity-row", key: "{s.id}", onclick: move |_| { nav.push(Route::StoryEdit { id: s.id }); },
                                    span { class: "activity-icon", Icon { src: ICON_BOOK } }
                                    div { class: "activity-text",
                                        h3 { "{s.title}" }
                                        p { if s.status == StoryStatus::Approved { "Đã duyệt · {s.pages} trang" } else { "Chờ phụ huynh duyệt · {s.pages} trang" } }
                                    }
                                    Icon { src: ICON_ARROW_RIGHT, size: 20 }
                                }
                            }
                        }
                    }
                },
                _ => rsx! {},
            }
        }
    }
}

#[component]
pub fn StoryEdit(id: i64) -> Element {
    let nav = navigator();
    let token = token();
    let mut story = use_signal(|| None::<Story>);
    let mut editing = use_signal(|| false);
    let mut title = use_signal(String::new);
    let mut texts = use_signal(Vec::<String>::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);

    let t = token.clone();
    use_resource(move || {
        let t = t.clone();
        async move {
            match api::get_story(&t, id).await {
                Ok(s) => story.set(Some(s)),
                Err(e) => error.set(Some(e.message)),
            }
        }
    });

    let Some(s) = story() else {
        return rsx! {
            ParentShell { title: "Truyện cho bé", subtitle: SUBTITLE, tab: 1,
                action: rsx! { button { class: "btn-outline block", onclick: move |_| { nav.replace(Route::Home {}); }, "Quay lại" } },
                if let Some(msg) = error() { p { class: "form-error", role: "alert", "{msg}" } } else { Loading {} }
            }
        };
    };
    let approved = s.status == StoryStatus::Approved;

    let t = token.clone();
    let save = move |_| {
        let t = t.clone();
        async move {
            let Some(cur) = story.peek().clone() else { return };
            let pages = cur
                .pages
                .iter()
                .zip(texts.peek().iter())
                .map(|(p, text)| StoryPage { sentence_type: p.sentence_type, text: text.clone() })
                .collect();
            busy.set(true);
            let res = api::update_story(&t, id, &UpdateStory { title: title(), pages }).await;
            busy.set(false);
            match res {
                Ok(s) => {
                    story.set(Some(s));
                    editing.set(false);
                    error.set(None);
                }
                Err(e) => error.set(Some(e.message)),
            }
        }
    };
    let t = token.clone();
    let approve = move |_| {
        let t = t.clone();
        async move {
            busy.set(true);
            let res = api::approve_story(&t, id).await;
            busy.set(false);
            match res {
                Ok(s) => {
                    story.set(Some(s));
                    error.set(None);
                }
                Err(e) => error.set(Some(e.message)),
            }
        }
    };
    let t = token.clone();
    let discard = move |_| {
        let t = t.clone();
        async move {
            match api::delete_story(&t, id).await {
                Ok(()) => nav.go_back(),
                Err(e) => error.set(Some(e.message)),
            }
        }
    };

    let start_edit = {
        let s = s.clone();
        move |_| {
            title.set(s.title.clone());
            texts.set(s.pages.iter().map(|p| p.text.clone()).collect());
            editing.set(true);
        }
    };
    let action = if approved {
        rsx! {
            button { class: "btn-primary block", onclick: move |_| { nav.push(Route::StoryRead { id }); }, "Xem truyện" }
            button { class: "btn-outline block", onclick: move |_| { nav.replace(Route::ParentStories {}); }, "Quay lại danh sách truyện" }
        }
    } else if editing() {
        rsx! {
            button { class: "btn-primary block", disabled: busy(), onclick: save, if busy() { "Đang lưu..." } else { "Lưu chỉnh sửa" } }
            button { class: "btn-outline block", onclick: move |_| editing.set(false), "Hủy" }
        }
    } else {
        rsx! {
            div { class: "action-row",
                button { class: "btn-outline block", onclick: start_edit.clone(), "Sửa câu chữ" }
                button { class: "btn-outline block", onclick: discard, "Xóa" }
            }
            button { class: "btn-primary block", disabled: busy(), onclick: approve, "Duyệt & xuất bản cho bé" }
        }
    };
    let shown_title = s.title.clone();

    rsx! {
        ParentShell { title: "{shown_title}", subtitle: if approved { "Truyện đã sẵn sàng để cùng bé đọc." } else { "Đọc và điều chỉnh để phù hợp với bé." }, tab: 1, action,
            span { class: if approved { "kid-tag ok" } else { "kid-tag" },
                if approved { "✓ Đã duyệt" } else { "Chờ phụ huynh duyệt" }
            }
            if editing() {
                label { class: "form-field",
                    span { "Tên truyện" }
                    input { class: "box", value: "{title}", maxlength: "80", oninput: move |e| title.set(e.value()) }
                }
            } else {
            }
            for (i, page) in s.pages.iter().enumerate() {
                section { class: "story-part", key: "{i}",
                    div { class: "part-head",
                        h3 { "{page.sentence_type.label()}" }
                        if !approved && !editing() {
                            button { class: "link small", onclick: start_edit.clone(), "Sửa" }
                        }
                    }
                    if editing() {
                        textarea { class: "box area", rows: "3", maxlength: "300", value: "{texts.read().get(i).cloned().unwrap_or_default()}",
                            "aria-label": "{page.sentence_type.label()}",
                            oninput: move |e| { if let Some(t) = texts.write().get_mut(i) { *t = e.value(); } } }
                    } else {
                        p { "{page.text}" }
                    }
                }
            }
            if approved {
                div { class: "note-card",
                    Icon { src: ICON_DONE, size: 20 }
                    p { "Bạn đã duyệt nội dung. Bé có thể xem câu chuyện này trong thư viện truyện." }
                }
            }
            if let Some(msg) = error() {
                p { class: "form-error", role: "alert", "{msg}" }
            }
            if !approved && !editing() {
                p { class: "kid-foot", "Đây là câu chuyện minh họa. Nội dung chưa hiển thị cho bé cho đến khi bạn duyệt." }
            }
        }
    }
}
