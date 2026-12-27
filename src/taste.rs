//! Recommendations from what was watched, similar titles and more from the
//! same director, from Cinemeta's catalogs (the same scoring as the web and
//! TV apps: genres and people of the most watched titles).

use crate::backend::LibEntry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

const CINEMETA: &str = "https://v3-cinemeta.strem.io";
const META_CACHE_MAX: usize = 1000;
const META_TTL: u64 = 30 * 24 * 3600;
const MAX_SEEDS: usize = 40;
const TOP_GENRES: usize = 3;
const HOUR_MS: f64 = 3_600_000.0;
const MIN_SEED_MS: u64 = 15 * 60 * 1000;

/// A title to show (poster, name, year).
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub poster: Option<String>,
    pub year: String,
    pub watched: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Slim {
    pub genres: Vec<String>,
    pub director: Vec<String>,
    pub cast: Vec<String>,
    pub at: u64,
}

struct Seed {
    id: String,
    kind: String,
    weight: f64,
}

#[derive(Default)]
pub struct Profile {
    pub genres: Vec<(String, f64)>,
    pub people: Vec<(String, f64)>,
    pub types: HashMap<String, f64>,
}

fn is_imdb(id: &str) -> bool {
    id.len() > 2 && id.starts_with("tt") && id[2..].chars().all(|c| c.is_ascii_digit())
}

fn seed_weight(item: &LibEntry) -> f64 {
    let hours = item.watched_ms as f64 / HOUR_MS;
    hours.max(0.0).ln_1p() + if item.finished { 1.0 } else { 0.0 } + if item.removed { 0.0 } else { 0.5 }
}

fn seeds_from(items: &[LibEntry]) -> Vec<Seed> {
    let mut seeds: Vec<Seed> = items
        .iter()
        .filter(|i| is_imdb(&i.id) && (i.kind == "movie" || i.kind == "series") && (i.watched_ms >= MIN_SEED_MS || i.finished))
        .map(|i| Seed { id: i.id.clone(), kind: i.kind.clone(), weight: seed_weight(i) })
        .collect();
    seeds.sort_by(|a, b| b.weight.partial_cmp(&a.weight).unwrap_or(std::cmp::Ordering::Equal));
    seeds.truncate(MAX_SEEDS);
    seeds
}

fn ranked(weights: HashMap<String, f64>) -> Vec<(String, f64)> {
    let mut list: Vec<(String, f64)> = weights.into_iter().collect();
    list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    list
}

