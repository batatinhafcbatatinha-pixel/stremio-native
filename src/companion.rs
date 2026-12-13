//! The local companion service (stremio-subgen, on this PC or another):
//! scene frames, skip detection, X-Ray faces, AI subtitles, watch parties.
//! Everything here also works, less well, without it.

use serde_json::Value;
use std::time::Duration;

pub fn url() -> Option<String> {
    let url = crate::settings::get().subgen_url;
    let url = url.trim().trim_end_matches('/');
    (url.starts_with("http://") || url.starts_with("https://")).then(|| url.to_owned())
}

pub fn client(timeout: u64) -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("stremio-native")
        .timeout(Duration::from_secs(timeout))
        .build()
        .unwrap_or_default()
}

pub async fn get_json(url: &str, timeout: u64) -> Option<Value> {
    let response = client(timeout).get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json().await.ok()
}

pub async fn post_json(url: &str, body: &Value, timeout: u64) -> Option<Value> {
    let response = client(timeout).post(url).json(body).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json().await.ok()
}

/// The address the service can read the playing media from: links as they
/// are; this app's torrent stream (127.0.0.1) only when the service runs on
/// this PC too.
pub fn media_url(playing: &str) -> Option<String> {
    let base = url()?;
    if !(playing.starts_with("http://") || playing.starts_with("https://")) {
        return None;
    }
    let local_media = playing.contains("://127.0.0.1") || playing.contains("://localhost");
    let local_service = base.contains("://127.0.0.1") || base.contains("://localhost");
    (!local_media || local_service).then(|| playing.to_owned())
}

/// Percent-encodes a query value.
pub fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}
