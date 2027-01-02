//! Subtitles that are always in time: every subtitle is lined up against the
//! speech of the video and only those that fit are offered, already moved
//! into place, so nobody has to touch the delay. The same rule as the TV, web
//! and Android players (subtitleSync/consensus.js, SubtitleAlignment.kt).
//!
//! Each of 12 speech windows votes for the shift that best lines the captions
//! up with its speech. A subtitle is accepted only when several windows agree:
//! an unrelated subtitle (another film or episode) peaks at random shifts.
//! Groups of agreeing windows at different shifts, in time order, are a
//! release with another cut: each keeps its shift, the cut goes to the longest
//! pause between them. The frame rate conversion is the scale under which most
//! windows agree.

use crate::languages;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;
use stremio_mobile::anchor::{self, Window};
use stremio_mobile::voice;

pub const BIN: i64 = 20;
const WINDOWS: usize = 12;
pub const WINDOW_MS: i64 = 30_000;
const SCALES: [f64; 7] = [1.0, 25.0 / 23.976, 23.976 / 25.0, 24.0 / 23.976, 23.976 / 24.0, 25.0 / 24.0, 24.0 / 25.0];
const RANGE_MS: i64 = 150_000;
const COARSE_MS: i64 = 200;
const MIN_CORRELATION: f64 = 0.3;
const MIN_MARGIN: f64 = 0.1;
const AGREE_MS: i64 = 1000;
const CUT_COST: i64 = 2;
const MIN_VOTES: usize = 3;
const MIN_SHARE: f64 = 0.3;
pub const MAX_PER_LANGUAGE: usize = 6;
const MAX_ATTEMPTS: usize = 16;
/// Subtitles compared to find a first one sure of its place.
const ANCHOR_TEXTS: usize = 6;
/// Read before listening starts: three outvote one that is out of time.
const ENOUGH_TEXTS: usize = 3;
/// Fewer lines are signs and songs: they say nothing about the dialogue.
const DIALOGUE_CUES: usize = 200;
/// As few stretches as a subtitle that others confirm needs to be sure of its place.
const ANCHOR_WINDOWS: usize = 2;

#[derive(Clone)]
struct Cue {
    start: f64,
    end: f64,
    text: String,
}

struct Speech {
    n: usize,
    prefix: Vec<f64>,
    voice: f64,
}

impl Speech {
    fn new(w: &Window) -> Speech {
        let n = w.speech.len();
        let mut prefix = vec![0.0; n + 1];
        for i in 0..n {
            prefix[i + 1] = prefix[i] + if w.speech[i] { 1.0 } else { 0.0 };
        }
        Speech { n, voice: prefix[n], prefix }
    }
}

struct Vote {
    shift: i64,
    correlation: f64,
    time: i64,
    end: i64,
}

struct Group {
    shift: i64,
    votes: Vec<Vote>,
}

struct Timing {
    scale: f64,
    score: f64,
    groups: Vec<(i64, i64, i64)>,
}

pub struct Matched {
    pub score: f64,
    cuts: usize,
    pub vtt: String,
}

pub struct Alignment {
    duration: i64,
    windows: Vec<Window>,
    speeches: Vec<Speech>,
}

impl Alignment {
    pub fn new(duration: i64, windows: Vec<Window>) -> Alignment {
        let speeches = windows.iter().map(Speech::new).collect();
        Alignment { duration, windows, speeches }
    }

    fn correlation_at(starts: &[i64], ends: &[i64], s: &Speech, shift: i64) -> f64 {
        let (mut both, mut caption) = (0.0, 0.0);
        let n = s.n as i64;
        for i in 0..starts.len() {
            let (mut from, mut to) = (starts[i] + shift, ends[i] + shift);
            if to <= 0 || from >= n {
                continue;
            }
            from = from.max(0);
            to = to.min(n);
            both += s.prefix[to as usize] - s.prefix[from as usize];
            caption += (to - from) as f64;
        }
        let n = s.n as f64;
        caption = caption.min(n);
        let denominator = (s.voice * caption * (n - s.voice) * (n - caption)).sqrt();
        if denominator > 0.0 { (both * n - s.voice * caption) / denominator } else { 0.0 }
    }

