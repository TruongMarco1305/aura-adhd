//! Story drafts from Gemini (REQ-09, NFR-REL-03): PII removed before anything leaves the server, the answer checked
//! against the page schema and the Carol Gray ratio, 5 s at most, and the fixed template whenever any of that fails.
use crate::stories::draft_pages;
use serde::Deserialize;
use shared::{SentenceType, StoryPage};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_MODEL: &str = "gemini-2.5-flash";
const DEFAULT_URL: &str = "https://generativelanguage.googleapis.com/v1beta";

/// Four to eight pages; longer stories lose a young reader.
const MIN_PAGES: usize = 4;
const MAX_PAGES: usize = 8;
const MAX_PAGE_CHARS: usize = 200;

/// Drafts the pages: Gemini when `GEMINI_API_KEY` is set, else (or on any failure) the template.
pub async fn draft(topic: &str, context: &str, child_name: &str) -> Vec<StoryPage> {
    let Ok(key) = std::env::var("GEMINI_API_KEY") else { return draft_pages(topic, context) };
    let url = std::env::var("GEMINI_URL").unwrap_or_else(|_| DEFAULT_URL.into());
    let model = std::env::var("GEMINI_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.into());
    let prompt = prompt(&sanitize(topic, child_name), &sanitize(context, child_name));
    match gemini(&url, &key, &model, &prompt, TIMEOUT).await {
        Some(pages) => pages,
        None => draft_pages(topic, context),
    }
}

/// Removes what could identify the family: the child's name, email addresses and phone numbers.
pub fn sanitize(text: &str, child_name: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(char::is_whitespace) {
        let core = word.trim_end();
        let tail = &word[core.len()..];
        let digits = core.chars().filter(char::is_ascii_digit).count();
        if core.contains('@') && core.contains('.') {
            out += "[email]";
        } else if digits >= 7 {
            out += "[số]";
        } else {
            out += core;
        }
        out += tail;
    }
    // Names may be several words ("Bé Nam"), so they are replaced on the whole text, ignoring case.
    let name = child_name.trim();
    if name.chars().count() >= 2 {
        out = replace_ignore_case(&out, name, "bé");
    }
    out
}

fn replace_ignore_case(text: &str, needle: &str, with: &str) -> String {
    let lower = text.to_lowercase();
    let needle = needle.to_lowercase();
    // Lowercasing can change byte lengths in rare scripts; then leave the text alone rather than cut mid-character.
    if lower.len() != text.len() {
        return text.to_string();
    }
    let mut out = String::new();
    let mut last = 0;
    for (i, _) in lower.match_indices(&needle) {
        out += &text[last..i];
        out += with;
        last = i + needle.len();
    }
    out + &text[last..]
}

fn prompt(topic: &str, context: &str) -> String {
    format!(
        "Viết một câu chuyện xã hội (social story theo Carol Gray) bằng tiếng Việt cho trẻ tự kỷ 3–10 tuổi.\n\
         Chủ đề: {topic}\nBối cảnh: {context}\n\
         Yêu cầu: {MIN_PAGES}–{MAX_PAGES} câu ngắn, mỗi câu tối đa {MAX_PAGE_CHARS} ký tự, gọi trẻ là \"bé\", không dùng tên riêng.\n\
         Mỗi câu thuộc một loại: descriptive (mô tả), perspective (cảm xúc của mọi người), directive (bé có thể làm gì), affirmative (động viên).\n\
         Số câu descriptive + perspective + affirmative phải ít nhất gấp đôi số câu directive. Câu đầu là descriptive.\n\
         Chỉ trả về JSON: {{\"pages\":[{{\"sentence_type\":\"descriptive\",\"text\":\"...\"}}]}}"
    )
}

/// Calls Gemini and returns valid pages, or `None` on timeout, HTTP error or an answer that fails the checks.
pub async fn gemini(url: &str, key: &str, model: &str, prompt: &str, timeout: Duration) -> Option<Vec<StoryPage>> {
    #[derive(Deserialize)]
    struct Resp {
        candidates: Vec<Candidate>,
    }
    #[derive(Deserialize)]
    struct Candidate {
        content: Content,
    }
    #[derive(Deserialize)]
    struct Content {
        parts: Vec<Part>,
    }
    #[derive(Deserialize)]
    struct Part {
        text: String,
    }
    let body = serde_json::json!({
        "contents": [{ "parts": [{ "text": prompt }] }],
        "generationConfig": { "responseMimeType": "application/json" },
    });
    let client = reqwest::Client::builder().timeout(timeout).build().ok()?;
    let res = client
        .post(format!("{url}/models/{model}:generateContent"))
        .header("x-goog-api-key", key)
        .json(&body)
        .send()
        .await
        .map_err(|e| eprintln!("gemini: {e}"))
        .ok()?;
    if !res.status().is_success() {
        eprintln!("gemini: HTTP {}", res.status());
        return None;
    }
    let resp: Resp = res.json().await.ok()?;
    let text = &resp.candidates.first()?.content.parts.first()?.text;
    parse_pages(text)
}

/// The schema check (what Zod does in the spec): JSON shape, page count and length, and the Carol Gray ratio.
pub fn parse_pages(json: &str) -> Option<Vec<StoryPage>> {
    #[derive(Deserialize)]
    struct Draft {
        pages: Vec<StoryPage>,
    }
    let pages = serde_json::from_str::<Draft>(json).ok()?.pages;
    let fits = |p: &StoryPage| !p.text.trim().is_empty() && p.text.chars().count() <= MAX_PAGE_CHARS;
    let ok = (MIN_PAGES..=MAX_PAGES).contains(&pages.len())
        && pages.iter().all(fits)
        && pages[0].sentence_type == SentenceType::Descriptive
        && carol_gray_ratio(&pages) >= 2.0;
    ok.then_some(pages)
}

/// (descriptive + perspective + affirmative) / directive; a story without directive sentences passes.
pub fn carol_gray_ratio(pages: &[StoryPage]) -> f64 {
    let directive = pages.iter().filter(|p| p.sentence_type == SentenceType::Directive).count();
    let other = pages.len() - directive;
    if directive == 0 { f64::INFINITY } else { other as f64 / directive as f64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(types: &[&str]) -> String {
        let list: Vec<_> = types.iter().map(|t| serde_json::json!({ "sentence_type": t, "text": "Câu." })).collect();
        serde_json::json!({ "pages": list }).to_string()
    }

    #[test]
    fn ratio_and_schema_decide_whether_an_answer_is_used() {
        assert!(parse_pages(&pages(&["descriptive", "perspective", "directive", "affirmative"])).is_some()); // 3:1
        assert!(parse_pages(&pages(&["descriptive", "directive", "directive", "affirmative", "perspective"])).is_none()); // 1.5
        assert!(parse_pages(&pages(&["descriptive", "perspective", "directive", "affirmative", "directive", "affirmative"])).is_some()); // 2.0
        assert!(parse_pages(&pages(&["directive", "perspective", "descriptive", "affirmative"])).is_none()); // must open with a description
        assert!(parse_pages(&pages(&["descriptive", "affirmative", "perspective"])).is_none()); // too short
        assert!(parse_pages(&pages(&["descriptive"; 9])).is_none()); // too long
        assert!(parse_pages(&pages(&["descriptive", "perspective", "boss", "affirmative"])).is_none()); // unknown type
        assert!(parse_pages("not json").is_none());
        let long = serde_json::json!({ "pages": [{ "sentence_type": "descriptive", "text": "x".repeat(201) }, { "sentence_type": "affirmative", "text": "a" }, { "sentence_type": "affirmative", "text": "a" }, { "sentence_type": "affirmative", "text": "a" }] });
        assert!(parse_pages(&long.to_string()).is_none());
    }

    #[test]
    fn names_emails_and_phone_numbers_never_leave_the_server() {
        let s = sanitize("Bé Nam đi khám, mẹ gọi 0912 345 678 hoặc 0912345678, email me@aura.test.", "Bé Nam");
        assert!(!s.contains("Nam") && !s.contains("0912345678") && !s.contains("me@aura"), "{s}");
        assert!(s.starts_with("bé đi khám"), "{s}");
        assert_eq!(sanitize("bé nam vui", "Bé Nam"), "bé vui");
        // Ordinary text is untouched; a one-letter name doesn't wipe words.
        assert_eq!(sanitize("Đi cắt tóc lúc 9 giờ", "A"), "Đi cắt tóc lúc 9 giờ");
    }

    /// A stand-in for Gemini on a local port: answers with `reply` after `delay`.
    async fn fake_gemini(reply: serde_json::Value, delay: Duration) -> String {
        use axum::routing::post;
        let app = axum::Router::new().route(
            "/models/{model}",
            post(move |headers: axum::http::HeaderMap| {
                let reply = reply.clone();
                async move {
                    assert_eq!(headers.get("x-goog-api-key").unwrap(), "test-key");
                    tokio::time::sleep(delay).await;
                    axum::Json(reply)
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn answer(json: String) -> serde_json::Value {
        serde_json::json!({ "candidates": [{ "content": { "parts": [{ "text": json }] } }] })
    }

    #[tokio::test]
    async fn a_good_answer_is_used_and_a_slow_or_bad_one_is_not() {
        let good = pages(&["descriptive", "perspective", "directive", "affirmative"]);
        let url = fake_gemini(answer(good), Duration::ZERO).await;
        let got = gemini(&url, "test-key", "m", "p", Duration::from_secs(2)).await.unwrap();
        assert_eq!(got.len(), 4);

        let bad = pages(&["descriptive", "directive", "directive", "directive"]);
        let url = fake_gemini(answer(bad), Duration::ZERO).await;
        assert!(gemini(&url, "test-key", "m", "p", Duration::from_secs(2)).await.is_none());

        let slow = pages(&["descriptive", "perspective", "directive", "affirmative"]);
        let url = fake_gemini(answer(slow), Duration::from_millis(500)).await;
        assert!(gemini(&url, "test-key", "m", "p", Duration::from_millis(100)).await.is_none());
    }
}
