//! Scene frames for the seek bar (the preview above the pointer and the
//! strip of scenes when seeking by keys). From sprite sheets the companion
//! service makes once for the whole video (POST /sprites), as on the web and
//! TV; until those cover the video (or without the service), from a second,
//! hidden mpv that shows the wanted time and writes that frame (vo=image).

use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Frames are kept per 10 s of video.
pub const BUCKET: f64 = 10.0;
const WIDTH: u32 = 320;
const MAX_FRAMES: usize = 64;
const MAX_SHEETS: usize = 2;

pub type Frame = SharedPixelBuffer<Rgba8Pixel>;

struct Cue {
    start: f64,
    end: f64,
    sheet: String,
    rect: (u32, u32, u32, u32),
}

#[derive(Default)]
struct State {
    generation: u64,
    frames: HashMap<u64, Frame>,
    order: Vec<u64>,
    /// Sprite sheets: base URL, cues, and whether they cover the whole video.
    sprite_base: Option<String>,
    cues: Vec<Cue>,
    sprites_done: bool,
    sheets: HashMap<String, Arc<image::RgbaImage>>,
    sheets_loading: Vec<String>,
    grabber: Option<mpsc::Sender<u64>>,
    failures: u32,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut guard = STATE.lock().unwrap();
    f(guard.get_or_insert_with(State::default))
}

fn bucket(seconds: f64) -> u64 {
    (seconds.max(0.0) / BUCKET).floor() as u64
}

fn notify() {
    let _ = slint::invoke_from_event_loop(crate::player::frames_arrived);
}

/// A new video: forgets the last one's frames and starts the sources.
/// `media` is the address mpv plays; `companion_media` the one the service can read.
pub fn start(generation: u64, media: String, companion_media: Option<String>, duration: f64, cache_key: String) {
    let (tx, rx) = mpsc::channel::<u64>();
    with(|s| {
        *s = State { generation, grabber: Some(tx), ..Default::default() };
    });
    // The hidden player, in its own thread, fed with wanted buckets.
    let dir = crate::settings::cache_dir().join("frames").join(generation.to_string());
    std::thread::spawn(move || grab(generation, media, dir, rx));
    if let (Some(base), Some(media)) = (crate::companion::url(), companion_media) {
        crate::runtime().spawn(sprites(generation, base, media, duration, cache_key));
    }
}

pub fn stop() {
    with(|s| *s = State { generation: s.generation + 1, ..Default::default() });
}

/// The frame shown around `seconds`, asking for it when missing.
pub fn at(seconds: f64) -> Option<Frame> {
    let wanted = bucket(seconds);
    let (found, cue_sheet, grabber) = with(|s| {
        if s.sprites_done {
            if let Some(cue) = s.cues.iter().find(|c| seconds >= c.start && seconds < c.end).or_else(|| s.cues.last().filter(|c| seconds >= c.end)) {
                let key = wanted;
                if let Some(f) = s.frames.get(&key) {
                    return (Some(f.clone()), None, None);
                }
                if let Some(sheet) = s.sheets.get(&cue.sheet).cloned() {
                    let (x, y, w, h) = cue.rect;
                    let frame = crop(&sheet, x, y, w, h);
                    if let Some(frame) = frame.clone() {
                        remember(s, key, frame);
                    }
                    return (frame, None, None);
                }
                return (None, Some(cue.sheet.clone()), None);
            }
        }
        if let Some(f) = s.frames.get(&wanted) {
            return (Some(f.clone()), None, None);
        }
        // A frame at most 15 s away stands in while this one loads.
        let near = s.frames.iter().filter(|(k, _)| k.abs_diff(wanted) <= 1).min_by_key(|(k, _)| k.abs_diff(wanted)).map(|(_, f)| f.clone());
        let grabber = (s.failures < 3).then(|| s.grabber.clone()).flatten();
        (near, None, grabber)
    });
    if let Some(sheet) = cue_sheet {
        load_sheet(sheet);
    }
    if let Some(tx) = grabber {
        let _ = tx.send(wanted);
    }
    found
}