    fn vote(&self, cues: &[Cue], scale: f64, w: usize) -> Option<Vote> {
        let window = &self.windows[w];
        let s = &self.speeches[w];
        if s.voice < s.n as f64 * 0.05 || s.voice > s.n as f64 * 0.95 {
            return None;
        }
        let range = RANGE_MS / BIN;
        let origin = window.start as f64 / BIN as f64;
        let (mut starts, mut ends) = (Vec::new(), Vec::new());
        for cue in cues {
            let start = cue.start * scale / BIN as f64 - origin;
            let end = cue.end * scale / BIN as f64 - origin;
            if end + range as f64 > 0.0 && start - (range as f64) < s.n as f64 {
                starts.push(start.round() as i64);
                ends.push(end.round() as i64);
            }
        }
        if starts.is_empty() {
            return None;
        }
        let step = COARSE_MS / BIN;
        let mut coarse = Vec::new();
        let (mut best, mut best_shift) = (f64::NEG_INFINITY, 0);
        let mut shift = -range;
        while shift <= range {
            let value = Self::correlation_at(&starts, &ends, s, shift);
            coarse.push((shift, value));
            if value > best {
                best = value;
                best_shift = shift;
            }
            shift += step;
        }
        let center = best_shift;
        for fine in (center - step + 1)..(center + step) {
            let value = Self::correlation_at(&starts, &ends, s, fine);
            if value > best {
                best = value;
                best_shift = fine;
            }
        }
        let exclusion = 2000 / BIN;
        let second = coarse.iter().filter(|(sh, _)| (sh - best_shift).abs() > exclusion).map(|(_, v)| *v).fold(0.0, f64::max);
        if best < MIN_CORRELATION || best - second < MIN_MARGIN {
            return None;
        }
        Some(Vote { shift: best_shift * BIN, correlation: best, time: window.start, end: window.start + window.speech.len() as i64 * BIN })
    }

    fn group(votes: Vec<Vote>) -> Vec<Group> {
        let mut groups: Vec<Group> = Vec::new();
        for vote in votes {
            match groups.last_mut() {
                Some(last) if (vote.shift - last.shift).abs() <= AGREE_MS => {
                    last.votes.push(vote);
                    let mut shifts: Vec<i64> = last.votes.iter().map(|v| v.shift).collect();
                    shifts.sort();
                    last.shift = shifts[last.votes.len() / 2];
                }
                _ => groups.push(Group { shift: vote.shift, votes: vec![vote] }),
            }
        }
        // A lone vote agreeing with nobody is noise; it may split a group in two.
        let mut merged: Vec<Group> = Vec::new();
        for g in groups.into_iter().filter(|g| g.votes.len() >= 2) {
            match merged.last_mut() {
                Some(last) if (last.shift - g.shift).abs() <= AGREE_MS => last.votes.extend(g.votes),
                _ => merged.push(g),
            }
        }
        merged
    }

    fn solve(&self, cues: &[Cue]) -> Option<Timing> {
        // A few minutes in a row cannot tell 24 from 23.976 fps (0.2 s in 3
        // minutes): there the frame rate stays unless another fits clearly better.
        let span = self.windows.last()?.start - self.windows[0].start;
        let lead = if span < 600_000 { 1.03 } else { 1.0 };
        let mut best: Option<(f64, Vec<Group>, usize, f64, i64)> = None;
        for scale in SCALES {
            let votes: Vec<Vote> = (0..self.windows.len()).filter_map(|w| self.vote(cues, scale, w)).collect();
            let groups = Self::group(votes);
            let support: usize = groups.iter().map(|g| g.votes.len()).sum();
            let quality: f64 = groups.iter().flat_map(|g| g.votes.iter().map(|v| v.correlation)).sum();
            // A wrong scale shows up as a slow drift that groups into many cuts.
            let merit = support as i64 - CUT_COST * (groups.len() as i64 - 1).max(0);
            let better = match &best {
                None => true,
                Some((_, _, _, q, m)) => merit > *m || (merit == *m && quality > *q * lead),
            };
            if better {
                best = Some((scale, groups, support, quality, merit));
            }
        }
        let (scale, groups, support, quality, _) = best?;
        if support < MIN_VOTES.max((self.windows.len() as f64 * MIN_SHARE).ceil() as usize) {
            return None;
        }
        Some(Timing {
            scale,
            score: quality / self.windows.len() as f64,
            groups: groups.iter().map(|g| (g.shift, g.votes[0].time, g.votes.last().unwrap().end)).collect(),
        })
    }

