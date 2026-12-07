//! Child's routine (S4-01 overview, S4-02 / S6-21 step with honey timer, S4-03 between steps, S4-04 done).
use crate::auth::{self, use_auth};
use crate::components::*;
use crate::api;
use crate::Route;
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};
use shared::{format_duration, Activity, EventKind, Period};
use std::collections::HashSet;
use std::time::Duration;

/// Activities finished today, as `done_key`s; also saved on the device (see [`Saved`]).
pub type DoneToday = Signal<HashSet<String>>;

const SAVE_KEY: &str = "aura.routineToday";

/// What survives leaving the screen or restarting the app (REQ-05): today's finished activities and the step in progress.
#[derive(Serialize, Deserialize, Default)]
struct Saved {
    /// Local date "YYYY-M-D"; anything saved on another day is ignored.
    day: String,
    done: HashSet<String>,
    step: Option<SavedStep>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct SavedStep {
    period: Period,
    /// `done_key` of the activity, so a reordered list can't resume the wrong one.
    key: String,
    step: usize,
    left: u32,
}

/// Where to resume: the activity's position in `list`, if it is still there and the step still exists.
fn resume_at(saved: &SavedStep, period: Period, list: &[Activity]) -> Option<(usize, usize, u32)> {
    let act = list.iter().position(|a| done_key(period, a) == saved.key)?;
    (saved.period == period && saved.step < list[act].steps.len()).then_some((act, saved.step, saved.left))
}

pub fn done_key(period: Period, a: &Activity) -> String {
    format!("{}|{}|{}", period.as_str(), a.start_time, a.name)
}

/// The activity the child should do next.
pub fn first_pending(period: Period, list: &[Activity], done: &HashSet<String>) -> Option<usize> {
    list.iter().position(|a| !done.contains(&done_key(period, a)))
}

/// Honey left in the jar; untimed steps show a full jar.
pub fn jar_level(left: u32, total: u32) -> f64 {
    if total == 0 { 1.0 } else { left as f64 / total as f64 }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Overview,
    /// `left`: seconds remaining (unused for untimed steps).
    Step { act: usize, step: usize, left: u32 },
    Between { act: usize, next: usize },
    Done { act: usize },
}

#[component]
pub fn Routine() -> Element {
    let auth = use_auth();
    let nav = navigator();
    let mut done: DoneToday = use_context();
    let session = auth::session(auth);
    let token = session.as_ref().map(|s| s.token.clone()).unwrap_or_default();
    let child = session.map(|s| s.profile.display_alias).unwrap_or_default(); // used by the done screen

    let mut period = use_signal(|| Period::Morning);
    let mut list = use_signal(Vec::<Activity>::new);
    let mut mode = use_signal(|| Mode::Overview);
    let mut stars = use_signal(|| 0u32);
    let mut error = use_signal(|| None::<String>);
    // Local date; empty until the saved state has been read, so nothing is saved over it before then.
    let mut today = use_signal(String::new);
    let mut resume = use_signal(|| None::<SavedStep>);

    // Restore today's progress, else start on the period that matches the time of day.
    use_future(move || async move {
        let Ok(v) = document::eval(&format!(
            "const d = new Date(); return [d.getHours(), d.getFullYear() + '-' + (d.getMonth() + 1) + '-' + d.getDate(), localStorage.getItem('{SAVE_KEY}')]"
        ))
        .await
        else {
            return;
        };
        let h = v[0].as_u64().unwrap_or(8);
        let day = v[1].as_str().unwrap_or_default().to_string();
        let saved = v[2].as_str().and_then(|j| serde_json::from_str::<Saved>(j).ok()).filter(|s| s.day == day).unwrap_or_default();
        done.write().extend(saved.done);
        match saved.step {
            Some(st) => {
                period.set(st.period);
                resume.set(Some(st));
            }
            None => period.set(if h < 11 { Period::Morning } else if h < 17 { Period::Noon } else { Period::Evening }),
        }
        today.set(day);
    });

    // Resume the saved step once its period's list is here, whichever of the two arrives first.
    use_effect(move || {
        let Some(r) = resume() else { return };
        if let Some((act, step, left)) = resume_at(&r, period(), &list.read()) {
            resume.set(None);
            mode.set(Mode::Step { act, step, left });
        }
    });

    // Save on every change (the honey timer changes `mode` once a second).
    use_effect(move || {
        let (d, m, p) = (done.read().clone(), mode(), period());
        let day = today();
        if day.is_empty() {
            return;
        }
        let step = match m {
            Mode::Step { act, step, left } => list.peek().get(act).map(|a| SavedStep { period: p, key: done_key(p, a), step, left }),
            // Not resumed yet (the list is still loading): keep it saved.
            _ => resume.peek().clone(),
        };
        let json = serde_json::to_string(&Saved { day, done: d, step }).expect("routine state serializes");
        let eval = document::eval(&format!("localStorage.setItem('{SAVE_KEY}', await dioxus.recv())"));
        let _ = eval.send(json);
    });
    let t = token.clone();
    use_future(move || {
        let t = t.clone();
        async move {
            if let Ok(s) = api::get_stars(&t).await {
                stars.set(s.stars);
            }
        }
    });
    let t = token.clone();
    use_resource(move || {
        let t = t.clone();
        let p = period();
        async move {
            match api::get_routine(&t, p).await {
                Ok(l) => {
                    list.set(l);
                    error.set(None);
                }
                Err(e) => error.set(Some(e.message)),
            }
        }
    });

    let t = token.clone();
    let mut finish_step = move |act: usize, step: usize| {
        let Some(a) = list.peek().get(act).cloned() else { return };
        let t = t.clone();
        let name = a.name.clone();
        let last = step + 1 >= a.steps.len();
        if last {
            done.write().insert(done_key(period(), &a));
            mode.set(Mode::Done { act });
        } else {
            mode.set(Mode::Between { act, next: step + 1 });
        }
        spawn(async move {
            let _ = api::post_event(&t, EventKind::RoutineStepDone, &name).await;
            if last {
                if let Ok(s) = api::post_event(&t, EventKind::RoutineActivityDone, &name).await {
                    stars.set(s.stars);
                }
            }
        });
    };
    let mut start_step = move |act: usize, step: usize| {
        let left = list.peek().get(act).and_then(|a| a.steps.get(step)).map_or(0, |s| s.duration_secs);
        mode.set(Mode::Step { act, step, left });
    };

    // Honey timer: one tick per second; an empty jar finishes the step.
    let tick_finish = finish_step.clone();
    use_future(move || {
        let mut finish = tick_finish.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let Mode::Step { act, step, left } = mode() else { continue };
                // Paused while the app is in the background (REQ-05).
                if document::eval("return document.hidden").await.ok().and_then(|v| v.as_bool()).unwrap_or(false) {
                    continue;
                }
                let timed = list.peek().get(act).and_then(|a| a.steps.get(step)).is_some_and(|s| s.duration_secs > 0);
                if !timed {
                    continue;
                }
                if left <= 1 {
                    finish(act, step);
                } else {
                    mode.set(Mode::Step { act, step, left: left - 1 });
                }
            }
        }
    });

    let heading = match period() {
        Period::Morning => "Buổi sáng của bé",
        Period::Noon => "Buổi trưa của bé",
        Period::Evening => "Buổi tối của bé",
    };
    let title = match mode() {
        Mode::Step { act, .. } => list.read().get(act).map(|a| a.name.to_uppercase()),
        Mode::Between { act, .. } => list.read().get(act).map(|a| a.name.clone()),
        _ => None,
    }
    .unwrap_or_else(|| "Thời khóa biểu của bé".into());
    let header = rsx! {
        header { class: "kid-bar",
            button { class: "back-btn", "aria-label": "Quay lại",
                onclick: move |_| if mode() == Mode::Overview { nav.go_back(); } else { mode.set(Mode::Overview); },
                Icon { src: ICON_BACK, size: 20 }
            }
            h2 { "{title}" }
            StarCount { stars: stars() }
        }
    };

    let items = list();
    let body = match mode() {
        Mode::Overview => {
            let d = done.read().clone();
            let current = first_pending(period(), &items, &d);
            let left = items.len() - items.iter().filter(|a| d.contains(&done_key(period(), a))).count();
            rsx! {
                section { class: "kid-hello",
                    h1 { "{heading}" }
                    p { if left == 0 { "Bé đã làm xong hết rồi. Giỏi quá!" } else { "Mình cùng làm từng việc một nhé." } }
                }
                div { class: "chips segmented", role: "tablist",
                    for p in Period::ALL {
                        button { class: if p == period() { "chip active" } else { "chip" }, role: "tab",
                            onclick: move |_| period.set(p), "{p.label()}" }
                    }
                }
                if let Some(msg) = error() {
                    p { class: "form-error", role: "alert", "{msg}" }
                }
                ul { class: "kid-list",
                    for (i, a) in items.iter().enumerate() {
                        if d.contains(&done_key(period(), a)) {
                            li { class: "kid-item done", key: "{i}",
                                span { class: "activity-icon", Icon { src: ICON_DONE, size: 24 } }
                                div { class: "activity-text", h3 { "{i + 1}. {a.name}" } p { "Bé đã làm xong rồi" } }
                                span { class: "kid-tag", "Xong" }
                            }
                        } else if Some(i) == current {
                            li { class: "kid-item current", key: "{i}",
                                div { class: "kid-item-row",
                                    span { class: "activity-icon", Icon { src: activity_icon(&a.icon), size: 28 } }
                                    div { class: "activity-text", h3 { "{i + 1}. {a.name}" } p { "Đang tới lượt · {a.steps.len()} bước" } }
                                }
                                button { class: "btn-primary block", onclick: move |_| start_step(i, 0), "Bắt đầu" }
                            }
                        } else {
                            li { class: "kid-item", key: "{i}",
                                span { class: "activity-icon", Icon { src: activity_icon(&a.icon), size: 28 } }
                                div { class: "activity-text", h3 { "{i + 1}. {a.name}" } p { "Sắp tới" } }
                            }
                        }
                    }
                }
                p { class: "kid-foot", "Mỗi bước nhỏ, bé thêm tự lập." }
            }
        }
        Mode::Step { act, step, left } => {
            let Some(a) = items.get(act) else { return rsx! {} };
            rsx! { StepCard { activity: a.clone(), step, left } }
        }
        Mode::Between { act, next } => {
            let Some(a) = items.get(act) else { return rsx! {} };
            let s = &a.steps[next];
            rsx! {
                section { class: "praise-card",
                    img { src: POBI_HAPPY, alt: "" }
                    div {
                        Icon { src: ICON_DONE, size: 24 }
                        h2 { "XONG BƯỚC {next}!" }
                        p { "Bé làm rất cẩn thận." }
                    }
                }
                div { class: "step-now",
                    p { "TIẾP THEO · BƯỚC {next + 1}" }
                    h1 { "{s.title}" }
                    if !s.description.is_empty() {
                        p { "{s.description}" }
                    }
                }
                section { class: "timer-card",
                    LiquidTimer { level: 1.0 }
                    h3 { "Bình đã đầy lại" }
                    p { "Vừa đủ cho bước {s.title.to_lowercase()}." }
                    if s.duration_secs > 0 {
                        span { class: "kid-tag", "{format_duration(s.duration_secs)} · Chưa bắt đầu" }
                    } else {
                        span { class: "kid-tag", "Không hẹn giờ" }
                    }
                }
                p { class: "kid-foot", "Sẵn sàng rồi mình mới bắt đầu nhé." }
            }
        }
        Mode::Done { act } => {
            let name = items.get(act).map(|a| a.name.to_lowercase()).unwrap_or_default();
            let steps = items.get(act).map_or(0, |a| a.steps.len());
            rsx! {
                section { class: "done-hero",
                    div { class: "done-pobi",
                        img { src: POBI_HAPPY, alt: "" }
                        span { class: "badge", Icon { src: ICON_DONE, size: 24 } }
                    }
                    span { class: "kid-tag wide", "Bé giỏi tự lập" }
                    h1 { "Bé {child} đã {name} xong!" }
                    p { "Pobi khen bé đã làm xong cả {steps} bước {name}." }
                }
                div { class: "note-card reward",
                    Icon { src: ICON_STAR, size: 28 }
                    div {
                        p { "Thưởng tự lập" }
                        h3 { "+{EventKind::RoutineActivityDone.stars()} Sao" }
                    }
                }
            }
        }
    };

    let action = match mode() {
        Mode::Overview => rsx! {},
        Mode::Step { act, step, .. } => rsx! { SwipeToComplete { oncomplete: move |_| finish_step(act, step) } },
        Mode::Between { act, next } => rsx! {
            button { class: "btn-primary block", onclick: move |_| start_step(act, next), "Bắt đầu bước {next + 1}" }
        },
        Mode::Done { .. } => {
            let next = first_pending(period(), &items, &done.read()).map(|i| items[i].name.clone());
            let has_next = next.is_some();
            rsx! {
                if let Some(n) = next {
                    button { class: "btn-primary block", onclick: move |_| mode.set(Mode::Overview), "Tiếp tục: {n}" }
                }
                button { class: if has_next { "btn-outline block" } else { "btn-primary block" }, onclick: move |_| mode.set(Mode::Overview), "Quay lại lịch trình" }
            }
        }
    };

    rsx! {
        div { class: "screen",
            div { class: "screen-body kid", {header} {body} }
            footer { class: "gate-actions", {action} }
        }
    }
}

