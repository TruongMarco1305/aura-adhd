//! S5 Góc Bình Yên: breathe in, blow into the microphone to grow a bubble, pop it, three times.
use crate::auth::{self, use_auth};
use super::aac::card_icon;
use crate::components::*;
use crate::{api, native, Route};
use dioxus::prelude::*;
use shared::EventKind;
use std::time::Duration;

pub const ROUNDS: usize = 3;
const INHALE_SECS: f64 = 4.0;
/// Seconds of steady breath that fill the bubble.
const BLOW_TARGET_SECS: f64 = 1.5;
/// Loudness is in dBFS (0 = loudest the mic reports). What the mic sends for silence or no signal.
const SILENCE_DB: f64 = -100.0;
/// How many dB above the room's background loudness a breath must be; the background is measured while breathing in.
const BLOW_MARGIN_DB: f64 = 6.0;
/// Same limits as the earlier linear calibration (0.25 and 0.95 of RMS×6) on test phones.
const MIN_THRESHOLD_DB: f64 = -28.0;
const MAX_THRESHOLD_DB: f64 = -16.0;
/// Loudness used while the "hold the button" fallback is pressed: always above the threshold.
const HOLD_LEVEL: f64 = 0.0;
/// Set once the child's parent has read why the microphone is needed, so the explanation shows before the system prompt only.
const RATIONALE_KEY: &str = "aura.micRationale";
const POP_SECS: f64 = 1.8;
const TICK_MS: u64 = 100;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    /// Seconds spent breathing in.
    Inhale(f64),
    /// Seconds of breath so far.
    Exhale(f64),
    /// Seconds since the bubble popped.
    Pop(f64),
    Calm,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Breath {
    /// Bubbles popped so far.
    pub round: usize,
    pub phase: Phase,
    /// Background loudness, averaged over the inhale phases.
    pub base: f64,
}

impl Breath {
    pub fn new() -> Self {
        Breath { round: 0, phase: Phase::Inhale(0.0), base: SILENCE_DB }
    }

    /// Loudness that counts as blowing.
    pub fn threshold(self) -> f64 {
        (self.base + BLOW_MARGIN_DB).clamp(MIN_THRESHOLD_DB, MAX_THRESHOLD_DB)
    }

    /// Advances by `dt` seconds with microphone `level` in dBFS.
    pub fn tick(mut self, level: f64, dt: f64) -> Self {
        let phase = match self.phase {
            Phase::Inhale(t) => {
                self.base += (level - self.base) * 0.15;
                if t + dt >= INHALE_SECS { Phase::Exhale(0.0) } else { Phase::Inhale(t + dt) }
            }
            Phase::Exhale(b) => {
                // Silence drains the bubble slowly, so a short pause doesn't undo everything.
                let b = if level >= self.threshold() { b + dt } else { (b - dt * 0.5).max(0.0) };
                if b >= BLOW_TARGET_SECS { Phase::Pop(0.0) } else { Phase::Exhale(b) }
            }
            Phase::Pop(t) if t + dt >= POP_SECS => {
                let round = self.round + 1;
                let phase = if round >= ROUNDS { Phase::Calm } else { Phase::Inhale(0.0) };
                return Breath { round, phase, ..self };
            }
            Phase::Pop(t) => Phase::Pop(t + dt),
            Phase::Calm => Phase::Calm,
        };
        Breath { phase, ..self }
    }

    /// Bubble size from 0.4 to 1.0 of its full width.
    pub fn bubble(self) -> f64 {
        match self.phase {
            Phase::Inhale(t) => 0.4 + 0.15 * (t / INHALE_SECS),
            Phase::Exhale(b) => 0.55 + 0.45 * (b / BLOW_TARGET_SECS),
            Phase::Pop(_) | Phase::Calm => 1.0,
        }
    }

    /// How full the progress bar is, 0 to 1.
    pub fn progress(self) -> f64 {
        match self.phase {
            Phase::Inhale(t) => t / INHALE_SECS,
            Phase::Exhale(b) => b / BLOW_TARGET_SECS,
            Phase::Pop(_) | Phase::Calm => 1.0,
        }
    }

    pub fn done(self) -> bool {
        self.phase == Phase::Calm
    }
}

/// Calm sounds: label, icon key, sound kind for [`native::ambient`].
const AMBIENT: [(&str, &str, &str); 3] = [("Mưa rơi", "rainy", "rain"), ("Gió nhẹ", "leaf", "wind"), ("Sóng biển", "water", "waves")];

