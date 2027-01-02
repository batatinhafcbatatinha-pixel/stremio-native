//! Scene frames for the seek bar (the preview above the pointer and the
//! strip of scenes when seeking by keys). From sprite sheets the companion
//! service makes once for the whole video (POST /sprites), as on the web and
//! TV; until those cover the video (or without the service), from a second,
//! hidden mpv that writes the key frame before the wanted time (vo=image): no
//! decoding up to the exact frame. What is played from a scene is that frame's
//! own time ([`landing`]), so the video starts on the picture shown.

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
/// Tries of one scene before leaving it blank.
const MAX_TRIES: u32 = 3;
/// A scene the viewer moved away from is given up after this long.
const PATIENCE: Duration = Duration::from_millis(1200);
const GIVE_UP: Duration = Duration::from_secs(15);
const MAX_SHEETS: usize = 2;

pub type Frame = SharedPixelBuffer<Rgba8Pixel>;

/// A picture and the moment it shows (s).
#[derive(Clone)]
struct Scene {
    frame: Frame,
    time: f64,
}

struct Cue {
    start: f64,
    end: f64,
    sheet: String,
    rect: (u32, u32, u32, u32),
}

#[derive(Default)]
struct State {
    generation: u64,
    frames: HashMap<u64, Scene>,
    order: Vec<u64>,
    /// Sprite sheets: base URL, cues, and whether they cover the whole video.
    sprite_base: Option<String>,
    cues: Vec<Cue>,
    sprites_done: bool,
    sheets: HashMap<String, Arc<image::RgbaImage>>,
    sheets_loading: Vec<String>,
    /// Times whose scenes are missing, the most wanted first.
    wishes: Vec<f64>,
    tries: HashMap<u64, u32>,
    grabber: Option<mpsc::Sender<()>>,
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
    let (tx, rx) = mpsc::channel::<()>();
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

/// Asks for the scenes at `times`, the most wanted first; earlier wishes are dropped.
pub fn want(times: &[f64]) {
    with(|s| {
        if s.sprites_done {
            return;
        }
        s.wishes = times
            .iter()
            .copied()
            .filter(|t| !s.frames.contains_key(&bucket(*t)) && s.tries.get(&bucket(*t)).is_none_or(|n| *n < MAX_TRIES))
            .collect();
        if let Some(grabber) = s.grabber.as_ref().filter(|_| !s.wishes.is_empty()) {
            let _ = grabber.send(());
        }
    });
}

/// The frame shown around `seconds` ([`want`] asks for the missing ones).
pub fn at(seconds: f64) -> Option<Frame> {
    let wanted = bucket(seconds);
    let (found, cue_sheet) = with(|s| {
        if let Some(scene) = s.frames.get(&wanted) {
            return (Some(scene.frame.clone()), None);
        }
        if s.sprites_done {
            if let Some(cue) = s.cues.iter().find(|c| seconds >= c.start && seconds < c.end).or_else(|| s.cues.last().filter(|c| seconds >= c.end)) {
                if let Some(sheet) = s.sheets.get(&cue.sheet).cloned() {
                    let (x, y, w, h) = cue.rect;
                    let time = cue.start;
                    let frame = crop(&sheet, x, y, w, h);
                    if let Some(frame) = frame.clone() {
                        remember(s, wanted, Scene { frame, time });
                    }
                    return (frame, None);
                }
                return (None, Some(cue.sheet.clone()));
            }
        }
        // A frame at most 15 s away stands in while this one loads.
        let near = s.frames.iter().filter(|(k, _)| k.abs_diff(wanted) <= 1).min_by_key(|(k, _)| k.abs_diff(wanted)).map(|(_, f)| f.frame.clone());
        (near, None)
    });
    if let Some(sheet) = cue_sheet {
        load_sheet(sheet);
    }
    found
}

/// The moment the picture for `seconds` shows; None while another stands in.
pub fn time_of(seconds: f64) -> Option<f64> {
    with(|s| s.frames.get(&bucket(seconds)).map(|scene| scene.time))
}

/// Where a seek to `target` lands: on the picture shown for it, a key frame
/// that may be seconds before. Not when that would undo the step: the video
/// was already past it (`origin`).
pub fn landing(target: f64, pictured: Option<f64>, origin: f64) -> f64 {
    match pictured {
        Some(time) if !(target > origin && time <= origin) => time,
        _ => target,
    }
}

fn remember(s: &mut State, key: u64, scene: Scene) {
    s.tries.remove(&key);
    if s.frames.insert(key, scene).is_none() {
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

fn pictures(dir: &PathBuf) -> Vec<PathBuf> {
    let files = std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|e| e.path());
    files.filter(|p| p.extension().is_some_and(|x| x == "jpg")).collect()
}

fn grab(generation: u64, media: String, dir: PathBuf, rx: mpsc::Receiver<()>) {
    let current = || with(|s| s.generation) == generation;
    // Waits for the first wish: nothing runs for people who never seek.
    if rx.recv().is_err() {
        return;
    }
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
        // Copied back to memory, where the pictures are scaled and written.
        ("hwdec", if crate::settings::get().hardware_decoding { "auto-copy" } else { "no" }),
        ("pause", "yes"),
        ("idle", "yes"),
        ("keep-open", "always"),
        ("vf", &format!("scale={WIDTH}:-2")),
        ("cache", "yes"),
        ("demuxer-max-bytes", "8MiB"),
        ("demuxer-max-back-bytes", "1MiB"),
        ("demuxer-readahead-secs", "1"),
        ("vd-lavc-threads", "2"),
        ("ytdl", "no"),
        ("config", "no"),
    ]);
    let Ok(player) = player else { return };
    player.command(&["loadfile", &media, "replace"]);
    // The file opens (or not) before any seek.
    let opened = (0..800).any(|_| {
        std::thread::sleep(Duration::from_millis(25));
        player.get_f64("duration").is_some_and(|d| d > 0.0)
    });
    if !opened {
        return;
    }
    // The opening frame is written first: it must not pass for a scene.
    let _ = (0..600).any(|_| {
        std::thread::sleep(Duration::from_millis(25));
        !pictures(&dir).is_empty() || !current()
    });
    while current() {
        let Some(wish) = with(|s| (s.generation == generation).then(|| s.wishes.first().copied()).flatten()) else {
            match rx.recv_timeout(Duration::from_secs(60)) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            }
        };
        for old in pictures(&dir) {
            let _ = std::fs::remove_file(old);
        }
        player.command(&["seek", &format!("{wish:.3}"), "absolute+keyframes"]);
        let asked = std::time::Instant::now();
        let mut scene = None;
        let mut moved_away = false;
        while scene.is_none() && asked.elapsed() < GIVE_UP && current() {
            std::thread::sleep(Duration::from_millis(15));
            if !player.get_flag("seeking").unwrap_or(true) {
                // Half written, it does not open: tried again on the next turn.
                let newest = pictures(&dir).into_iter().max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
                scene = newest.and_then(|p| image::open(p).ok()).map(|picture| Scene {
                    frame: to_frame(picture),
                    time: player.get_f64("time-pos").unwrap_or(wish),
                });
            }
            if scene.is_none() && asked.elapsed() > PATIENCE && with(|s| !s.wishes.is_empty() && !s.wishes.contains(&wish)) {
                moved_away = true;
                break;
            }
        }
        let arrived = scene.is_some();
        with(|s| {
            if s.generation != generation {
                return;
            }
            s.wishes.retain(|w| *w != wish);
            match scene {
                Some(scene) => remember(s, bucket(wish), scene),
                None if !moved_away => *s.tries.entry(bucket(wish)).or_default() += 1,
                None => {}
            }
        });
        if arrived {
            notify();
        }
    }
    drop(player);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(test)]
mod tests {
    #[test]
    fn lands_on_the_picture() {
        assert_eq!(super::landing(100.0, Some(94.0), 60.0), 94.0);
        assert_eq!(super::landing(100.0, Some(94.0), 95.0), 100.0);
        assert_eq!(super::landing(80.0, Some(76.0), 95.0), 76.0);
        assert_eq!(super::landing(100.0, None, 60.0), 100.0);
    }

    #[test]
    fn sprite_vtt() {
        let cues = super::parse_vtt("WEBVTT\n\n00:00:00.000 --> 00:00:10.000\n0.jpg#xywh=0,0,160,90\n\n00:01:00.000 --> 00:01:10.000\n1.jpg#xywh=160,90,160,90\n");
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[1].start, 60.0);
        assert_eq!(cues[1].sheet, "1.jpg");
        assert_eq!(cues[1].rect, (160, 90, 160, 90));
    }
}
