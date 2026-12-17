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
static NOTIFIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Waiting requests, the lowest priority first (then the oldest).
static QUEUE: LazyLock<Mutex<std::collections::BinaryHeap<std::cmp::Reverse<(u32, u64, String, u32)>>>> =
    LazyLock::new(|| Mutex::new(std::collections::BinaryHeap::new()));
static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WORKERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const MAX_WORKERS: usize = 8;

/// Asks for `url` at most `max_height` px tall; `take_ready` gives it later.
/// Lower `priority` comes first: what is on screen before rows further down.
pub fn want(url: &str, max_height: u32, priority: u32) {
    use std::sync::atomic::Ordering;
    if url.is_empty() || !REQUESTED.lock().unwrap().insert(url.to_owned()) {
        return;
    }
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    QUEUE.lock().unwrap().push(std::cmp::Reverse((priority, sequence, url.to_owned(), max_height)));
    // Enough workers for the queue, at most MAX_WORKERS.
    let mut running = WORKERS.load(Ordering::Acquire);
    while running < MAX_WORKERS {
        match WORKERS.compare_exchange(running, running + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                crate::runtime().spawn(work());
                break;
            }
            Err(now) => running = now,
        }
    }
}

/// Everything may be asked for again (the interface dropped its images).
pub fn forget() {
    REQUESTED.lock().unwrap().clear();
}

/// A poster that came into view.
/// Twice the size it is drawn at: sharp on scaled (HiDPI) screens.
pub fn want_poster(url: &str) {
    want(url, 444, 2);
}

async fn work() {
    use std::sync::atomic::Ordering;
    loop {
        let next = QUEUE.lock().unwrap().pop();
        let Some(std::cmp::Reverse((_, _, url, max_height))) = next else {
            WORKERS.fetch_sub(1, Ordering::AcqRel);
            // A request that came in between the empty queue and now.
            if !QUEUE.lock().unwrap().is_empty() && WORKERS.fetch_add(1, Ordering::AcqRel) < MAX_WORKERS {
                continue;
            }
            return;
        };
        let started = std::time::Instant::now();
        let Some(buffer) = fetch(&url, max_height).await else { continue };
        if crate::settings::timing() {
            crate::settings::log(format!("[timing] image at {} ms: took {} ms", crate::settings::elapsed_ms(), started.elapsed().as_millis()));
        }
        READY.lock().unwrap().push((url, buffer));
        // Shown on the next turn of the interface, not on the next chore tick.
        if !NOTIFIED.swap(true, Ordering::AcqRel) {
            let _ = slint::invoke_from_event_loop(|| {
                NOTIFIED.store(false, Ordering::Release);
                crate::screens::images_arrived();
            });
        }
    }
}

async fn fetch(url: &str, max_height: u32) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let bytes: Vec<u8> = match url.strip_prefix("data:") {
        // data:image/png;base64,....
        Some(data) => base64(data.split_once(',')?.1)?,
        None => match cached(url) {
            Some(bytes) => bytes,
            None => {
                let bytes = CLIENT.get(url).send().await.ok()?.error_for_status().ok()?.bytes().await.ok()?.to_vec();
                keep(url, &bytes);
                bytes
            }
        },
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

/// Downloaded images stay on disk, so the next start shows them at once
/// (the web interface had the browser's cache for this).
const CACHE_LIMIT: u64 = 150 << 20;

fn cache_dir() -> std::path::PathBuf {
    crate::settings::cache_dir().join("images")
}

fn cache_file(url: &str) -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    cache_dir().join(format!("{:016x}", hasher.finish()))
}

fn cached(url: &str) -> Option<Vec<u8>> {
    std::fs::read(cache_file(url)).ok()
}

fn keep(url: &str, bytes: &[u8]) {
    let path = cache_file(url);
    let _ = std::fs::create_dir_all(cache_dir());
    let partial = path.with_extension("part");
    if std::fs::write(&partial, bytes).is_ok() {
        let _ = std::fs::rename(&partial, &path);
    }
}

/// Past the limit, the oldest images go until two thirds of it are left.
pub fn trim_cache() {
    std::thread::spawn(|| {
        let Ok(entries) = std::fs::read_dir(cache_dir()) else { return };
        let mut files: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                Some((meta.modified().ok()?, meta.len(), e.path()))
            })
            .collect();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        if total <= CACHE_LIMIT {
            return;
        }
        files.sort();
        for (_, len, path) in files {
            if total <= CACHE_LIMIT / 3 * 2 {
                break;
            }
            if std::fs::remove_file(path).is_ok() {
                total -= len;
            }
        }
    });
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
