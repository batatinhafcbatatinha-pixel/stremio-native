//! Skip segments (recap, intro, credits) of an episode, in milliseconds.
//! Sources, best first: marks made on this PC, the companion service (its
//! marks, audio fingerprint detection, IntroDB and TheIntroDB) or, without
//! it, TheIntroDB and then IntroDB directly. The same rules as the web and TV apps.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const TYPES: [&str; 3] = ["recap", "intro", "outro"];

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub kind: String,
    pub start: f64,
    pub end: f64,
}

/// "tt0903747:1:3" → (imdb, season, episode).
pub fn parse_episode(id: &str) -> Option<(String, u32, u32)> {
    let mut parts = id.split(':');
    let imdb = parts.next()?;
    let season = parts.next()?.parse().ok()?;
    let episode = parts.next()?.parse().ok()?;
    (imdb.starts_with("tt") && imdb[2..].chars().all(|c| c.is_ascii_digit()) && parts.next().is_none()).then(|| (imdb.to_owned(), season, episode))
}

fn valid(s: &Segment) -> bool {
    TYPES.contains(&s.kind.as_str()) && s.start.is_finite() && s.end.is_finite() && s.end > s.start
}

/// One segment per type; earlier lists win.
pub fn merge(lists: &[&[Segment]]) -> Vec<Segment> {
    let mut by_type: Vec<Segment> = Vec::new();
    for list in lists {
        for s in list.iter().filter(|s| valid(s)) {
            if !by_type.iter().any(|k| k.kind == s.kind) {
                by_type.push(s.clone());
            }
        }
    }
    by_type.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    by_type
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct Mark {
    start: f64,
    end: f64,
}

type Marks = BTreeMap<String, BTreeMap<String, Mark>>;

pub fn local_marks(episode: &str) -> Vec<Segment> {
    let marks: Marks = crate::store::load("skip-marks");
    marks.get(episode).map(|m| m.iter().map(|(k, v)| Segment { kind: k.clone(), start: v.start, end: v.end }).filter(valid).collect()).unwrap_or_default()
}

/// Saves (or with `None`, removes) a mark of `kind` on this PC and, when the
/// companion is there, on it too (other devices then see it).
pub fn save_mark(episode: &str, kind: &str, range: Option<(f64, f64)>) {
    let mut marks: Marks = crate::store::load("skip-marks");
    let entry = marks.entry(episode.to_owned()).or_default();
    match range {
        Some((start, end)) => {
            entry.insert(kind.to_owned(), Mark { start: start.round(), end: end.round() });
        }
        None => {
            entry.remove(kind);
        }
    }
    if entry.is_empty() {
        marks.remove(episode);
    }
    crate::store::save("skip-marks", &marks);
    if let Some(base) = crate::companion::url() {
        let body = json!({"type": kind, "start": range.map(|r| r.0.round()), "end": range.map(|r| r.1.round())});
        let url = format!("{base}/segments/{episode}/mark");
        crate::runtime().spawn(async move {
            let _ = crate::companion::post_json(&url, &body, 10).await;
        });
    }
}

fn from_list(list: &Value) -> Vec<Segment> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some(Segment { kind: s["type"].as_str()?.to_owned(), start: s["start"].as_f64()?, end: s["end"].as_f64()? }))
        .filter(valid)
        .collect()
}

/// The segments of a TheIntroDB (skipdb.tv) or IntroDB (introdb.app) answer.
fn from_database(segments: &Value) -> Vec<Segment> {
    TYPES
        .iter()
        .filter_map(|kind| {
            let item = &segments[kind];
            if item.is_null() || item["match"] == "out-of-range" {
                return None;
            }
            Some(Segment { kind: (*kind).to_owned(), start: item["start_ms"].as_f64()?, end: item["end_ms"].as_f64()? })
        })
        .filter(valid)
        .collect()
}