    fn apply(cues: &[Cue], timing: &Timing) -> Vec<Cue> {
        let placed: Vec<Cue> = cues.iter().map(|c| Cue { start: c.start * timing.scale, end: c.end * timing.scale, text: c.text.clone() }).collect();
        let groups = &timing.groups;
        let mut shift_of = vec![groups[0].0; placed.len()];
        let mut index = 0;
        for g in 1..groups.len() {
            let (left_shift, _, left_to) = groups[g - 1];
            let (right_shift, right_from, _) = groups[g];
            while index < placed.len() && placed[index].start + (left_shift as f64) < left_to as f64 {
                index += 1;
            }
            let first = index;
            let mut last = index;
            while last < placed.len() && placed[last].start + (right_shift as f64) < right_from as f64 {
                last += 1;
            }
            let (mut cut, mut longest) = (first, -1.0);
            let lo = first.max(1);
            let hi = last.min(placed.len().saturating_sub(1));
            for i in lo..=hi.max(lo.saturating_sub(1)) {
                if i == 0 || i >= placed.len() {
                    continue;
                }
                let pause = placed[i].start - placed[i - 1].end;
                if pause > longest {
                    longest = pause;
                    cut = i;
                }
            }
            for s in shift_of.iter_mut().skip(cut) {
                *s = right_shift;
            }
            index = cut.max(last);
        }
        let mut result = Vec::new();
        let mut last_end = f64::NEG_INFINITY;
        for (i, cue) in placed.iter().enumerate() {
            let start = cue.start + shift_of[i] as f64;
            let end = cue.end + shift_of[i] as f64;
            if end <= 0.0 || start < last_end - 500.0 {
                continue;
            }
            result.push(Cue { start: start.max(0.0), end, text: cue.text.clone() });
            last_end = end;
        }
        result
    }

    /// The same against a subtitle already in place, which the other texts
    /// confirm (stremio-mobile, core/src/anchor.rs); None when none is sure yet.
    fn anchored(&self, texts: &[&str]) -> Option<Alignment> {
        let cues: Vec<Vec<anchor::Cue>> = texts.iter().map(|t| parse(t).iter().map(|c| (c.start, c.end)).collect()).collect();
        anchor::find(&cues, &self.windows, self.duration).map(|windows| Alignment::new(self.duration, windows))
    }

    /// The subtitle moved into place, or None when the windows do not agree.
    pub fn evaluate(&self, text: &str) -> Option<Matched> {
        let cues = parse(text);
        if !(10..=20000).contains(&cues.len()) || self.windows.is_empty() {
            return None;
        }
        let timing = self.solve(&cues)?;
        let placed = Self::apply(&cues, &timing);
        let duration = self.duration as f64;
        if placed.iter().filter(|c| c.start > duration).count() >= 3 {
            return None;
        }
        let mut vtt = String::from("WEBVTT\n\n");
        for cue in placed.iter().filter(|c| c.start < duration) {
            vtt.push_str(&format!("{} --> {}\n{}\n\n", stamp(cue.start), stamp(duration.min(cue.end)), cue.text));
        }
        Some(Matched { score: timing.score, cuts: timing.groups.len() - 1, vtt })
    }
}

fn stamp(ms: f64) -> String {
    let t = ms.round() as i64;
    format!("{:02}:{:02}:{:02}.{:03}", t / 3_600_000, t / 60_000 % 60, t / 1000 % 60, t % 1000)
}

fn parse(text: &str) -> Vec<Cue> {
    static TIME: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?:(\d{1,2}):)?(\d\d):(\d\d)[,.](\d{1,3})").unwrap());
    static BLANK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\n[ \t]*\n").unwrap());
    let text = text.trim_start_matches('\u{feff}').replace('\r', "");
    let mut cues: Vec<Cue> = BLANK
        .split(&text)
        .filter_map(|block| {
            let lines: Vec<&str> = block.lines().collect();
            let index = lines.iter().position(|l| l.contains("-->"))?;
            let times: Vec<f64> = TIME
                .captures_iter(lines[index])
                .take(2)
                .map(|c| {
                    let h: i64 = c.get(1).map(|m| m.as_str().parse().unwrap_or(0)).unwrap_or(0);
                    let m: i64 = c[2].parse().unwrap_or(0);
                    let s: i64 = c[3].parse().unwrap_or(0);
                    let ms: i64 = format!("{:0<3}", &c[4]).parse().unwrap_or(0);
                    ((h * 3600 + m * 60 + s) * 1000 + ms) as f64
                })
                .collect();
            let body = lines[index + 1..].join("\n").trim().to_owned();
            (times.len() == 2 && times[1] > times[0] && !body.is_empty()).then(|| Cue { start: times[0], end: times[1], text: body })
        })
        .collect();
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

