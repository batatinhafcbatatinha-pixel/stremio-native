//! Posters and backgrounds: fetched off the interface thread, decoded and
//! scaled down (a 1000 px poster shown at 150 px wastes memory), then handed
//! to the interface, which keeps one image per URL.

use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

type Ready = Vec<(String, SharedPixelBuffer<Rgba8Pixel>)>;

static REQUESTED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static READY: LazyLock<Mutex<Ready>> = LazyLock::new(|| Mutex::new(Vec::new()));
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).build().unwrap()
});
static LIMIT: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(8));

/// Asks for `url` at most `max_height` px tall; `take_ready` gives it later.
pub fn want(url: &str, max_height: u32) {
    if url.is_empty() || !REQUESTED.lock().unwrap().insert(url.to_owned()) {
        return;
    }
    let url = url.to_owned();
    crate::runtime().spawn(async move {
        let _permit = LIMIT.acquire().await;
        let Some(buffer) = fetch(&url, max_height).await else { return };
        READY.lock().unwrap().push((url, buffer));
    });
}

async fn fetch(url: &str, max_height: u32) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let bytes: Vec<u8> = match url.strip_prefix("data:") {
        // data:image/png;base64,....
        Some(data) => base64(data.split_once(',')?.1)?,
        None => CLIENT.get(url).send().await.ok()?.error_for_status().ok()?.bytes().await.ok()?.to_vec(),
    };
    tokio::task::spawn_blocking(move || {
        let image = image::load_from_memory(&bytes).ok()?;
        let image = if image.height() > max_height {
            image.resize(u32::MAX, max_height, image::imageops::FilterType::Triangle)
        } else {
            image
        };
        let rgba = image.to_rgba8();
        Some(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
    })
    .await
    .ok()?
}

/// Images that arrived since the last call.
pub fn take_ready() -> Ready {
    std::mem::take(&mut *READY.lock().unwrap())
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let clean: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= value(c)? << (18 - 6 * i);
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..chunk.len().saturating_sub(1)]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_base64() {
        assert_eq!(super::base64("aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
    }
}