fn remember(s: &mut State, key: u64, frame: Frame) {
    if s.frames.insert(key, frame).is_none() {
        s.order.push(key);
    }
    while s.order.len() > MAX_FRAMES {
        let old = s.order.remove(0);
        s.frames.remove(&old);
    }
}

fn crop(sheet: &image::RgbaImage, x: u32, y: u32, w: u32, h: u32) -> Option<Frame> {
    if x + w > sheet.width() || y + h > sheet.height() || w == 0 || h == 0 {
        return None;
    }
    let view = image::imageops::crop_imm(sheet, x, y, w, h).to_image();
    Some(SharedPixelBuffer::clone_from_slice(view.as_raw(), w, h))
}

fn to_frame(img: image::DynamicImage) -> Frame {
    let img = if img.width() > WIDTH { img.resize(WIDTH, WIDTH * img.height() / img.width().max(1), image::imageops::FilterType::Triangle) } else { img };
    let rgba = img.to_rgba8();
    SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height())
}

// ---- Sprite sheets (companion service) ----

/// "00:01:10.000 --> 00:01:20.000" then "3.jpg#xywh=0,90,160,90".
fn parse_vtt(text: &str) -> Vec<Cue> {
    let time = |t: &str| -> Option<f64> {
        let parts: Vec<f64> = t.trim().split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?;
        Some(parts.iter().fold(0.0, |acc, p| acc * 60.0 + p))
    };
    let mut cues = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((a, b)) = line.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (time(a), time(b)) else { continue };
        let Some(target) = lines.next() else { break };
        let Some((sheet, xywh)) = target.trim().split_once("#xywh=") else { continue };
        let n: Vec<u32> = xywh.split(',').filter_map(|v| v.trim().parse().ok()).collect();
        if n.len() == 4 {
            cues.push(Cue { start, end, sheet: sheet.to_owned(), rect: (n[0], n[1], n[2], n[3]) });
        }
    }
    cues
}

async fn sprites(generation: u64, base: String, media: String, duration: f64, key: String) {
    let current = || with(|s| s.generation) == generation;
    for _ in 0..200 {
        if !current() {
            return;
        }
        let body = serde_json::json!({"mediaUrl": media, "key": key, "duration": duration.round() as u64});
        let Some(job) = crate::companion::post_json(&format!("{base}/sprites"), &body, 15).await else { return };
        let Some(id) = job["id"].as_str() else { return };
        let folder = format!("{base}/sprites/{id}/");
        let vtt = match crate::companion::client(15).get(format!("{folder}sprites.vtt")).send().await {
            Ok(r) if r.status().is_success() => r.text().await.unwrap_or_default(),
            _ => String::new(),
        };
        let status = job["status"].as_str().unwrap_or("").to_owned();
        let cues = parse_vtt(&vtt);
        let done = status == "done" && !cues.is_empty();
        if !current() {
            return;
        }
        with(|s| {
            s.sprite_base = Some(folder);
            s.cues = cues;
            s.sprites_done = done;
        });
        if done {
            notify();
            return;
        }
        if status != "running" {
            return;
        }
        tokio::time::sleep(Duration::from_secs(6)).await;
    }
}

fn load_sheet(name: String) {
    let Some(base) = with(|s| {
        if s.sheets_loading.contains(&name) {
            return None;
        }
        s.sheets_loading.push(name.clone());
        s.sprite_base.clone().map(|b| (b, s.generation))
    }) else {
        return;
    };
    let (base, generation) = base;
    crate::runtime().spawn(async move {
        let bytes = match crate::companion::client(20).get(format!("{base}{name}")).send().await {
            Ok(r) if r.status().is_success() => r.bytes().await.ok(),
            _ => None,
        };
        let decoded = bytes.and_then(|b| image::load_from_memory(&b).ok()).map(|i| Arc::new(i.to_rgba8()));
        with(|s| {
            if s.generation != generation {
                return;
            }
            s.sheets_loading.retain(|n| *n != name);
            if let Some(sheet) = decoded {
                if s.sheets.len() >= MAX_SHEETS {
                    if let Some(old) = s.sheets.keys().next().cloned() {
                        s.sheets.remove(&old);
                    }
                }
                s.sheets.insert(name, sheet);
            }
        });
        notify();
    });
}