const ICON_MIC: Asset = asset!("/assets/ionicons/mic.svg");
const ICON_CIRCLE: Asset = asset!("/assets/ionicons/ellipse-outline.svg");

/// Feeds microphone loudness into `level`; the JS side keeps running until stop_mic() or its 30 s cap.
async fn listen(mut level: Signal<f64>, mut mic_ok: Signal<bool>) {
    let mut mic = native::start_mic();
    while let Ok(v) = mic.recv::<Option<f64>>().await {
        match v {
            Some(db) => level.set(db),
            None => {
                mic_ok.set(false);
                level.set(SILENCE_DB);
            }
        }
    }
}

/// Five-point star, drawn as SVG so it stays sharp at any size.
#[component]
fn StarShape(class: String) -> Element {
    rsx! {
        svg { class: "{class}", view_box: "0 0 24 24", "aria-hidden": "true",
            polygon { points: "12,1.8 15.1,8.4 22.3,9.3 17,14.2 18.5,21.3 12,17.7 5.5,21.3 7,14.2 1.7,9.3 8.9,8.4" }
        }
    }
}

#[component]
pub fn Calm() -> Element {
    let auth = use_auth();
    let nav = navigator();
    let token = auth::session(auth).map(|s| s.token).unwrap_or_default();

    let mut state = use_signal(Breath::new);
    let level = use_signal(|| SILENCE_DB);
    let mut hold = use_signal(|| false);
    let mut mic_ok = use_signal(|| true);
    let mut sound = use_signal(|| 0usize);
    // UC-02: the chosen sound plays while the child is here, and stops when they leave.
    use_effect(move || native::ambient(Some(AMBIENT[sound()].2)));
    use_drop(|| native::ambient(None));
    let mut stars = use_signal(|| None::<u32>);

    // None while we don't know yet whether the microphone explanation was shown before.
    let mut rationale = use_signal(|| None::<bool>);
    let mut exit_press = use_signal(|| 0u32);
    let mut exit_held = use_signal(|| false);

    use_future(move || async move {
        let seen = document::eval(&format!("return localStorage.getItem('{RATIONALE_KEY}')")).await.ok().is_some_and(|v| !v.is_null());
        rationale.set(Some(!seen));
        if seen {
            listen(level, mic_ok).await;
        }
    });
    use_drop(native::stop_mic);

    // The game clock.
    let t = token.clone();
    use_future(move || {
        let t = t.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_millis(TICK_MS)).await;
                // The game waits while the microphone explanation is on screen.
                if rationale() != Some(false) {
                    continue;
                }
                let now = state.peek().to_owned();
                // Holding the button counts as blowing, but never as background noise while breathing in.
                let l = if hold() && !matches!(now.phase, Phase::Inhale(_)) { HOLD_LEVEL } else { level() };
                let next = now.tick(l, TICK_MS as f64 / 1000.0);
                if next != now {
                    state.set(next);
                }
                // The hold button disappears when the bubble pops, so its pointerup never comes.
                if !matches!(next.phase, Phase::Exhale(_)) && *hold.peek() {
                    hold.set(false);
                }
                if next.done() && !now.done() {
                    native::stop_mic();
                    if let Ok(s) = api::post_event(&t, EventKind::CalmDone, "").await {
                        stars.set(Some(s.stars));
                    }
                }
            }
        }
    });

    let s = state();
    let (face, title, sub, caption) = match s.phase {
        Phase::Inhale(_) => (POBI_LISTENING, "Cùng hít vào sâu nào", "Đang hít vào thật chậm...", "Hít sâu bằng mũi... rồi thổi nhẹ nào"),
        Phase::Exhale(_) => (POBI_SPEAKING, "Thổi vào micro để bóng to lên", "Đang thở ra thật dài...", "Hít sâu bằng mũi... rồi thổi nhẹ nào"),
        Phase::Pop(_) => (POBI_HAPPY, "Thành công rồi", "Bóng đã bay lên!", "Hít sâu bằng mũi... rồi thổi nhẹ nào"),
        Phase::Calm => (POBI_HAPPY, "Bé đã bình tĩnh lại rồi", "Pobi tự hào về bé lắm", "Bé làm tốt lắm"),
    };
    let popping = matches!(s.phase, Phase::Pop(_));
    let pct = (s.progress() * 100.0).round();

    rsx! {
        div { class: "screen",
            div { class: if popping || s.done() { "screen-body calm sparkle" } else { "screen-body calm" },
                header { class: "kid-bar",
                    // Hold 1 s to leave, so a stray tap doesn't end the calm-down; the system Back key still works.
                    button { class: if exit_held() { "back-btn hold-exit holding" } else { "back-btn hold-exit" },
                        "aria-label": "Giữ 1 giây để quay lại",
                        onpointerdown: move |_| {
                            let press = exit_press() + 1;
                            exit_press.set(press);
                            exit_held.set(true);
                            spawn(async move {
                                tokio::time::sleep(Duration::from_secs(1)).await;
                                if exit_held() && exit_press() == press {
                                    nav.go_back();
                                }
                            });
                        },
                        onpointerup: move |_| exit_held.set(false),
                        onpointerleave: move |_| exit_held.set(false),
                        onpointercancel: move |_| exit_held.set(false),
                        Icon { src: ICON_BACK, size: 20 }
                    }
                    h2 { "GÓC BÌNH YÊN" }
                }
                section { class: "sound-card",
                    p { "Âm thanh xoa dịu" }
                    div { class: "sound-pills", role: "radiogroup",
                        for (i, (name, icon, _)) in AMBIENT.into_iter().enumerate() {
                            button { class: if sound() == i { "active" } else { "" }, role: "radio", "aria-checked": "{sound() == i}", key: "{i}",
                                onclick: move |_| sound.set(i),
                                Icon { src: card_icon(icon), size: 14 }
                                "{name}"
                            }
                        }
                    }
                }
                div { class: "calm-bear",
                    img { src: face, alt: "Pobi" }
                    p { "Pobi: “{caption}”" }
                }
                div { class: "bubble-stage",
                    if s.done() {
                        // All three bubbles are popped: the last star stays.
                        StarShape { class: "star rest" }
                    } else {
                        div { class: if popping { "big-bubble pop" } else { "big-bubble" }, style: "--s: {s.bubble()}",
                            role: "img", "aria-label": "Quả bóng" }
                    }
                    if popping {
                        // The bubble bursts: a ring spreads, droplets fly out and a star rises from where it was.
                        span { class: "pop-ring" }
                        for i in 0..6 {
                            span { class: "pop-drop", style: "--a: {i * 60}deg", key: "{i}" }
                        }
                        StarShape { class: "star rise" }
                    }
                }
                section { class: "calm-panel", role: "status",
                    div { class: "calm-title",
                        Icon { src: ICON_MIC, size: 20 }
                        h3 { "{title}" }
                    }
                    div { class: "calm-bar", role: "progressbar", "aria-valuenow": "{pct}",
                        span { style: "width: {pct}%" }
                    }
                    p { "{sub}" }
                    if s.done() {
                        if let Some(n) = stars() {
                            p { class: "calm-stars", "+1 sao · Bé đang có {n} sao" }
                        }
                    }
                }
                div { class: "calm-steps",
                    h4 { "Tiến trình điều hòa" }
                    div { class: "calm-dots",
                        for i in 0..ROUNDS {
                            span { class: if i < s.round { "dot-done" } else { "dot-todo" }, key: "{i}",
                                Icon { src: if i < s.round { ICON_DONE } else { ICON_CIRCLE }, size: 28 }
                            }
                        }
                    }
                }
            }
            if rationale() == Some(true) {
                div { class: "sheet-backdrop",
                    div { class: "sheet", role: "dialog", "aria-modal": "true", "aria-labelledby": "mic-why",
                        img { src: POBI_LISTENING, alt: "" }
                        h3 { id: "mic-why", "Pobi cần nghe bé thổi" }
                        p { "AURA dùng micro để quả bóng to lên khi bé thổi. Âm thanh không được ghi lại hay gửi đi. Micro tự tắt sau 30 giây." }
                        button { class: "btn-primary block", onclick: move |_| {
                            document::eval(&format!("localStorage.setItem('{RATIONALE_KEY}', '1')"));
                            rationale.set(Some(false));
                            spawn(listen(level, mic_ok));
                        }, "Tiếp tục" }
                        button { class: "link center", onclick: move |_| {
                            mic_ok.set(false);
                            rationale.set(Some(false));
                        }, "Không dùng micro" }
                    }
                }
            }
            footer { class: "gate-actions",
                if matches!(s.phase, Phase::Exhale(_)) {
                    // Also the way in for a child who can't blow, or a phone without a microphone.
                    button { class: "link center hold",
                        onpointerdown: move |_| hold.set(true),
                        onpointerup: move |_| hold.set(false),
                        onpointerleave: move |_| hold.set(false),
                        onpointercancel: move |_| hold.set(false),
                        if mic_ok() { "Hoặc giữ nút này để thở ra" } else { "Không dùng được micro. Giữ nút này để thở ra" }
                    }
                }
                if s.done() {
                    button { class: "btn-outline block", onclick: move |_| { nav.replace(Route::Home {}); }, "Về với bé" }
                    button { class: "link center", onclick: move |_| {
                        state.set(Breath::new());
                        stars.set(None);
                        mic_ok.set(true);
                        spawn(listen(level, mic_ok)); // the microphone was switched off when the game ended
                    }, "Thở thêm lần nữa" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: f64 = SILENCE_DB;
    /// A gentle breath on a test phone.
    const BLOW: f64 = -20.0;

    fn run(mut b: Breath, level: f64, secs: f64) -> Breath {
        for _ in 0..(secs * 10.0).round() as usize {
            b = b.tick(level, 0.1);
        }
        b
    }

    #[test]
    fn inhale_then_exhale_after_four_seconds() {
        let b = run(Breath::new(), QUIET, 3.5);
        assert!(matches!(b.phase, Phase::Inhale(_)));
        let b = run(b, QUIET, 0.6);
        assert!(matches!(b.phase, Phase::Exhale(_)));
    }

    #[test]
    fn steady_blowing_fills_and_pops_the_bubble() {
        let b = run(Breath::new(), QUIET, INHALE_SECS);
        let half = run(b, BLOW, BLOW_TARGET_SECS / 2.0);
        assert!(matches!(half.phase, Phase::Exhale(_)));
        assert!(half.bubble() > b.bubble());
        let popped = run(half, BLOW, BLOW_TARGET_SECS / 2.0 + 0.2);
        assert!(matches!(popped.phase, Phase::Pop(_)));
    }

    #[test]
    fn silence_never_fills_it_and_a_pause_only_costs_a_little() {
        let b = run(Breath::new(), QUIET, INHALE_SECS);
        assert!(matches!(run(b, -40.0, 30.0).phase, Phase::Exhale(b) if b == 0.0));
        let blown = run(b, BLOW, 1.0);
        let paused = run(blown, QUIET, 0.4);
        assert!(matches!(paused.phase, Phase::Exhale(x) if x > 0.5 && x < 1.0), "{paused:?}");
    }

    #[test]
    fn noisy_room_is_measured_while_breathing_in() {
        // Background at -23.5 dBFS would pass the fixed -28 dBFS threshold and fill the bubble by itself.
        let b = run(Breath::new(), -23.5, INHALE_SECS);
        assert!(b.threshold() > -20.0, "{}", b.threshold());
        assert!(matches!(run(b, -23.5, 20.0).phase, Phase::Exhale(x) if x == 0.0));
        assert!(matches!(run(b, -16.0, BLOW_TARGET_SECS + 0.2).phase, Phase::Pop(_)));
        // Quiet room: a gentle breath is enough, and the threshold never exceeds what a mic can reach.
        let quiet = run(Breath::new(), QUIET, INHALE_SECS);
        assert!(quiet.threshold() <= MIN_THRESHOLD_DB + 0.01);
        assert!(run(Breath::new(), 0.0, INHALE_SECS).threshold() <= MAX_THRESHOLD_DB);
    }

    #[test]
    fn holding_the_button_always_counts_as_blowing() {
        let loudest_room = run(Breath::new(), 0.0, INHALE_SECS);
        assert!(HOLD_LEVEL >= loudest_room.threshold());
        assert!(matches!(run(loudest_room, HOLD_LEVEL, BLOW_TARGET_SECS + 0.2).phase, Phase::Pop(_)));
    }

    #[test]
    fn three_bubbles_make_the_child_calm() {
        let mut b = Breath::new();
        for round in 1..=ROUNDS {
            b = run(b, QUIET, INHALE_SECS);
            b = run(b, BLOW, BLOW_TARGET_SECS + 0.2);
            assert!(matches!(b.phase, Phase::Pop(_)), "round {round}");
            b = run(b, QUIET, POP_SECS + 0.1);
            assert_eq!(b.round, round);
        }
        assert!(b.done());
        // Calm stays calm.
        assert!(run(b, BLOW, 5.0).done());
    }

    #[test]
    fn bubble_size_stays_in_range() {
        let mut b = Breath::new();
        for _ in 0..400 {
            b = b.tick(BLOW, 0.1);
            assert!((0.4..=1.0).contains(&b.bubble()), "{:?}", b);
            assert!((0.0..=1.0).contains(&b.progress()));
        }
    }
}