// ---- Speech ----

/// Subgen on a PC that is off: nobody waits long for it.
const SERVICE_CONNECT: Duration = Duration::from_secs(2);

/// Speech windows from Subgen (Silero VAD), when it is reachable and can read the media.
pub async fn companion_speech(service: &str, media: &str, duration_ms: i64) -> Option<Vec<Window>> {
    let service_local = service.contains("127.0.0.1") || service.contains("localhost");
    let media_local = media.contains("127.0.0.1") || media.contains("localhost");
    if media_local && !service_local {
        return None; // A server on another machine cannot read this PC's 127.0.0.1.
    }
    let client = reqwest::Client::builder().connect_timeout(SERVICE_CONNECT).timeout(Duration::from_secs(180)).build().ok()?;
    let body: serde_json::Value = client
        .get(format!("{}/speech", service.trim_end_matches('/')))
        .query(&[("media", media), ("duration_ms", &duration_ms.to_string())])
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let windows: Vec<Window> = body
        .get("windows")?
        .as_array()?
        .iter()
        .filter_map(|w| {
            let bins = w.get("bins")?.as_u64()? as usize;
            let mut speech = vec![false; bins];
            for run in w.get("runs").and_then(|r| r.as_array()).into_iter().flatten() {
                let from = run.get(0)?.as_u64()? as usize;
                let to = run.get(1)?.as_u64()? as usize;
                for b in speech.iter_mut().take(to.min(bins)).skip(from.min(bins)) {
                    *b = true;
                }
            }
            Some(Window { start: w.get("start")?.as_i64()?, speech })
        })
        .filter(|w| !w.speech.is_empty())
        .collect();
    (!windows.is_empty()).then_some(windows)
}

/// Speech windows found here, all over the video: for when [`listen`] found no
/// subtitle sure of its place (over a torrent this fetches from the whole file).
pub fn local_speech(media: &str, duration_ms: i64, audio_id: Option<i64>, dir: &std::path::Path, stale: &(dyn Fn() -> bool + Sync)) -> Option<Vec<Window>> {
    // A few samplers side by side: over the network their waits overlap.
    const SAMPLERS: usize = 3;
    let starts: Vec<i64> =
        (0..WINDOWS).map(|i| ((duration_ms - WINDOW_MS) as f64 * (i as f64 + 0.5) / WINDOWS as f64).round() as i64).collect();
    let windows = sample(media, &starts, audio_id, dir, SAMPLERS, stale);
    (windows.len() >= 4).then_some(windows)
}

/// The windows from `starts` that could be read, in time order, by `count` samplers.
fn sample(media: &str, starts: &[i64], audio_id: Option<i64>, dir: &std::path::Path, count: usize, stale: &(dyn Fn() -> bool + Sync)) -> Vec<Window> {
    if std::fs::create_dir_all(dir).is_err() {
        return vec![];
    }
    let mut windows: Vec<Window> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..count)
            .map(|n| {
                let mine: Vec<i64> = starts.iter().copied().skip(n).step_by(count).collect();
                let wav = dir.join(format!("speech-window-{n}.wav"));
                scope.spawn(move || {
                    let sampler = Sampler::new(audio_id, wav)?;
                    Some(mine.into_iter().filter_map(|start| sampler.window(media, start, stale)).collect::<Vec<_>>())
                })
            })
            .collect();
        workers.into_iter().filter_map(|w| w.join().ok().flatten()).flatten().collect()
    });
    windows.sort_by_key(|w| w.start);
    windows
}