/// What the services know of an episode. `media` is an address the
/// companion can read (for audio detection); `on_update` gets every new
/// answer while the detection runs (polled every 15 s, at most 40 times).
pub async fn remote(episode: String, duration_ms: f64, media: Option<String>, on_update: impl Fn(Vec<Segment>, String)) {
    let Some((imdb, season, number)) = parse_episode(&episode) else { return };
    let skipdb = || async {
        let url = format!("https://api.skipdb.tv/api/segments?imdb_id={imdb}&season={season}&episode={number}&duration={}", (duration_ms / 1000.0).round());
        let known = crate::companion::get_json(&url, 10).await.map(|d| from_database(&d["segments"])).unwrap_or_default();
        if known.iter().any(|s| s.kind == "intro") {
            return known;
        }
        let url = format!("https://api.introdb.app/segments?imdb_id={imdb}&season={season}&episode={number}");
        let more = crate::companion::get_json(&url, 10).await.map(|d| from_database(&d)).unwrap_or_default();
        merge(&[&known, &more])
    };
    let Some(base) = crate::companion::url() else {
        on_update(skipdb().await, "none".into());
        return;
    };
    let mut asked_detection = false;
    for _ in 0..40 {
        let Some(data) = crate::companion::get_json(&format!("{base}/segments/{episode}?duration={}", duration_ms.round()), 10).await else {
            on_update(skipdb().await, "none".into());
            return;
        };
        let segments = from_list(&data["segments"]);
        let detection = data["detection"].as_str().unwrap_or("none").to_owned();
        let has_intro = segments.iter().any(|s| s.kind == "intro");
        let busy = detection == "queued" || detection == "running";
        on_update(segments, detection.clone());
        if !has_intro && !busy && !asked_detection {
            let Some(url) = media.as_ref() else { return };
            asked_detection = true;
            let body = json!({"url": url, "duration": duration_ms.round()});
            let _ = crate::companion::post_json(&format!("{base}/segments/{episode}/detect"), &body, 10).await;
        } else if !busy {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
    }
}

/// Which skip applies at `time`: the recap first, then the intro; a recap
/// right before the intro skips both at once. (from, to, kind)
pub fn skip_target(segments: &[Segment], time: f64) -> Option<(f64, f64, String)> {
    let recap = segments.iter().find(|s| s.kind == "recap");
    let intro = segments.iter().find(|s| s.kind == "intro");
    let candidate = match recap {
        Some(r) if time < r.end => Some(r),
        _ => intro,
    }?;
    if candidate.kind == "recap" {
        if let Some(i) = intro.filter(|i| i.start - candidate.end < 5000.0 && i.start >= candidate.start) {
            return Some((candidate.start, i.end, "intro".into()));
        }
    }
    Some((candidate.start, candidate.end, candidate.kind.clone()))
}

pub enum Offer {
    Skip { to: f64, kind: String },
    Next,
}

/// The button to offer at `time` (ms): inside a known segment, or the next
/// episode from the credits on.
pub fn offer_at(segments: &[Segment], time: f64, has_next: bool) -> Option<Offer> {
    if let Some((from, to, kind)) = skip_target(segments, time) {
        if time >= from - 500.0 && time < to - 1500.0 {
            return Some(Offer::Skip { to, kind });
        }
    }
    let outro = segments.iter().find(|s| s.kind == "outro");
    if has_next && outro.is_some_and(|o| time >= o.start) {
        return Some(Offer::Next);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(kind: &str, start: f64, end: f64) -> Segment {
        Segment { kind: kind.into(), start, end }
    }

    #[test]
    fn episode_ids() {
        assert_eq!(parse_episode("tt0903747:1:3"), Some(("tt0903747".into(), 1, 3)));
        assert_eq!(parse_episode("tt0903747"), None);
        assert_eq!(parse_episode("kitsu:1:2"), None);
    }

    #[test]
    fn recap_then_intro_skips_both() {
        let list = vec![seg("recap", 0.0, 60_000.0), seg("intro", 62_000.0, 150_000.0)];
        assert_eq!(skip_target(&list, 10_000.0), Some((0.0, 150_000.0, "intro".into())));
        assert!(matches!(offer_at(&list, 100_000.0, false), Some(Offer::Skip { to, .. }) if to == 150_000.0));
    }

    #[test]
    fn credits_offer_next() {
        let list = vec![seg("outro", 1_200_000.0, 1_300_000.0)];
        assert!(matches!(offer_at(&list, 1_250_000.0, true), Some(Offer::Next)));
        assert!(offer_at(&list, 1_250_000.0, false).is_none());
    }

    #[test]
    fn database_answers() {
        let answer = json!({"imdb_id": "tt0903747", "intro": {"start_ms": 1000, "end_ms": 31000}, "recap": null, "outro": null});
        assert_eq!(from_database(&answer), vec![seg("intro", 1000.0, 31000.0)]);
        let far = json!({"intro": {"start_ms": 1000, "end_ms": 31000, "match": "out-of-range"}});
        assert!(from_database(&far).is_empty());
    }

    #[test]
    fn merge_keeps_the_first_of_each_type() {
        let mine = [seg("intro", 1.0, 2.0)];
        let theirs = [seg("intro", 5.0, 9.0), seg("outro", 10.0, 20.0)];
        let merged = merge(&[&mine, &theirs]);
        assert_eq!(merged, vec![seg("intro", 1.0, 2.0), seg("outro", 10.0, 20.0)]);
    }
}
