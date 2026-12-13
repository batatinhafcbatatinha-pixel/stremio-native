//! Live TV: the channel catalogs (type "tv") of the installed addons, one row
//! each, with what is on air from the addon's guide. A click tunes in to the
//! channel's first playable source; CH+/CH− move along its row. The fork's
//! live TV addon (port 7862 on the PC running it) is offered once.

use crate::screens::app;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const ADDON_ID: &str = "community.livetv.official";
const ADDON_PORT: u16 = 7862;
const NO_SCHEDULE: &str = "Sem programação";

#[derive(Clone, Debug)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub poster: String,
}

#[derive(Default)]
struct Live {
    rows: Vec<(String, String, Vec<Channel>)>, // (addon base, title, channels)
    loaded: Option<Instant>,
    on_air: HashMap<String, String>,
    lineup: Vec<Channel>,
    lineup_base: String,
    current: Option<usize>,
}

thread_local! {
    static L: RefCell<Live> = RefCell::new(Live::default());
}

fn l<T>(f: impl FnOnce(&mut Live) -> T) -> T {
    L.with(|s| f(&mut s.borrow_mut()))
}

/// The programme on air now in a channel's guide (videos with startTime/endTime).
pub fn programme_at(videos: &[Value], now_ms: i64) -> Option<(String, i64)> {
    let parse = |v: &Value| v.as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|d| d.timestamp_millis());
    videos.iter().find_map(|v| {
        let (start, end) = (parse(&v["startTime"])?, parse(&v["endTime"])?);
        if start <= now_ms && now_ms < end {
            let title = v["title"].as_str().or(v["name"].as_str()).unwrap_or("");
            if title.is_empty() || title == NO_SCHEDULE {
                return None;
            }
            return Some((title.to_owned(), (end - now_ms + 59_999) / 60_000));
        }
        None
    })
}

/// Opens the page: the rows load (kept 5 minutes) and the live addon is offered.
pub fn open() {
    offer_addon();
    let fresh = l(|s| s.loaded.is_some_and(|t| t.elapsed() < Duration::from_secs(300)));
    if fresh {
        show();
        return;
    }
    let catalogs = crate::backend::tv_catalogs();
    if catalogs.is_empty() {
        l(|s| s.rows.clear());
        if let Some(app) = app() {
            app.set_live_status(crate::i18n::tr("Nenhum addon de canais instalado. Instale um addon com catálogo de TV (tipo \"tv\") em Addons.").into());
            app.set_live_rows(slint::ModelRc::new(slint::VecModel::from(vec![])));
        }
        return;
    }
    if let Some(app) = app() {
        app.set_live_status(crate::i18n::tr("Carregando canais…").into());
    }
    crate::runtime().spawn(async move {
        let requests = catalogs.iter().map(|(base, addon, id, name)| {
            let url = format!("{base}/catalog/tv/{}.json", crate::companion::encode(id));
            let title = if name.contains(addon.as_str()) || addon.is_empty() { name.clone() } else { format!("{name} · {addon}") };
            let base = base.clone();
            async move {
                let metas = crate::companion::get_json(&url, 15).await.and_then(|v| v["metas"].as_array().cloned()).unwrap_or_default();
                let channels: Vec<Channel> = metas
                    .iter()
                    .filter_map(|m| Some(Channel { id: m["id"].as_str()?.to_owned(), name: m["name"].as_str().unwrap_or("").to_owned(), poster: m["poster"].as_str().or(m["logo"].as_str()).unwrap_or("").to_owned() }))
                    .collect();
                (base, title, channels)
            }
        });
        let rows: Vec<(String, String, Vec<Channel>)> = futures::future::join_all(requests).await.into_iter().filter(|(_, _, c)| !c.is_empty()).collect();
        // What is on air, for the first channels of each row.
        let guide_requests = rows.iter().flat_map(|(base, _, channels)| channels.iter().take(15).map(move |c| (base.clone(), c.id.clone())));
        let now = chrono::Utc::now().timestamp_millis();
        let on_air: HashMap<String, String> = futures::future::join_all(guide_requests.map(|(base, id)| async move {
            let url = format!("{base}/meta/tv/{}.json", crate::companion::encode(&id));
            let videos = crate::companion::get_json(&url, 10).await.and_then(|v| v["meta"]["videos"].as_array().cloned()).unwrap_or_default();
            (id, programme_at(&videos, now))
        }))
        .await
        .into_iter()
        .filter_map(|(id, p)| p.map(|(title, left)| (id, format!("{title} · {left} min"))))
        .collect();
        let rows_empty = rows.is_empty();
        let _ = slint::invoke_from_event_loop(move || {
            l(|s| {
                s.rows = rows;
                s.on_air = on_air;
                // Nothing answered: try again the next time the page opens.
                s.loaded = if rows_empty { None } else { Some(Instant::now()) };
            });
            show();
        });
    });
}