/// A second, video-less mpv that decodes 30 s of the playing audio track at a
/// time to 16 kHz mono PCM, where a small model tells voices.
pub struct Sampler {
    player: crate::mpv::Mpv,
    wav: PathBuf,
}

impl Sampler {
    pub fn new(audio_id: Option<i64>, wav: PathBuf) -> Option<Sampler> {
        let player = crate::mpv::Mpv::new(&[
            ("vo", "null"),
            ("vid", "no"),
            ("sid", "no"),
            ("ao", "pcm"),
            ("ao-pcm-waveheader", "yes"),
            ("audio-channels", "mono"),
            ("audio-samplerate", "16000"),
            ("audio-format", "s16"),
            ("idle", "yes"),
            ("keep-open", "no"),
            ("cache", "yes"),
            ("hr-seek", "yes"),
            ("terminal", "no"),
        ])
        .ok()?;
        if let Some(id) = audio_id {
            player.set_string("aid", &id.to_string());
        }
        Some(Sampler { player, wav })
    }

    /// The sound of the 30 s from `start` (ms) at 16 kHz; None when it could not be read.
    pub fn sound(&self, media: &str, start: i64, stale: &(dyn Fn() -> bool + Sync)) -> Option<Vec<f32>> {
        let player = &self.player;
        let _ = std::fs::remove_file(&self.wav);
        player.set_string("ao-pcm-file", &self.wav.to_string_lossy());
        player.set_string("start", &format!("{:.3}", start as f64 / 1000.0));
        player.set_string("end", &format!("{:.3}", (start + WINDOW_MS) as f64 / 1000.0));
        player.command(&["loadfile", media, "replace"]);
        // Started, then back to idle when the window is written.
        let begun = std::time::Instant::now();
        while player.get_flag("idle-active").unwrap_or(true) && begun.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        while !player.get_flag("idle-active").unwrap_or(false) {
            if stale() || begun.elapsed() > Duration::from_secs(120) {
                player.command(&["stop"]);
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let wav = std::fs::read(&self.wav).ok()?;
        let data = wav.windows(4).position(|w| w == b"data")? + 8;
        let sound: Vec<f32> = wav.get(data..)?.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        (sound.len() >= voice::RATE * (WINDOW_MS / 1000) as usize / 2).then_some(sound)
    }

    /// Where people speak in it, by the voice model of the TV app
    /// (stremio-mobile, core/src/voice.rs): loudness takes film music for speech.
    fn window(&self, media: &str, start: i64, stale: &(dyn Fn() -> bool + Sync)) -> Option<Window> {
        Some(Window { start, speech: voice::speech(&self.sound(media, start, stale)?, voice::RATE) })
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.wav);
    }
}

/// The first of these subtitles to arrive: enough to know where to listen, not
/// all of them, or the slowest addon would hold everything back.
pub async fn anchor_texts(candidates: &[Candidate]) -> Vec<String> {
    use futures::StreamExt;
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(15)).build() else { return vec![] };
    let mut reading: futures::stream::FuturesUnordered<_> = candidates
        .iter()
        .take(ANCHOR_TEXTS)
        .map(|c| (client.clone(), c.url.clone()))
        .map(|(client, url)| async move { read(&client, &url).await })
        .collect();
    let mut texts = Vec::new();
    while let Some(text) = reading.next().await {
        texts.extend(text.filter(|t| parse(t).len() >= DIALOGUE_CUES));
        if texts.len() >= ENOUGH_TEXTS {
            break;
        }
    }
    texts
}

async fn read(client: &reqwest::Client, url: &str) -> Option<String> {
    let bytes = client.get(url).send().await.ok()?.error_for_status().ok()?.bytes().await.ok()?;
    (bytes.len() <= 2_097_152).then(|| decode(&bytes))
}

