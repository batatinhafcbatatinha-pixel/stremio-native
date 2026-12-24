//! The intro of an episode nobody marked in the databases, found by its sound:
//! the theme of the season once this PC knows it, else what the episode has in
//! common with another one played before (stremio-mobile, core/src/intro.rs).
//! The same memory of the last seasons as the TV app's src/intro.

use crate::segments::Segment;
use crate::subtitles::{Sampler, WINDOW_MS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use stremio_mobile::intro::{Ear, HASH_MS};

const STORE: &str = "intro-seasons";
/// Intros are in the first 10 minutes.
pub const WITHIN_MS: i64 = 600_000;
/// How far ahead of the picture it listens: the film itself comes first.
const LEAD_MS: i64 = 180_000;
/// A fingerprint shorter than two minutes is not worth comparing.
const LEAST: usize = (120_000.0 / HASH_MS) as usize;
/// Between the lengths of two copies of an episode.
const SAME_FILE_MS: f64 = 2000.0;
const SEASONS: usize = 8;
const MAX_FAILURES: usize = 4;
const SHORTEST_MARK: usize = 80;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Season {
    at: u64,
    theme: Option<Vec<u32>>,
    /// Another episode's fingerprint, while the theme is unknown.
    heard: Option<(u32, Vec<u32>)>,
    /// Episode → (start, end, the file's length), ms.
    found: BTreeMap<u32, (f64, f64, f64)>,
}

/// The episode being listened to, for an intro marked by hand meanwhile.
struct Listening {
    episode: String,
    duration_ms: f64,
    print: Vec<u32>,
}

static LISTENING: Mutex<Option<Listening>> = Mutex::new(None);
/// Where the film is (ms), or u64::MAX while it cannot spare the connection.
static POSITION: AtomicU64 = AtomicU64::new(u64::MAX);

pub fn playing_at(seconds: f64, roomy: bool) {
    POSITION.store(if roomy { (seconds * 1000.0).max(0.0) as u64 } else { u64::MAX }, Ordering::Relaxed);
}

fn key(episode: &str) -> Option<(String, u32)> {
    let (imdb, season, number) = crate::segments::parse_episode(episode)?;
    Some((format!("{imdb}:{season}"), number))
}

fn load(key: &str) -> Season {
    crate::store::load::<BTreeMap<String, Season>>(STORE).remove(key).unwrap_or_default()
}

fn save(key: &str, mut season: Season) {
    let mut all: BTreeMap<String, Season> = crate::store::load(STORE);
    season.at = crate::store::now();
    all.insert(key.to_owned(), season);
    while all.len() > SEASONS {
        let Some(oldest) = all.iter().min_by_key(|(_, s)| s.at).map(|(k, _)| k.clone()) else { break };
        all.remove(&oldest);
    }
    crate::store::save(STORE, &all);
}

fn learn(episode: &str, duration_ms: f64, theme: Vec<u32>, start: f64, end: f64) {
    let Some((key, number)) = key(episode) else { return };
    let mut season = load(&key);
    season.theme = Some(theme);
    season.heard = None;
    season.found.insert(number, (start, end, duration_ms));
    save(&key, season);
}

/// Listens along with the film (blocks: a thread of its own); `on_intro` may
/// come more than once, a longer one replacing a jingle.
pub fn listen(episode: &str, media: &str, duration_ms: f64, audio: Option<i64>, dir: &std::path::Path, stale: &(dyn Fn() -> bool + Sync), on_intro: impl Fn(Segment)) {
    let Some((key, number)) = key(episode) else { return };
    let season = load(&key);
    let segment = |start: f64, end: f64| Segment { kind: "intro".into(), start, end };
    if let Some((start, end, _)) = season.found.get(&number).filter(|f| (f.2 - duration_ms).abs() < SAME_FILE_MS) {
        on_intro(segment(*start, *end));
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let Some(sampler) = Sampler::new(audio, dir.join("intro-window.wav")) else { return };
    let other = season.heard.as_ref().filter(|(n, _)| *n != number).map(|(_, print)| print.clone());
    let mut ear = Ear::new(season.theme.clone(), other);
    let share = |print: &[u32]| *LISTENING.lock().unwrap() = Some(Listening { episode: episode.to_owned(), duration_ms, print: print.to_vec() });
    share(&[]);
    let end = (duration_ms as i64).min(WITHIN_MS);
    let (mut start, mut failures, mut found_one) = (0, 0, false);
    while start + WINDOW_MS <= end && !stale() {
        let position = POSITION.load(Ordering::Relaxed);
        if position == u64::MAX || start > position as i64 + LEAD_MS {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let Some(sound) = sampler.sound(media, start, stale) else {
            failures += 1;
            if failures >= MAX_FAILURES {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
            continue;
        };
        start += WINDOW_MS;
        let found = ear.hear(&sound, stremio_mobile::voice::RATE, start + WINDOW_MS > end);
        share(ear.print());
        let Some(found) = found else { continue };
        let (from, to) = (found.from as f64 * HASH_MS, (found.from + found.length) as f64 * HASH_MS);
        let print = ear.print();
        learn(episode, duration_ms, print[found.from.min(print.len())..(found.from + found.length).min(print.len())].to_vec(), from, to);
        found_one = true;
        on_intro(segment(from, to));
        if found.sure {
            break;
        }
    }
    // The next episode may have started listening already.
    let mut listening = LISTENING.lock().unwrap();
    if listening.as_ref().is_some_and(|l| l.episode == episode) {
        *listening = None;
    }
    drop(listening);
    // Kept for the next episode, unless this one gave its intro away.
    if !found_one && ear.print().len() >= LEAST {
        let mut season = load(&key);
        let better = season.heard.as_ref().is_none_or(|(n, print)| *n != number || print.len() < ear.print().len());
        if better && !season.found.contains_key(&number) {
            season.heard = Some((number, ear.print().to_vec()));
            save(&key, season);
        }
    }
}

/// An intro marked by hand teaches the theme for the other episodes.
pub fn mark(episode: &str, start: f64, end: f64) {
    let listening = LISTENING.lock().unwrap();
    let Some(now) = listening.as_ref().filter(|l| l.episode == episode) else { return };
    let from = (start / HASH_MS).round() as usize;
    let length = ((end - start) / HASH_MS).round() as usize;
    if length > SHORTEST_MARK && from + length <= now.print.len() {
        learn(episode, now.duration_ms, now.print[from..from + length].to_vec(), start, end);
    }
}