fn show() {
    let Some(app) = app() else { return };
    let (rows, on_air) = l(|s| (s.rows.clone(), s.on_air.clone()));
    app.set_live_status(if rows.is_empty() { crate::i18n::tr("Os addons de canais não responderam.") } else { String::new() }.into());
    let rows: Vec<crate::Row> = rows
        .iter()
        .map(|(_, title, channels)| {
            let items: Vec<crate::Item> = channels
                .iter()
                .map(|c| crate::screens::plain_item(&c.id, "tv", &c.name, &c.poster, on_air.get(&c.id).map(String::as_str).unwrap_or("")))
                .collect();
            crate::Row { title: title.as_str().into(), items: slint::ModelRc::new(slint::VecModel::from(items)), loading: false, failed: false }
        })
        .collect();
    app.set_live_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
}

/// Tunes in to a channel from the page.
pub fn tune(id: &str) {
    let found = l(|s| s.rows.iter().find_map(|(base, _, channels)| channels.iter().position(|c| c.id == id).map(|i| (base.clone(), channels.clone(), i))));
    let Some((base, channels, index)) = found else { return };
    l(|s| {
        s.lineup = channels;
        s.lineup_base = base;
        s.current = Some(index);
    });
    play_current();
}

/// CH+ / CH−.
pub fn step(by: i32) {
    let has = l(|s| {
        let n = s.lineup.len() as i32;
        match (s.current, n > 1) {
            (Some(i), true) => {
                s.current = Some(((i as i32 + by + n) % n) as usize);
                true
            }
            _ => false,
        }
    });
    if has {
        play_current();
    }
}

fn play_current() {
    let Some((base, channel)) = l(|s| s.current.and_then(|i| s.lineup.get(i).cloned()).map(|c| (s.lineup_base.clone(), c))) else { return };
    crate::screens::toast(&format!("{} {}", crate::i18n::tr("Sintonizando"), channel.name));
    crate::runtime().spawn(async move {
        let url = format!("{base}/stream/tv/{}.json", crate::companion::encode(&channel.id));
        let streams = crate::companion::get_json(&url, 15).await.and_then(|v| v["streams"].as_array().cloned()).unwrap_or_default();
        let guide = crate::companion::get_json(&format!("{base}/meta/tv/{}.json", crate::companion::encode(&channel.id)), 10).await.and_then(|v| v["meta"]["videos"].as_array().cloned()).unwrap_or_default();
        let on_air = programme_at(&guide, chrono::Utc::now().timestamp_millis()).map(|(t, left)| format!("{t} · {left} min")).unwrap_or_default();
        let playable = streams.iter().find_map(|s| {
            if let Some(url) = s["url"].as_str() {
                return Some(crate::player::Direct::Url(url.to_owned()));
            }
            let hash = s["infoHash"].as_str()?;
            Some(crate::player::Direct::Url(format!("magnet:?xt=urn:btih:{hash}")))
        });
        let _ = slint::invoke_from_event_loop(move || match playable {
            Some(crate::player::Direct::Url(url)) if url.starts_with("magnet:") => {
                if let Some(link) = crate::integrations::parse_link(&url) {
                    crate::screens::open_link(link);
                }
            }
            Some(what) => crate::player::play_live(what, channel.name.clone(), on_air),
            None => crate::screens::toast(&crate::i18n::tr("Este canal não tem uma fonte tocável agora.")),
        });
    });
}

pub fn in_channel_mode() -> bool {
    l(|s| s.current.is_some())
}

pub fn leave_channels() {
    l(|s| s.current = None);
}

/// The fork's live TV addon on this PC or the companion's PC, offered once.
fn offer_addon() {
    if crate::backend::addon_installed(ADDON_ID) {
        return;
    }
    let mut hosts = vec!["127.0.0.1".to_owned()];
    if let Some(host) = crate::companion::url().and_then(|u| url::Url::parse(&u).ok()).and_then(|u| u.host_str().map(str::to_owned)) {
        if !hosts.contains(&host) && host != "localhost" {
            hosts.push(host);
        }
    }
    let offered = crate::settings::get().live_tv_offered;
    crate::runtime().spawn(async move {
        for host in hosts {
            let url = format!("http://{host}:{ADDON_PORT}/manifest.json");
            if offered == url {
                continue;
            }
            let Some(manifest) = crate::companion::get_json(&url, 4).await else { continue };
            if manifest["id"] != ADDON_ID {
                continue;
            }
            let _ = slint::invoke_from_event_loop(move || {
                crate::settings::update(|s| s.live_tv_offered = url.clone());
                crate::screens::install_addon(&url);
                l(|s| s.loaded = None);
            });
            return;
        }
    });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn on_air() {
        let videos = vec![
            json!({"title": "Jornal", "startTime": "2026-12-13T10:00:00Z", "endTime": "2026-12-13T11:00:00Z"}),
            json!({"title": "Sem programação", "startTime": "2026-12-13T11:00:00Z", "endTime": "2026-12-13T12:00:00Z"}),
        ];
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-13T10:30:00Z").unwrap().timestamp_millis();
        assert_eq!(super::programme_at(&videos, at), Some(("Jornal".into(), 30)));
        let later = chrono::DateTime::parse_from_rfc3339("2026-12-13T11:30:00Z").unwrap().timestamp_millis();
        assert_eq!(super::programme_at(&videos, later), None);
    }
}