/// Listens after the point being watched, where the subtitles have dialogue,
/// until one of them is sure of its place: two stretches are often enough.
/// The rule of the TV and Android apps (tvSpeech.js, AutoSubtitles.kt).
pub fn listen(media: &str, duration_ms: i64, position_ms: i64, texts: &[String], audio_id: Option<i64>, dir: &std::path::Path, stale: &(dyn Fn() -> bool + Sync)) -> Option<Vec<Window>> {
    let captions: Vec<Vec<anchor::Cue>> = texts.iter().map(|t| parse(t).iter().map(|c| (c.start, c.end)).collect()).collect();
    let starts = stretches(position_ms, duration_ms, &captions);
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let sure = |heard: &[Window]| {
        let trial = Alignment::new(duration_ms, heard.to_vec());
        heard.len() >= ANCHOR_WINDOWS && (texts.iter().any(|t| trial.evaluate(t).is_some()) || trial.anchored(&texts).is_some())
    };
    // The first two at once, then one more at a time.
    let first = starts.len().min(ANCHOR_WINDOWS);
    let mut heard = sample(media, &starts[..first], audio_id, dir, first, stale);
    if sure(&heard) {
        return Some(heard);
    }
    let sampler = Sampler::new(audio_id, dir.join("speech-window.wav"))?;
    let mut failures = first - heard.len();
    for &start in &starts[first..] {
        if stale() || failures > 3 {
            break;
        }
        let Some(window) = sampler.window(media, start, stale) else {
            failures += 1;
            continue;
        };
        heard.push(window);
        heard.sort_by_key(|w| w.start);
        if sure(&heard) {
            return Some(heard);
        }
    }
    None
}

/// Where to listen (ms), in order: stretches after `position` with dialogue in
/// most of the subtitles. In a quiet part several in a row say nothing about
/// the timing.
fn stretches(position: i64, duration: i64, subtitles: &[Vec<anchor::Cue>]) -> Vec<i64> {
    // Films open with logos and music: nobody speaks yet.
    const OPENING_MS: i64 = 120_000;
    const AHEAD: i64 = 80;
    // Neither silence nor talk without a pause lines up.
    const TALK: std::ops::RangeInclusive<f64> = 0.25..=0.85;
    const PAL: f64 = 25.0 / 23.976;
    let from = position.max(OPENING_MS).min(duration - WINDOWS as i64 * WINDOW_MS).max(0);
    let all: Vec<i64> = (0..AHEAD).map(|i| from + i * WINDOW_MS).filter(|at| at + WINDOW_MS <= duration).collect();
    // The same film at 24 and at 25 fps has subtitles minutes apart late in
    // it. Which speed this file has is not known yet: each has its say.
    let end = |cues: &[anchor::Cue]| cues.last().map_or(0.0, |c| c.1);
    let (fast, slow): (Vec<_>, Vec<_>) = subtitles.iter().partition(|cues| subtitles.iter().any(|other| (end(other) - end(cues) * PAL).abs() < 10_000.0));
    let talks = |cues: &[anchor::Cue], at: i64| {
        let (a, b) = (at as f64, (at + WINDOW_MS) as f64);
        let covered: f64 = cues.iter().map(|c| (c.1.min(b) - c.0.max(a)).max(0.0)).sum();
        TALK.contains(&(covered / WINDOW_MS as f64))
    };
    let most = |group: &[&Vec<anchor::Cue>], at: i64| group.is_empty() || group.iter().filter(|cues| talks(cues, at)).count() * 2 > group.len();
    let talk: Vec<i64> = all.iter().copied().filter(|at| !subtitles.is_empty() && most(&fast, *at) && most(&slow, *at)).collect();
    let mut chosen = if talk.len() < 4 { all } else { talk };
    chosen.truncate(WINDOWS);
    chosen
}

// ---- Selection ----

/// A subtitle from an addon or Subgen.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub id: String,
    pub lang: String,
    pub url: String,
    pub origin: String,
}

/// A subtitle that fits, moved into place, in a file mpv can load.
#[derive(Clone, Debug)]
pub struct Synced {
    pub lang: String,
    pub origin: String,
    pub path: PathBuf,
    pub score: f64,
}

