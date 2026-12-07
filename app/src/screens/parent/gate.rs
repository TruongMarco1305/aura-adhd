//! S6-01 Parent Gate / S6-02 Locked State.
use crate::auth::{self, use_auth};
use crate::components::*;
use crate::{api, Route};
use dioxus::prelude::*;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Loading,
    /// No PIN yet: enter a new one (`confirming` = second entry).
    Create { confirming: bool },
    Enter,
    Locked { secs: u64 },
}

#[component]
pub fn ParentGate() -> Element {
    let auth = use_auth();
    let nav = navigator();
    let mut mode = use_signal(|| Mode::Loading);
    let mut pin = use_signal(String::new);
    let mut first_pin = use_signal(String::new);
    let mut hint = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let token = move || auth::session(auth).map(|s| s.token).unwrap_or_default();

    let mut apply = move |st: shared::PinStatus| {
        mode.set(if st.locked_secs > 0 {
            Mode::Locked { secs: st.locked_secs }
        } else if st.has_pin {
            Mode::Enter
        } else {
            Mode::Create { confirming: false }
        });
    };

    use_future(move || async move {
        match api::pin_status(&token()).await {
            Ok(st) => apply(st),
            Err(e) => {
                hint.set(Some(e.message));
                mode.set(Mode::Enter);
            }
        }
    });

    // Lock countdown.
    use_future(move || async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Mode::Locked { secs } = mode() {
                if secs <= 1 {
                    hint.set(None);
                    mode.set(Mode::Enter);
                } else {
                    mode.set(Mode::Locked { secs: secs - 1 });
                }
            }
        }
    });

    let submit = move |_| async move {
        if busy() || pin().len() != PIN_LEN {
            return;
        }
        let entered = pin();
        pin.set(String::new());
        match mode() {
            Mode::Create { confirming: false } => {
                first_pin.set(entered);
                hint.set(None);
                mode.set(Mode::Create { confirming: true });
            }
            Mode::Create { confirming: true } => {
                if entered != first_pin() {
                    hint.set(Some("Hai lần nhập chưa khớp. Bạn tạo lại mã PIN nhé.".into()));
                    mode.set(Mode::Create { confirming: false });
                    return;
                }
                busy.set(true);
                let res = api::set_pin(&token(), &entered).await;
                busy.set(false);
                match res {
                    Ok(()) => {
                        nav.replace(Route::ParentSchedule {});
                    }
                    Err(e) => hint.set(Some(e.message)),
                }
            }
            Mode::Enter => {
                busy.set(true);
                let res = api::verify_pin(&token(), &entered).await;
                busy.set(false);
                match res {
                    Ok(st) if st.unlocked => {
                        nav.replace(Route::ParentSchedule {});
                    }
                    Ok(st) => {
                        if st.locked_secs == 0 {
                            hint.set(Some(format!("Mã PIN chưa đúng. Còn {} lần thử.", st.attempts_left)));
                        }
                        apply(st);
                    }
                    Err(e) => hint.set(Some(e.message)),
                }
            }
            Mode::Loading | Mode::Locked { .. } => {}
        }
    };

    let (title, body, action) = match mode() {
        Mode::Create { confirming: false } => ("Tạo mã PIN phụ huynh", "Chọn 4 số để khóa khu vực cài đặt, bé sẽ không vào nhầm.", "Tiếp tục"),
        Mode::Create { confirming: true } => ("Nhập lại mã PIN", "Nhập lại 4 số vừa chọn để xác nhận.", "Lưu mã PIN"),
        _ => ("Khu vực phụ huynh", "Nhập mã PIN gồm 4 chữ số để tiếp tục. Đây là không gian dành riêng cho cha mẹ.", "Xác nhận"),
    };
    let locked = matches!(mode(), Mode::Locked { .. });
    let ready = pin().len() == PIN_LEN && !busy() && !locked && mode() != Mode::Loading;

    rsx! {
        div { class: "screen",
            div { class: "screen-body gate",
                header { class: "gate-bar",
                    button { class: "back-btn", "aria-label": "Quay lại", onclick: move |_| { nav.replace(Route::Home {}); },
                        Icon { src: ICON_BACK, size: 20 }
                    }
                    span { class: "area-label", "AURA · Phụ huynh" }
                }

                if let Mode::Locked { secs } = mode() {
                    h1 { class: "gate-title", "Khu vực phụ huynh" }
                    section { class: "gate-locked",
                        span { class: "shield", Icon { src: ICON_LOCK_CLOSED, size: 28 } }
                        h2 { "Bạn đã nhập sai PIN quá nhiều lần" }
                        p { "Bàn phím tạm khóa sau 5 lần nhập sai." }
                        div { class: "countdown", role: "timer",
                            Icon { src: ICON_TIMER, size: 20 }
                            "Vui lòng thử lại sau {secs} giây"
                        }
                    }
                } else {
                    section { class: "gate-hello",
                        img { src: POBI_LISTENING, alt: "" }
                        h1 { class: "gate-title", "{title}" }
                        p { "{body}" }
                    }
                }

                PinDots { filled: if locked { 0 } else { pin().len() } }
                if !locked {
                    p { class: "gate-hint", role: "status",
                        Icon { src: ICON_INFO, size: 20 }
                        {hint().unwrap_or_else(|| "Thông tin của bé được bảo vệ".into())}
                    }
                }
                PinPad { disabled: locked || busy(), onkey: move |k| pin.set(pin_press(&pin(), k)) }
            }
            footer { class: "gate-actions",
                button { class: "btn-primary block", disabled: !ready, onclick: submit,
                    if busy() { "Đang kiểm tra..." } else { "{action}" }
                }
                button { class: "btn-outline block", onclick: move |_| { nav.replace(Route::Home {}); }, "Quay lại với bé" }
            }
        }
    }
}
