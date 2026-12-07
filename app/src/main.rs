use dioxus::prelude::*;

mod api;
mod auth;
mod local;
mod native;
mod components;
mod screens;
use auth::Auth;
use screens::*;

const MAIN_CSS: Asset = asset!("/assets/main.css");
const LEXEND_REGULAR: Asset = asset!("/assets/fonts/Lexend-Regular.ttf");
const LEXEND_SEMIBOLD: Asset = asset!("/assets/fonts/Lexend-SemiBold.ttf");
const LEXEND_BOLD: Asset = asset!("/assets/fonts/Lexend-Bold.ttf");

#[derive(Routable, Clone, PartialEq)]
#[rustfmt::skip]
pub enum Route {
    #[layout(BackBridge)]
    #[route("/login")]
    Login {},
    #[layout(RequireAuth)]
    #[route("/")]
    Home {},
    #[route("/aac")]
    Aac {},
    #[route("/calm")]
    Calm {},
    #[route("/stories")]
    Stories {},
    #[route("/stories/:id")]
    StoryRead { id: i64 },
    #[route("/routine")]
    Routine {},
    #[route("/parent")]
    ParentGate {},
    #[route("/parent/schedule")]
    ParentSchedule {},
    #[route("/parent/activity/new")]
    ActivityNew {},
    #[route("/parent/activity/:id")]
    ActivityEdit { id: i64 },
    #[route("/parent/activity/:id/steps")]
    ActivitySteps { id: i64 },
    #[route("/parent/activity/:id/preview/:step")]
    ActivityPreview { id: i64, step: usize },
    #[route("/parent/stories")]
    ParentStories {},
    #[route("/parent/stories/:id")]
    StoryEdit { id: i64 },
    #[route("/parent/report")]
    ParentReport {},
}

impl Route {
    /// The PIN gate and every screen behind it. Back from these goes Home, not to the screen visited before.
    pub fn in_parent_area(&self) -> bool {
        matches!(
            self,
            Route::ParentGate {}
                | Route::ParentSchedule {}
                | Route::ActivityNew {}
                | Route::ActivityEdit { .. }
                | Route::ActivitySteps { .. }
                | Route::ActivityPreview { .. }
                | Route::ParentStories {}
                | Route::StoryEdit { .. }
                | Route::ParentReport {}
        )
    }
}

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    let auth = use_context_provider(|| Signal::new(Auth::Loading));
    use_context_provider(|| Signal::new(Draft::default()));
    use_context_provider(|| Signal::new(std::collections::HashSet::<String>::new())); // routine::DoneToday
    use_context_provider(|| Signal::new(false)); // stories::ShelfOpen
    use_future(move || auth::restore(auth));
    // Background sync (REQ-08): events recorded offline reach the server once it is reachable again.
    use_future(move || async move {
        let mut round = 0u32;
        loop {
            if let Some(s) = auth::session(auth) {
                api::sync(&s.token).await;
                // First pass right after sign-in, then every 5 minutes: new approved stories reach the device.
                if round % 10 == 0 {
                    api::prefetch_stories(&s.token).await;
                }
                round += 1;
            }
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
    // After the first render, once the page can run scripts.
    use_effect(native::debounce_taps);
    use_effect(native::perf_hooks);

    rsx! {
        // Asset URLs are hashed at build time, so the @font-face rules are written here instead of in main.css.
        style { "@font-face {{ font-family: 'Lexend'; font-weight: 400; src: url({LEXEND_REGULAR}); }} @font-face {{ font-family: 'Lexend'; font-weight: 600; src: url({LEXEND_SEMIBOLD}); }} @font-face {{ font-family: 'Lexend'; font-weight: 700; src: url({LEXEND_BOLD}); }}" }
        document::Stylesheet { href: MAIN_CSS }
        // NFR-REL-02: a screen that returns an error shows this instead of a blank page. Panics are not caught here.
        ErrorBoundary {
            handle_error: |errors: ErrorContext| rsx! {
                div { class: "screen",
                    div { class: "screen-body gate", role: "alert",
                        h2 { "Có lỗi xảy ra" }
                        p { "Pobi gặp trục trặc nhỏ. Bạn thử lại nhé." }
                        button { class: "btn-primary block", onclick: move |_| errors.clear_errors(), "Thử lại" }
                    }
                }
            },
            Router::<Route> {}
        }
    }
}

/// Lets the Android Back key (see android/MainActivity.kt) use the router's history instead of closing the app.
#[component]
fn BackBridge() -> Element {
    let nav = navigator();
    // Reading the route re-renders this on every screen change; the history itself isn't reactive.
    let route = use_route::<Route>();
    let mut current = use_signal(|| route.clone());
    use_effect(use_reactive!(|route| current.set(route)));
    // Inside the parent area Back always leaves it, for Home; elsewhere it follows the history.
    let can_go_back = route.in_parent_area() || (route != Route::Home {} && nav.can_go_back());
    // The page answers the native side's question "can you go back?" from this flag.
    use_effect(use_reactive!(|can_go_back| {
        document::eval(&format!("window.__auraCanBack = {can_go_back}"));
    }));
    use_future(move || async move {
        let mut back = document::eval(
            r#"window.__auraBack = () => {
                if (!window.__auraCanBack) return 'exit';
                dioxus.send('back');
                return 'handled';
            };
            await new Promise(() => {});"#,
        );
        while back.recv::<String>().await.is_ok() {
            if current.peek().in_parent_area() {
                nav.replace(Route::Home {});
            } else {
                nav.go_back();
            }
        }
    });
    rsx! { Outlet::<Route> {} }
}

/// Every route except /login: wait for the saved session, send logged-out users to /login.
#[component]
fn RequireAuth() -> Element {
    let auth = auth::use_auth();
    let nav = navigator();
    use_effect(move || {
        if auth() == Auth::LoggedOut {
            nav.replace(Route::Login {});
        }
    });
    match auth() {
        Auth::LoggedIn(_) => rsx! { Outlet::<Route> {} },
        _ => rsx! {},
    }
}