/// Subgen's human-made subtitles for an IMDb id (OpenSubtitles and others).
pub async fn human(service: &str, imdb: &str, duration_ms: i64, filename: Option<&str>) -> Vec<Candidate> {
    if !imdb.starts_with("tt") {
        return vec![];
    }
    let client = match reqwest::Client::builder().connect_timeout(SERVICE_CONNECT).timeout(Duration::from_secs(20)).build() {
        Ok(c) => c,
        Err(_) => return vec![],
    };
    let mut request = client
        .get(format!("{}/human/list", service.trim_end_matches('/')))
        .query(&[("id", imdb), ("duration_ms", &duration_ms.to_string())]);
    if let Some(f) = filename.filter(|f| !f.is_empty()) {
        request = request.query(&[("filename", f)]);
    }
    let Ok(body) = async { request.send().await?.error_for_status()?.json::<serde_json::Value>().await }.await else {
        return vec![];
    };
    body.get("subtitles")
        .and_then(|s| s.as_array())
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let label = s.get("label").and_then(|l| l.as_str()).unwrap_or("");
            let lang = if label.contains("Brasil") { "pob".to_owned() } else { s.get("lang")?.as_str()?.to_owned() };
            Some(Candidate {
                id: s.get("id")?.as_str()?.to_owned(),
                lang,
                url: s.get("url")?.as_str()?.to_owned(),
                origin: s.get("source").and_then(|x| x.as_str()).unwrap_or("Subgen").to_owned(),
            })
        })
        .collect()
}

/// Checks candidates against the speech: those that fit, best first, at most
/// MAX_PER_LANGUAGE per language, mirrors of one file once.
pub struct Checker {
    alignment: Alignment,
    dir: PathBuf,
    checked: HashMap<String, Option<Synced>>,
    attempts: HashMap<String, usize>,
    contents: HashSet<String>,
    /// Lines up what does not fit on its own.
    beside: Option<Alignment>,
}

impl Checker {
    pub fn new(alignment: Alignment, dir: PathBuf) -> Checker {
        let _ = std::fs::create_dir_all(&dir);
        Checker { alignment, dir, checked: HashMap::new(), attempts: HashMap::new(), contents: HashSet::new(), beside: None }
    }

    /// Writes a subtitle in place to its file; None for a mirror of one already there.
    fn save(&mut self, c: &Candidate, text: &str, m: Matched) -> Option<Synced> {
        let lang = languages::key(&c.lang);
        if !self.contents.insert(format!("{lang}\n{}", m.vtt)) {
            return None;
        }
        // Characters the provider already lost ("t?buas"): any clean subtitle
        // of the same language comes first.
        let score = if text.matches('\u{FFFD}').count() > 2 { m.score * 0.5 } else { m.score };
        // The folder exists only when the app sampled the speech itself.
        std::fs::create_dir_all(&self.dir).ok()?;
        let path = self.dir.join(format!("sync-{}.vtt", self.contents.len()));
        std::fs::write(&path, &m.vtt).ok()?;
        Some(Synced { lang, origin: c.origin.clone(), path, score })
    }

    pub async fn check(&mut self, candidates: &[Candidate]) -> Vec<Synced> {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(15)).build().unwrap();
        let mut todo = Vec::new();
        for c in candidates {
            if self.checked.contains_key(&c.url) {
                continue;
            }
            let lang = languages::key(&c.lang);
            let count = self.attempts.entry(lang).or_insert(0);
            if *count < MAX_ATTEMPTS {
                *count += 1;
                todo.push(c.clone());
            }
        }
        let mut loaded: Vec<(Candidate, String, bool)> = Vec::new();
        for batch in todo.chunks(4) {
            let texts = futures::future::join_all(batch.iter().map(|c| {
                let client = client.clone();
                async move { read(&client, &c.url).await }
            }))
            .await;
            for (c, text) in batch.iter().zip(texts) {
                let matched = text.as_deref().and_then(|t| {
                    // One that needs many cuts belongs to another version of the film.
                    self.alignment.evaluate(t).or_else(|| self.beside.as_ref()?.evaluate(t).filter(|m| m.cuts <= 1))
                });
                let fits = matched.is_some();
                let result = matched.and_then(|m| self.save(c, text.as_deref().unwrap_or_default(), m));
                self.checked.insert(c.url.clone(), result);
                if let Some(text) = text {
                    loaded.push((c.clone(), text, fits));
                }
            }
        }
        // Those that did not fit on their own: beside the first one sure of its
        // place, which then also serves the other languages.
        if self.beside.is_none() && loaded.iter().any(|(_, _, fits)| !fits) {
            loaded.sort_by_key(|(_, _, fits)| !fits);
            let texts: Vec<&str> = loaded.iter().take(ANCHOR_TEXTS).map(|(_, t, _)| t.as_str()).collect();
            self.beside = self.alignment.anchored(&texts);
            for (c, text, _) in loaded.iter().filter(|(_, _, fits)| !fits) {
                if let Some(m) = self.beside.as_ref().and_then(|b| b.evaluate(text)).filter(|m| m.cuts <= 1) {
                    let result = self.save(c, text, m);
                    self.checked.insert(c.url.clone(), result);
                }
            }
        }
        let mut by_lang: HashMap<String, Vec<Synced>> = HashMap::new();
        for s in self.checked.values().flatten() {
            by_lang.entry(s.lang.clone()).or_default().push(s.clone());
        }
        let mut out = Vec::new();
        for (_, mut group) in by_lang {
            group.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap());
            out.extend(group.into_iter().take(MAX_PER_LANGUAGE));
        }
        out
    }
}