// ---- The hidden player ----

fn grab(generation: u64, media: String, dir: PathBuf, rx: mpsc::Receiver<u64>) {
    let current = || with(|s| s.generation) == generation;
    // Waits for the first wish: nothing runs for people who never seek.
    let Ok(mut next) = rx.recv() else { return };
    let _ = std::fs::remove_dir_all(&dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let player = crate::mpv::Mpv::new(&[
        ("vo", "image"),
        ("vo-image-format", "jpg"),
        ("vo-image-jpeg-quality", "75"),
        ("vo-image-outdir", &dir.to_string_lossy()),
        ("ao", "null"),
        ("aid", "no"),
        ("sid", "no"),
        ("hwdec", "no"),
        ("pause", "yes"),
        ("idle", "yes"),
        ("keep-open", "always"),
        ("hr-seek", "yes"),
        ("vf", &format!("scale={WIDTH}:-2")),
        ("cache", "yes"),
        ("demuxer-max-bytes", "8MiB"),
        ("demuxer-max-back-bytes", "1MiB"),
        ("demuxer-readahead-secs", "1"),
        ("vd-lavc-threads", "2"),
        ("ytdl", "no"),
        ("config", "no"),
    ]);
    let Ok(player) = player else {
        with(|s| s.failures = 3);
        return;
    };
    player.command(&["loadfile", &media, "replace"]);
    let written = |dir: &PathBuf| std::fs::read_dir(dir).map(|d| d.filter_map(Result::ok).filter(|e| e.path().extension().is_some_and(|x| x == "jpg")).count()).unwrap_or(0);
    // The file opens (or not) before any seek.
    let opened = (0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        player.get_f64("duration").is_some_and(|d| d > 0.0)
    });
    if !opened {
        with(|s| s.failures = 3);
        return;
    }
    let mut done: Vec<u64> = Vec::new();
    loop {
        // The latest wish first; older ones wait.
        while let Ok(newer) = rx.try_recv() {
            next = newer;
        }
        if !current() {
            break;
        }
        if !done.contains(&next) && with(|s| !s.frames.contains_key(&next)) {
            let before = written(&dir);
            let time = next as f64 * BUCKET + BUCKET / 2.0;
            player.command(&["seek", &format!("{time:.1}"), "absolute+exact"]);
            let mut got = None;
            for _ in 0..150 {
                std::thread::sleep(Duration::from_millis(100));
                if written(&dir) > before && !player.get_flag("seeking").unwrap_or(true) {
                    // The newest file is this time's frame.
                    got = std::fs::read_dir(&dir)
                        .ok()
                        .and_then(|d| d.filter_map(Result::ok).filter(|e| e.path().extension().is_some_and(|x| x == "jpg")).max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok()))
                        .map(|e| e.path());
                    if got.is_some() {
                        std::thread::sleep(Duration::from_millis(80));
                        break;
                    }
                }
            }
            match got.and_then(|p| image::open(&p).ok()) {
                Some(img) => {
                    let frame = to_frame(img);
                    with(|s| {
                        if s.generation == generation {
                            s.failures = 0;
                            remember(s, next, frame);
                        }
                    });
                    notify();
                }
                None => with(|s| s.failures += 1),
            }
            done.push(next);
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(n) => next = n,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        }
    }
    drop(player);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(test)]
mod tests {
    #[test]
    fn sprite_vtt() {
        let cues = super::parse_vtt("WEBVTT\n\n00:00:00.000 --> 00:00:10.000\n0.jpg#xywh=0,0,160,90\n\n00:01:00.000 --> 00:01:10.000\n1.jpg#xywh=160,90,160,90\n");
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[1].start, 60.0);
        assert_eq!(cues[1].sheet, "1.jpg");
        assert_eq!(cues[1].rect, (160, 90, 160, 90));
    }
}