fn build_profile(seeds: &[Seed], metas: &BTreeMap<String, Slim>) -> Profile {
    let (mut genres, mut people, mut types) = (HashMap::new(), HashMap::new(), HashMap::new());
    for seed in seeds {
        *types.entry(seed.kind.clone()).or_insert(0.0) += seed.weight;
        let Some(meta) = metas.get(&seed.id) else { continue };
        for g in &meta.genres {
            *genres.entry(g.clone()).or_insert(0.0) += seed.weight;
        }
        for d in &meta.director {
            *people.entry(d.clone()).or_insert(0.0) += seed.weight;
        }
        for c in meta.cast.iter().take(4) {
            *people.entry(c.clone()).or_insert(0.0) += seed.weight * 0.5;
        }
    }
    Profile { genres: ranked(genres), people: ranked(people), types }
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn slim(meta: &Value) -> Slim {
    let genres = if meta["genres"].is_array() { strings(&meta["genres"]) } else { strings(&meta["genre"]) };
    let mut cast = strings(&meta["cast"]);
    cast.truncate(6);
    Slim { genres, director: strings(&meta["director"]), cast, at: crate::store::now() }
}

fn score(candidates: &[Value], profile: &Profile, excluded: &HashSet<String>) -> Vec<Value> {
    let genre_w: HashMap<&str, f64> = profile.genres.iter().map(|(n, w)| (n.as_str(), *w)).collect();
    let people_w: HashMap<&str, f64> = profile.people.iter().map(|(n, w)| (n.as_str(), *w)).collect();
    let max_genre = profile.genres.first().map(|g| g.1).filter(|w| *w > 0.0).unwrap_or(1.0);
    let max_person = profile.people.first().map(|p| p.1).filter(|w| *w > 0.0).unwrap_or(1.0);
    let mut seen = HashSet::new();
    let mut scored: Vec<(f64, Value)> = candidates
        .iter()
        .filter(|m| m["id"].as_str().is_some_and(|id| is_imdb(id) && !excluded.contains(id) && seen.insert(id.to_owned())))
        .map(|m| {
            let genres = strings(&m["genres"]);
            let genre_score = genres.iter().map(|g| genre_w.get(g.as_str()).unwrap_or(&0.0) / max_genre).sum::<f64>() / (genres.len().max(1) as f64).sqrt();
            let mut people = strings(&m["director"]);
            people.extend(strings(&m["cast"]).into_iter().take(4));
            let people_score = people.iter().map(|p| people_w.get(p.as_str()).unwrap_or(&0.0) / max_person).sum::<f64>();
            let rating = m["imdbRating"].as_str().and_then(|r| r.parse::<f64>().ok()).unwrap_or(6.0);
            (genre_score + 0.6 * people_score + 0.15 * rating, m.clone())
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.into_iter().map(|(_, m)| m).collect()
}

fn pick(meta: &Value, watched: &HashSet<String>) -> Option<Pick> {
    let id = meta["id"].as_str()?.to_owned();
    Some(Pick {
        watched: watched.contains(&id),
        kind: meta["type"].as_str().unwrap_or("movie").to_owned(),
        name: meta["name"].as_str().unwrap_or("").to_owned(),
        poster: meta["poster"].as_str().map(str::to_owned),
        year: meta["releaseInfo"].as_str().unwrap_or("").to_owned(),
        id,
    })
}

async fn fetch(url: String) -> Option<Value> {
    crate::companion::get_json(&url, 15).await
}

/// Genres, directors and cast of `seeds`, cached for a month.
async fn seed_metas(seeds: &[(String, String)]) -> BTreeMap<String, Slim> {
    let mut cache: BTreeMap<String, Slim> = crate::store::load("taste-meta");
    let now = crate::store::now();
    let missing: Vec<&(String, String)> = seeds.iter().filter(|(id, _)| cache.get(id).map(|m| now - m.at > META_TTL).unwrap_or(true)).collect();
    let answers = futures::future::join_all(missing.iter().map(|(id, kind)| fetch(format!("{CINEMETA}/meta/{kind}/{id}.json")))).await;
    let mut changed = false;
    for ((id, _), answer) in missing.iter().zip(answers) {
        if let Some(meta) = answer.as_ref().map(|a| &a["meta"]).filter(|m| m.is_object()) {
            cache.insert(id.clone(), slim(meta));
            changed = true;
        }
    }
    if changed {
        if cache.len() > META_CACHE_MAX {
            let mut by_age: Vec<(String, u64)> = cache.iter().map(|(k, v)| (k.clone(), v.at)).collect();
            by_age.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
            for (k, _) in by_age.into_iter().skip(META_CACHE_MAX) {
                cache.remove(&k);
            }
        }
        crate::store::save("taste-meta", &cache);
    }
    cache
}

async fn candidates(profile: &Profile, only: Option<&str>) -> Vec<Value> {
    let types: Vec<String> = match only {
        Some(t) => vec![t.to_owned()],
        None => profile.types.keys().filter(|t| *t == "movie" || *t == "series").cloned().collect(),
    };
    let genres: Vec<&String> = profile.genres.iter().take(TOP_GENRES).map(|(n, _)| n).collect();
    let mut urls = Vec::new();
    for t in &types {
        for g in &genres {
            for catalog in ["top", "imdbRating"] {
                urls.push(format!("{CINEMETA}/catalog/{t}/{catalog}/genre={}.json", crate::companion::encode(g)));
            }
        }
    }
    futures::future::join_all(urls.into_iter().map(fetch))
        .await
        .into_iter()
        .flatten()
        .flat_map(|v| v["metas"].as_array().cloned().unwrap_or_default())
        .collect()
}

fn seen_ids(items: &[LibEntry]) -> HashSet<String> {
    items.iter().filter(|i| i.watched_ms > 0 || i.finished).map(|i| i.id.clone()).collect()
}

/// "For you": titles like the most watched ones, none already in the library.
pub async fn recommend(items: Vec<LibEntry>, limit: usize) -> Vec<Pick> {
    let abandoned: HashSet<String> = crate::lists::abandoned_ids().into_iter().collect();
    let kept: Vec<LibEntry> = items.iter().filter(|i| !abandoned.contains(&i.id)).cloned().collect();
    let seeds = seeds_from(&kept);
    if seeds.is_empty() {
        return vec![];
    }
    let metas = seed_metas(&seeds.iter().map(|s| (s.id.clone(), s.kind.clone())).collect::<Vec<_>>()).await;
    let profile = build_profile(&seeds, &metas);
    if profile.genres.is_empty() {
        return vec![];
    }
    let mut excluded: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
    excluded.extend(abandoned);
    let found = candidates(&profile, None).await;
    score(&found, &profile, &excluded).iter().filter_map(|m| pick(m, &HashSet::new())).take(limit).collect()
}

/// Titles like this one (its genres and people), not yet watched.
pub async fn similar(kind: &str, id: &str, items: Vec<LibEntry>, limit: usize) -> Vec<Pick> {
    if !is_imdb(id) || !(kind == "movie" || kind == "series") {
        return vec![];
    }
    let seeds = vec![Seed { id: id.to_owned(), kind: kind.to_owned(), weight: 1.0 }];
    let metas = seed_metas(&[(id.to_owned(), kind.to_owned())]).await;
    let profile = build_profile(&seeds, &metas);
    if profile.genres.is_empty() {
        return vec![];
    }
    let mut excluded = seen_ids(&items);
    excluded.insert(id.to_owned());
    excluded.extend(crate::lists::abandoned_ids());
    let found = candidates(&profile, Some(kind)).await;
    score(&found, &profile, &excluded).iter().filter_map(|m| pick(m, &HashSet::new())).take(limit).collect()
}

/// The other films of the film's franchise, oldest first (watched ones marked).
pub async fn franchise(id: &str, items: Vec<LibEntry>) -> Vec<Pick> {
    let seen = seen_ids(&items);
    stremio_mobile::app::franchise::of(id, !crate::i18n::english()).await.iter().filter_map(|m| pick(m, &seen)).collect()
}

/// The director's other films, oldest first (watched ones marked).
pub async fn more_from_director(id: &str, items: Vec<LibEntry>, limit: usize) -> (Option<String>, Vec<Pick>) {
    if !is_imdb(id) {
        return (None, vec![]);
    }
    let metas = seed_metas(&[(id.to_owned(), "movie".to_owned())]).await;
    let Some(director) = metas.get(id).and_then(|m| m.director.first().cloned()) else { return (None, vec![]) };
    let results = fetch(format!("{CINEMETA}/catalog/movie/top/search={}.json", crate::companion::encode(&director))).await;
    let found: Vec<Value> = results.and_then(|r| r["metas"].as_array().cloned()).unwrap_or_default().into_iter().filter(|m| m["id"].as_str().is_some_and(|i| is_imdb(i) && i != id)).collect();
    let details = seed_metas(&found.iter().filter_map(|m| Some((m["id"].as_str()?.to_owned(), "movie".to_owned()))).collect::<Vec<_>>()).await;
    let year = |m: &Value| m["releaseInfo"].as_str().and_then(|r| r.get(..4)).and_then(|y| y.parse::<u32>().ok()).unwrap_or(9999);
    let mut films: Vec<Value> = found.into_iter().filter(|m| m["id"].as_str().and_then(|i| details.get(i)).is_some_and(|d| d.director.contains(&director))).collect();
    films.sort_by_key(year);
    let seen = seen_ids(&items);
    (Some(director), films.iter().filter_map(|m| pick(m, &seen)).take(limit).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scoring_prefers_shared_genres_and_people() {
        let seeds = vec![Seed { id: "tt1".into(), kind: "movie".into(), weight: 2.0 }];
        let mut metas = BTreeMap::new();
        metas.insert("tt1".into(), Slim { genres: vec!["Drama".into()], director: vec!["Ana".into()], cast: vec![], at: 0 });
        let profile = build_profile(&seeds, &metas);
        let candidates = vec![
            json!({"id": "tt2", "genres": ["Comedy"], "imdbRating": "9.0"}),
            json!({"id": "tt3", "genres": ["Drama"], "director": ["Ana"], "imdbRating": "6.0"}),
            json!({"id": "tt1", "genres": ["Drama"]}),
        ];
        let excluded: HashSet<String> = ["tt1".to_owned()].into();
        let out = score(&candidates, &profile, &excluded);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["id"], "tt3");
    }
}