/// Subtitle files come in UTF-8 or, often, Windows-1252/Latin-1.
fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech at the given seconds of a window starting at `start` ms.
    fn window(start: i64, talks: &[(f64, f64)]) -> Window {
        let mut speech = vec![false; (WINDOW_MS / BIN) as usize];
        for &(a, b) in talks {
            let from = ((a * 1000.0 - start as f64) / BIN as f64).max(0.0) as usize;
            let to = (((b * 1000.0 - start as f64) / BIN as f64).max(0.0) as usize).min(speech.len());
            for s in speech.iter_mut().take(to).skip(from) {
                *s = true;
            }
        }
        Window { start, speech }
    }

    #[test]
    fn listens_where_there_is_dialogue() {
        // Lines half of the time, but none from minute 10 to 15.
        let cues: Vec<anchor::Cue> = (0..1500).map(|i| i as f64 * 4000.0).filter(|t| !(600_000.0..900_000.0).contains(t)).map(|t| (t, t + 2000.0)).collect();
        assert_eq!(stretches(600_000, 6_000_000, &[cues.clone(), cues])[0], 900_000);
        assert_eq!(stretches(600_000, 6_000_000, &[])[..2], [600_000, 630_000]);
        assert!(stretches(5_999_000, 6_000_000, &[]).iter().all(|at| at + WINDOW_MS <= 6_000_000));
    }

    #[test]
    fn moves_a_late_subtitle_into_place_and_rejects_another_film() {
        // Lines of irregular length and pauses, like real speech; the subtitle is 3.2 s late.
        let mut seed: u64 = 7;
        let mut random = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        let mut lines: Vec<(f64, f64)> = Vec::new();
        let mut t = 1.0;
        while t < 5590.0 {
            let length = 0.8 + random() * 3.5;
            lines.push((t, t + length));
            t += length + 0.3 + random() * random() * 9.0;
        }
        let duration = 5_600_000;
        let windows: Vec<Window> = (0..WINDOWS)
            .map(|i| {
                let start = ((duration - WINDOW_MS) as f64 * (i as f64 + 0.5) / WINDOWS as f64) as i64;
                window(start, &lines)
            })
            .collect();
        let alignment = Alignment::new(duration, windows);
        let mut srt = String::new();
        for (i, (a, b)) in lines.iter().enumerate() {
            let (a, b) = ((a + 3.2) * 1000.0, (b + 3.2) * 1000.0);
            srt.push_str(&format!("{}\n{} --> {}\nline {i}\n\n", i + 1, stamp(a).replace('.', ","), stamp(b).replace('.', ",")));
        }
        let matched = alignment.evaluate(&srt).expect("fits");
        // Back in place to within one 20 ms bin.
        let placed = parse(&matched.vtt);
        assert!((placed[0].start - lines[0].0 * 1000.0).abs() <= BIN as f64 + 1.0, "{}", &matched.vtt[..120]);
        assert!((placed[100].start - lines[100].0 * 1000.0).abs() <= BIN as f64 + 1.0, "{} {} / {} cues of {}", placed[100].start, lines[100].0 * 1000.0, placed.len(), lines.len());
        // Another film: lines at unrelated times.
        let mut other = String::new();
        for i in 0..600 {
            let a = i as f64 * 9.3 + (i * 7 % 5) as f64;
            other.push_str(&format!("{}\n{} --> {}\nx\n\n", i + 1, stamp(a * 1000.0).replace('.', ","), stamp(a * 1000.0 + 1800.0).replace('.', ",")));
        }
        assert!(alignment.evaluate(&other).is_none());
    }
}