/// The step screen's body (S4-02): title, honey timer and step list.
#[component]
fn StepCard(activity: Activity, step: usize, left: u32) -> Element {
    let a = &activity;
    let s = &a.steps[step];
    rsx! {
        div { class: "step-now",
            p { "BƯỚC {step + 1} · ĐANG LÀM" }
            h1 { "{s.title}" }
        }
        section { class: "timer-card",
            div { class: "timer-stage",
                LiquidTimer { level: jar_level(left, s.duration_secs) }
                img { class: "timer-pobi", src: POBI_SPEAKING, alt: "" }
            }
            h3 { if !a.note.is_empty() { "{a.note}" } else if !s.description.is_empty() { "{s.description}" } else { "Bé làm từ từ nhé" } }
            if s.duration_secs > 0 {
                p { "Mật ong rút chậm, bé cứ thong thả." }
                // No numbers counting down (NFR-SENS-05): the honey jar alone shows time passing.
                span { class: "kid-tag", "Bước {step + 1} · {format_duration(s.duration_secs)}" }
            } else {
                p { "Làm xong thì gạt nút bên dưới." }
            }
        }
        StepList { activity: a.clone(), current: step }
    }
}

/// S6-21 / S6-22: what the child will see for one step of the routine being edited, jar half full; nothing is saved or counted.
#[component]
pub fn ActivityPreview(id: i64, step: usize) -> Element {
    let nav = navigator();
    let token = auth::session(use_auth()).map(|s| s.token).unwrap_or_default();
    let draft = super::parent::use_draft();
    let mut stars = use_signal(|| 0u32);
    use_resource(move || {
        let t = token.clone();
        async move {
            if let Ok(s) = api::get_stars(&t).await {
                stars.set(s.stars);
            }
        }
    });
    let Some(a) = draft.read().list.get(id as usize).cloned().filter(|a| step < a.steps.len()) else {
        return rsx! { div { class: "screen", p { "Không tìm thấy bước này." } } };
    };
    let left = a.steps[step].duration_secs / 2;
    rsx! {
        div { class: "screen",
            div { class: "screen-body kid",
                header { class: "kid-bar",
                    button { class: "back-btn", "aria-label": "Quay lại", onclick: move |_| { nav.replace(Route::Home {}); }, Icon { src: ICON_BACK, size: 20 } }
                    h2 { "{a.name.to_uppercase()}" }
                    StarCount { stars: stars() }
                }
                StepCard { activity: a, step, left }
            }
            footer { class: "gate-actions",
                button { class: "btn-primary block", onclick: move |_| nav.go_back(), "QUAY LẠI CHỈNH CÁC BƯỚC" }
            }
        }
    }
}

