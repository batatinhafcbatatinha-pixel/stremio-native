//! X-Ray on pause: who is in the scene. The cast comes from TVmaze (series,
//! with the episode's guests) or Wikidata (films); the app compares the paused
//! frame's faces with the cast photos (faces.rs), else the companion service. Animation has no
//! faces: its voices are listed instead, with the Brazilian dub from the
//! Dublagem Wiki when the audio is Portuguese. Same sources as the web and TV.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const CACHE_DAYS: u64 = 7;
const MAX_CAST: usize = 30;
const WIKI_API: &str = "https://dublagem.fandom.com/api.php";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Member {
    pub actor: String,
    pub character: Option<String>,
    pub photo: Option<String>,
    #[serde(default)]
    pub guest: bool,
    pub dubber: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Cached {
    at: u64,
    cast: Vec<Member>,
}

fn https(url: Option<&str>) -> Option<String> {
    url.filter(|u| !u.is_empty()).map(|u| u.replacen("http:", "https:", 1))
}

async fn get(url: &str) -> Option<Value> {
    let client = crate::companion::client(12);
    for attempt in 0..2 {
        let response = client.get(url).header("accept", "application/sparql-results+json, application/json").send().await.ok()?;
        if response.status().is_server_error() && attempt == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            continue;
        }
        if !response.status().is_success() {
            return None;
        }
        return response.json().await.ok();
    }
    None
}

fn from_tvmaze(credit: &Value, guest: bool) -> Option<Member> {
    let person = &credit["person"];
    let actor = person["name"].as_str()?.to_owned();
    let character = &credit["character"];
    Some(Member {
        actor,
        character: character["name"].as_str().map(str::to_owned),
        photo: https(person["image"]["medium"].as_str()).or_else(|| https(character["image"]["medium"].as_str())),
        guest,
        dubber: None,
    })
}

async fn series_cast(imdb: &str, season: Option<u32>, episode: Option<u32>) -> Vec<Member> {
    let Some(show) = get(&format!("https://api.tvmaze.com/lookup/shows?imdb={imdb}")).await else { return vec![] };
    let Some(id) = show["id"].as_i64() else { return vec![] };
    // The show's cast and the episode's guests at the same time.
    let (main, guests) = tokio::join!(main_cast(id), guest_cast(id, season.zip(episode)));
    let mut all = main;
    for g in guests {
        if !all.iter().any(|m| m.actor == g.actor) {
            all.push(g);
        }
    }
    all
}

async fn main_cast(id: i64) -> Vec<Member> {
    get(&format!("https://api.tvmaze.com/shows/{id}/cast")).await.and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|c| from_tvmaze(c, false)).collect()
}

async fn guest_cast(id: i64, episode: Option<(u32, u32)>) -> Vec<Member> {
    let Some((s, e)) = episode else { return vec![] };
    let Some(found) = get(&format!("https://api.tvmaze.com/shows/{id}/episodebynumber?season={s}&number={e}")).await else { return vec![] };
    let Some(eid) = found["id"].as_i64() else { return vec![] };
    get(&format!("https://api.tvmaze.com/episodes/{eid}/guestcast")).await.and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|c| from_tvmaze(c, true)).collect()
}

fn sparql(query: &str) -> String {
    format!("https://query.wikidata.org/sparql?format=json&query={}", crate::companion::encode(query))
}

