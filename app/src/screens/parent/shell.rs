//! Frame shared by the parent screens (S6-03 …): bar, title, child card, section tabs, bottom action.
use crate::auth::{self, use_auth};
use crate::components::*;
use crate::Route;
use dioxus::prelude::*;

const TABS: [(&str, Route); 3] = [
    ("Thời gian biểu", Route::ParentSchedule {}),
    ("Duyệt truyện", Route::ParentStories {}),
    ("Báo cáo tuần", Route::ParentReport {}),
];

#[component]
pub fn ParentShell(title: String, subtitle: String, tab: usize, action: Element, children: Element) -> Element {
    let auth = use_auth();
    let nav = navigator();
    let profile = auth::session(auth).map(|s| s.profile);

    rsx! {
        div { class: "screen",
            div { class: "screen-body parent",
                header { class: "gate-bar",
                    button { class: "back-btn", "aria-label": "Quay lại", onclick: move |_| { nav.replace(Route::Home {}); },
                        Icon { src: ICON_BACK, size: 20 }
                    }
                    span { class: "area-label", "AURA · Phụ huynh" }
                }
                div { class: "parent-title",
                    h1 { "{title}" }
                    p { "{subtitle}" }
                }
                if let Some(p) = profile {
                    div { class: "profile-card",
                        img { src: POBI_HAPPY, alt: "" }
                        div {
                            h2 { "Hồ sơ của bé" }
                            p { "{p.display_alias} · {p.age_band.label()}" }
                        }
                        button { class: "icon-btn", "aria-label": "Đăng xuất", onclick: move |_| auth::sign_out(auth),
                            Icon { src: ICON_LOGOUT, size: 22 }
                        }
                    }
                }
                nav { class: "parent-tabs",
                    for (i, (label, to)) in TABS.into_iter().enumerate() {
                        // Switching tabs replaces the entry, so Back leaves the parent area instead of stepping through the tabs.
                        Link { class: if i == tab { "active" } else { "" }, to: to.clone(),
                            onclick: move |e: MouseEvent| {
                                e.prevent_default();
                                if i != tab {
                                    nav.replace(to.clone());
                                }
                            },
                            "{label}"
                        }
                    }
                }
                {children}
            }
            footer { class: "gate-actions", {action} }
        }
    }
}