#[component]
fn StepList(activity: Activity, current: usize) -> Element {
    rsx! {
        section { class: "kid-steps",
            h3 { "{activity.steps.len()} bước {activity.name.to_lowercase()}" }
            ol {
                for (i, s) in activity.steps.iter().enumerate() {
                    li { class: if i == current { "now" } else if i < current { "done" } else { "" }, key: "{i}",
                        if i < current {
                            Icon { src: ICON_DONE, size: 24 }
                        } else {
                            span { class: "step-no", "{i + 1}" }
                        }
                        div {
                            h4 { "{s.title}" }
                            p { if i < current { "Xong" } else if i == current { "Đang làm" } else { "Sắp tới" } }
                        }
                    }
                }
            }
        }
    }
}

// shortcut: the knob travel assumes a phone-width track (~220px); measure the track if tablets matter
const SWIPE_PX: f64 = 220.0;

/// "Gạt để hoàn thành": drag the knob to the right end so a stray tap doesn't finish the step.
#[component]
fn SwipeToComplete(oncomplete: EventHandler<()>) -> Element {
    let mut start = use_signal(|| None::<f64>);
    let mut dx = use_signal(|| 0.0f64);
    let end = move |_| {
        if start.take().is_some() {
            if dx() >= SWIPE_PX * 0.8 {
                oncomplete.call(());
            }
            dx.set(0.0);
        }
    };
    rsx! {
        div { class: "swipe",
            onpointermove: move |e| {
                if let Some(x0) = start() {
                    dx.set((e.client_coordinates().x - x0).clamp(0.0, SWIPE_PX));
                }
            },
            onpointerup: end,
            onpointercancel: end,
            onpointerleave: end,
            span { class: "swipe-knob", style: "transform: translateX({dx}px)", "aria-hidden": "true",
                onpointerdown: move |e| start.set(Some(e.client_coordinates().x)),
                Icon { src: ICON_ARROW_RIGHT }
            }
            span { class: "swipe-hint", "Gạt sang phải khi bé làm xong" }
            // Screen readers can't drag: same action as a button.
            button { class: "sr-only", onclick: move |_| oncomplete.call(()), "Hoàn thành bước này" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(name: &str, time: &str) -> Activity {
        Activity { name: name.into(), start_time: time.into(), ..Activity::default() }
    }

    #[test]
    fn next_activity_skips_finished_ones() {
        let list = [act("Gấp chăn", "06:30"), act("Đánh răng", "06:40"), act("Ăn sáng", "07:00")];
        let mut done = HashSet::new();
        assert_eq!(first_pending(Period::Morning, &list, &done), Some(0));
        done.insert(done_key(Period::Morning, &list[0]));
        assert_eq!(first_pending(Period::Morning, &list, &done), Some(1));
        // Same activity in another period is a different key.
        assert_eq!(first_pending(Period::Evening, &list, &done), Some(0));
        done.extend(list.iter().map(|a| done_key(Period::Morning, a)));
        assert_eq!(first_pending(Period::Morning, &list, &done), None);
    }

    #[test]
    fn resume_finds_the_same_activity_even_if_the_list_changed() {
        let mut brush = act("Đánh răng", "06:40");
        brush.steps = vec![shared::Step::default(); 3];
        let saved = SavedStep { period: Period::Morning, key: done_key(Period::Morning, &brush), step: 2, left: 20 };
        assert_eq!(resume_at(&saved, Period::Morning, &[brush.clone()]), Some((0, 2, 20)));
        // Moved down the list.
        assert_eq!(resume_at(&saved, Period::Morning, &[act("Gấp chăn", "06:30"), brush.clone()]), Some((1, 2, 20)));
        // Deleted, step removed, or another period.
        assert_eq!(resume_at(&saved, Period::Morning, &[act("Gấp chăn", "06:30")]), None);
        brush.steps.truncate(2);
        assert_eq!(resume_at(&saved, Period::Morning, &[brush.clone()]), None);
        assert_eq!(resume_at(&saved, Period::Evening, &[brush]), None);
    }

    #[test]
    fn jar_empties_with_time() {
        assert_eq!(jar_level(30, 30), 1.0);
        assert_eq!(jar_level(15, 30), 0.5);
        assert_eq!(jar_level(0, 30), 0.0);
        assert_eq!(jar_level(0, 0), 1.0);
    }
}