fn clean_imdb(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

fn is_qid(text: &str) -> bool {
    text.starts_with('Q') && text.len() > 1 && text[1..].chars().all(|c| c.is_ascii_digit())
}

async fn movie_cast(imdb: &str, billing: &[String], dubbed: bool) -> Vec<Member> {
    let query = format!(
        "SELECT ?actor ?actorLabel ?roleLabel ?image WHERE {{ ?film wdt:P345 \"{}\" . {{ ?film p:P161 ?statement . ?statement ps:P161 ?actor . }} UNION {{ ?film p:P725 ?statement . ?statement ps:P725 ?actor . }} OPTIONAL {{ ?statement pq:P453 ?role . }} OPTIONAL {{ ?actor wdt:P18 ?image . }} SERVICE wikibase:label {{ bd:serviceParam wikibase:language \"{}\". }} }}",
        clean_imdb(imdb),
        if dubbed { "pt-br,pt,mul,en" } else { "en,mul,pt" }
    );
    let Some(data) = get(&sparql(&query)).await else { return vec![] };
    let mut by_actor: Vec<Member> = Vec::new();
    for row in data["results"]["bindings"].as_array().into_iter().flatten() {
        let Some(actor) = row["actorLabel"]["value"].as_str().filter(|a| !is_qid(a)) else { continue };
        let role = row["roleLabel"]["value"].as_str().filter(|r| !is_qid(r)).map(str::to_owned);
        let image = https(row["image"]["value"].as_str()).map(|u| format!("{u}?width=240"));
        match by_actor.iter_mut().find(|m| m.actor == actor) {
            Some(m) => {
                m.character = m.character.take().or(role);
                m.photo = m.photo.take().or(image);
            }
            None => by_actor.push(Member { actor: actor.to_owned(), character: role, photo: image, guest: false, dubber: None }),
        }
    }
    let rank = |m: &Member| billing.iter().position(|b| *b == m.actor).unwrap_or(billing.len());
    by_actor.sort_by_key(rank);
    by_actor
}

/// The cast of a title (cached for a week). `video` is "tt…:season:episode" for episodes.
pub async fn cast(kind: &str, imdb: &str, video: Option<&str>, billing: &[String], dubbed: bool) -> Vec<Member> {
    if !imdb.starts_with("tt") {
        return vec![];
    }
    let parts: Vec<&str> = video.unwrap_or("").split(':').collect();
    let (season, episode) = if kind == "series" && parts.len() == 3 { (parts[1].parse().ok(), parts[2].parse().ok()) } else { (None, None) };
    let key = if kind == "series" {
        format!("{imdb}:{}:{}", season.map(|s: u32| s.to_string()).unwrap_or_default(), episode.map(|e: u32| e.to_string()).unwrap_or_default())
    } else {
        format!("{imdb}:{}", if dubbed { "pt" } else { "en" })
    };
    let mut cache: BTreeMap<String, Cached> = crate::store::load("xray-cast-v3");
    if let Some(c) = cache.get(&key).filter(|c| crate::store::now() - c.at < CACHE_DAYS * 86400) {
        return c.cast.clone();
    }
    let mut list = if kind == "series" { series_cast(imdb, season, episode).await } else { vec![] };
    if list.is_empty() {
        if let Some(base) = crate::companion::url() {
            let body = json!({"imdbId": imdb, "billing": billing.iter().take(12).collect::<Vec<_>>(), "dubbed": dubbed});
            if let Some(data) = crate::companion::post_json(&format!("{base}/xray/cast"), &body, 10).await {
                list = serde_json::from_value(data).unwrap_or_default();
            }
        }
    }
    if list.is_empty() && kind != "series" {
        list = movie_cast(imdb, billing, dubbed).await;
    }
    list.truncate(MAX_CAST);
    if !list.is_empty() {
        cache.retain(|_, c| crate::store::now() - c.at < CACHE_DAYS * 86400);
        cache.insert(key, Cached { at: crate::store::now(), cast: list.clone() });
        crate::store::save("xray-cast-v3", &cache);
    }
    list
}

/// Indexes into `cast` of the faces in the frame at `time_ms`, left to right.
pub async fn faces(media: &str, time_ms: u64, cast: &[Member]) -> Option<Vec<usize>> {
    let base = crate::companion::url()?;
    let body = json!({
        "url": media,
        "time": time_ms,
        "cast": cast.iter().map(|m| json!({"actor": m.actor, "photo": m.photo})).collect::<Vec<_>>(),
    });
    let answer = crate::companion::post_json(&format!("{base}/xray/faces"), &body, 40).await?;
    let mut found: Vec<(f64, usize)> = answer["faces"]
        .as_array()?
        .iter()
        .filter_map(|f| Some((f["box"][0].as_f64()?, f["actor"].as_u64()? as usize)))
        .filter(|(_, i)| *i < cast.len())
        .collect();
    found.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<usize> = Vec::new();
    for (_, i) in found {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out.truncate(6);
    Some(out)
}

pub fn is_animation(genres: &[String]) -> bool {
    genres.iter().any(|g| {
        let g = g.to_lowercase();
        g == "animation" || g == "animação" || g == "animacao"
    })
}

// ---- Brazilian dub (Dublagem Wiki) ----

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Role {
    pub character: String,
    pub original: Option<String>,
    pub dubber: String,
}

/// Splits at `separator` outside [[…]] and {{…}}.
fn split_top(text: &str, separator: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let (mut depth, mut start, mut i) = (0usize, 0usize, 0usize);
    let bytes = text.as_bytes();
    while i < bytes.len() {
        let pair = &text.get(i..i + 2).unwrap_or("");
        if *pair == "[[" || *pair == "{{" {
            depth += 1;
            i += 2;
            continue;
        }
        if (*pair == "]]" || *pair == "}}") && depth > 0 {
            depth -= 1;
            i += 2;
            continue;
        }
        if depth == 0 && text[i..].starts_with(separator) {
            parts.push(text[start..i].to_owned());
            i += separator.len();
            start = i;
            continue;
        }
        i += text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    parts.push(text[start..].to_owned());
    parts
}

fn split_cell(cell: &str) -> (usize, String) {
    let parts = split_top(cell, "|");
    if parts.len() > 1 && parts[0].contains('=') && !parts[0].contains("[[") && !parts[0].contains("{{") {
        let span = regex::Regex::new(r#"(?i)rowspan\s*=\s*"?(\d+)"#).ok().and_then(|r| r.captures(&parts[0]).and_then(|c| c[1].parse().ok())).unwrap_or(1usize);
        return (span.max(1), parts[1..].join("|"));
    }
    (1, cell.to_owned())
}

pub fn plain_text(markup: &str) -> String {
    let steps: [(&str, &str); 12] = [
        (r"(?i)<ref[^>]*/>", ""),
        (r"(?is)<ref[^>]*>.*?</ref>", ""),
        (r"(?i)<br\s*/?>", " / "),
        (r"(?i)\[\[(?:Arquivo|File|Imagem|Image):[^\]]*\]\]", ""),
        (r"\[\[([^\]|]*)\|([^\]]*)\]\]", "$2"),
        (r"\[\[([^\]]*)\]\]", "$1"),
        (r"(?i)\{\{\s*w\s*\|([^}|]*)(?:\|[^}]*)?\}\}", "$1"),
        (r"\{\{[^}]*\}\}", ""),
        (r"<[^>]+>", ""),
        (r"'''?", ""),
        (r"&nbsp;", " "),
        (r"\s+", " "),
    ];
    let mut text = markup.to_owned();
    for (pattern, with) in steps {
        if let Ok(re) = regex::Regex::new(pattern) {
            text = re.replace_all(&text, with).into_owned();
        }
    }
    text.trim_matches(|c: char| c.is_whitespace() || c == '/').trim().to_owned()
}

fn empty(text: &str) -> bool {
    matches!(text.to_lowercase().as_str(), "" | "-" | "—" | "–" | "?" | "n/a" | "desconhecido")
}

pub fn parse_dubbing_table(wikitext: &str) -> Vec<Role> {
    let start = regex::Regex::new(r"(?m)^\{\|").unwrap();
    let end = regex::Regex::new(r"(?m)^\|\}").unwrap();
    for table in start.split(wikitext).skip(1) {
        let table = end.split(table).next().unwrap_or("");
        let mut header: Vec<String> = Vec::new();
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut current: Option<Vec<(usize, String)>> = None;
        let mut pending: Vec<Option<(String, usize)>> = Vec::new();
        let mut flush = |current: &mut Option<Vec<(usize, String)>>, rows: &mut Vec<Vec<String>>| {
            let Some(cells) = current.take() else { return };
            let mut row = Vec::new();
            let mut column = 0;
            let fill = |row: &mut Vec<String>, column: &mut usize, pending: &mut Vec<Option<(String, usize)>>| {
                while let Some(Some((text, remaining))) = pending.get_mut(*column) {
                    if *remaining == 0 {
                        break;
                    }
                    row.push(text.clone());
                    *remaining -= 1;
                    *column += 1;
                }
            };
            for (span, text) in &cells {
                fill(&mut row, &mut column, &mut pending);
                row.push(text.clone());
                if pending.len() <= column {
                    pending.resize(column + 1, None);
                }
                pending[column] = (*span > 1).then(|| (text.clone(), span - 1));
                column += 1;
            }
            fill(&mut row, &mut column, &mut pending);
            if !cells.is_empty() {
                rows.push(row);
            }
        };
        for raw in table.lines() {
            let line = raw.trim();
            if line.starts_with("|-") {
                flush(&mut current, &mut rows);
                current = Some(Vec::new());
            } else if let Some(rest) = line.strip_prefix('!') {
                header.extend(split_top(rest, "!!").iter().map(|c| plain_text(&split_cell(c).1)));
            } else if line.starts_with('|') && !line.starts_with("|+") {
                current.get_or_insert_with(Vec::new).extend(split_top(&line[1..], "||").iter().map(|c| split_cell(c)));
            } else if let Some(cells) = current.as_mut().filter(|c| !c.is_empty() && !line.is_empty()) {
                if let Some(last) = cells.last_mut() {
                    last.1.push(' ');
                    last.1.push_str(line);
                }
            }
        }
        flush(&mut current, &mut rows);
        let find = |pattern: &str| header.iter().position(|h| h.to_lowercase().contains(pattern));
        let (Some(character), Some(dubber)) = (find("personage"), find("dublad")) else { continue };
        let original = find("origina");
        let mut roles: Vec<Role> = Vec::new();
        for row in &rows {
            let c = plain_text(row.get(character).map(String::as_str).unwrap_or(""));
            let d = plain_text(row.get(dubber).map(String::as_str).unwrap_or(""));
            let o = original.map(|i| plain_text(row.get(i).map(String::as_str).unwrap_or(""))).filter(|o| !empty(o));
            if empty(&c) || empty(&d) || roles.iter().any(|r| r.character == c && r.dubber == d) {
                continue;
            }
            roles.push(Role { character: c, original: o, dubber: d });
        }
        if !roles.is_empty() {
            return roles;
        }
    }
    vec![]
}

fn norm(name: &str) -> String {
    let folded: String = name
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'Á' | 'À' | 'Â' | 'Ã' => 'a',
            'é' | 'è' | 'ê' | 'É' | 'Ê' => 'e',
            'í' | 'ì' | 'î' | 'Í' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ô' | 'Õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' => 'u',
            'ç' | 'Ç' => 'c',
            other => other,
        })
        .collect::<String>()
        .to_lowercase();
    folded.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn same_name(a: &str, b: &str) -> bool {
    let a = norm(a);
    !a.is_empty() && a == norm(b)
}

/// The cast with the dub's voices; dub roles nobody matched come after.
pub fn with_dubbing(cast: Vec<Member>, roles: &[Role]) -> Vec<Member> {
    let mut used = vec![false; roles.len()];
    let mut out: Vec<Member> = cast
        .into_iter()
        .map(|mut m| {
            if let Some(i) = roles.iter().enumerate().position(|(j, r)| !used[j] && r.original.as_deref().is_some_and(|o| same_name(o, &m.actor))) {
                used[i] = true;
                m.character = Some(roles[i].character.clone());
                m.dubber = Some(roles[i].dubber.clone());
            }
            m
        })
        .collect();
    for (_, r) in roles.iter().enumerate().filter(|(i, _)| !used[*i]) {
        out.push(Member {
            actor: r.original.clone().unwrap_or_else(|| r.dubber.clone()),
            character: Some(r.character.clone()),
            photo: None,
            guest: false,
            dubber: r.original.as_ref().map(|_| r.dubber.clone()),
        });
    }
    out
}

async fn portuguese_name(imdb: &str) -> Option<String> {
    let query = format!("SELECT ?label WHERE {{ ?item wdt:P345 \"{}\" . ?item rdfs:label ?label . FILTER(LANG(?label) = \"pt-br\" || LANG(?label) = \"pt\") }}", clean_imdb(imdb));
    let data = get(&sparql(&query)).await?;
    let labels = data["results"]["bindings"].as_array()?.clone();
    let brazilian = labels.iter().find(|r| r["label"]["xml:lang"] == "pt-br");
    brazilian.or(labels.first()).and_then(|r| r["label"]["value"].as_str()).map(str::to_owned)
}

async fn page_roles(page: &str) -> Vec<Role> {
    let url = format!("{WIKI_API}?action=parse&page={}&prop=wikitext&redirects=1&format=json", crate::companion::encode(page));
    get(&url).await.map(|d| parse_dubbing_table(d["parse"]["wikitext"]["*"].as_str().unwrap_or(""))).unwrap_or_default()
}

async fn search_titles(name: &str) -> Vec<String> {
    let url = format!("{WIKI_API}?action=query&list=search&srsearch={}&srlimit=5&format=json", crate::companion::encode(name));
    get(&url).await.and_then(|d| d["query"]["search"].as_array().cloned()).unwrap_or_default().iter().filter_map(|r| r["title"].as_str().map(str::to_owned)).collect()
}

/// The Brazilian dub's roles of a title (cached for a week).
pub async fn dubbing(imdb: &str, name: &str, kind: &str) -> Vec<Role> {
    #[derive(Default, Serialize, Deserialize)]
    struct Entry {
        at: u64,
        roles: Vec<Role>,
    }
    let mut cache: BTreeMap<String, Entry> = crate::store::load("xray-dub");
    if let Some(e) = cache.get(imdb).filter(|e| crate::store::now() - e.at < CACHE_DAYS * 86400) {
        return e.roles.clone();
    }
    let mut names: Vec<String> = Vec::new();
    if let Some(pt) = portuguese_name(imdb).await {
        names.push(pt);
    }
    if !name.is_empty() && !names.contains(&name.to_owned()) {
        names.push(name.to_owned());
    }
    let label = if kind == "series" { "série" } else { "filme" };
    let mut roles = vec![];
    'search: {
        for n in &names {
            for page in [n.clone(), format!("{n} ({label})")] {
                roles = page_roles(&page).await;
                if !roles.is_empty() {
                    break 'search;
                }
            }
        }
        let paren = regex::Regex::new(r"\s*\([^)]*\)$").unwrap();
        for n in &names {
            for title in search_titles(n).await.into_iter().filter(|t| same_name(&paren.replace(t, ""), n)) {
                roles = page_roles(&title).await;
                if !roles.is_empty() {
                    break 'search;
                }
            }
        }
    }
    cache.insert(imdb.to_owned(), Entry { at: crate::store::now(), roles: roles.clone() });
    crate::store::save("xray-dub", &cache);
    roles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dubbing_table() {
        let text = "{| class=\"wikitable\"\n! Personagem !! Dublador !! Original\n|-\n| [[Woody]] || [[Marco Ribeiro]] || Tom Hanks\n|-\n| Buzz || Guilherme Briggs<ref>x</ref> || Tim Allen\n|}";
        let roles = parse_dubbing_table(text);
        assert_eq!(roles.len(), 2);
        assert_eq!(roles[0], Role { character: "Woody".into(), original: Some("Tom Hanks".into()), dubber: "Marco Ribeiro".into() });
        assert_eq!(roles[1].dubber, "Guilherme Briggs");
    }

    #[test]
    fn rowspan_fills_the_next_row() {
        let text = "{|\n! Personagem !! Dublador\n|-\n| rowspan=\"2\" | Ana || Maria\n|-\n| Joana\n|}";
        let roles = parse_dubbing_table(text);
        assert_eq!(roles.len(), 2);
        assert_eq!(roles[1].character, "Ana");
        assert_eq!(roles[1].dubber, "Joana");
    }

    #[test]
    fn names_compare_without_accents() {
        assert!(same_name("José Ávila", "jose avila"));
        let cast = vec![Member { actor: "Tom Hanks".into(), ..Default::default() }];
        let roles = vec![Role { character: "Woody".into(), original: Some("Tom Hanks".into()), dubber: "Marco Ribeiro".into() }];
        let out = with_dubbing(cast, &roles);
        assert_eq!(out[0].dubber.as_deref(), Some("Marco Ribeiro"));
    }
}
