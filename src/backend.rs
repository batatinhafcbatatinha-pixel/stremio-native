//! stremio-core, the same runtime the Android app uses (stremio-mobile/core):
//! actions in as JSON (as stremio-web sends them), views out as lean JSON, and
//! a few actions that need the model's own types (library, addons, discover).

use serde_json::{json, Value};
use std::path::PathBuf;
use stremio_core::models::common::Loadable;
use stremio_core::runtime::msg::{Action, ActionCatalogWithFilters, ActionCtx, ActionLoad, ActionMetaDetails};
use stremio_mobile::app::{env, model::AppModelField, runtime};

pub use stremio_mobile::app::runtime::{play, play_next};

/// Starts the runtime; `on_event` gets `{"name":"NewState","args":[fields]}` and core events.
pub fn start(data_dir: PathBuf, on_event: impl Fn(String) + Send + Sync + 'static) -> Result<(), String> {
    env::set_disabled_addons(&crate::settings::get().disabled_addons);
    runtime::set_listener(on_event);
    runtime::init(data_dir)
}

pub fn dispatch(action: Value, field: Option<&str>) {
    let request = json!({ "action": action, "field": field });
    if let Err(e) = runtime::dispatch(&request.to_string()) {
        crate::settings::log(format!("[core] dispatch: {e}"));
    }
}

/// The JSON view of a model ("board", "search", "meta_details", "player", "ctx", ...).
pub fn view(field: &str) -> Value {
    runtime::state(field).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

fn path(resource: &str, kind: &str, id: &str) -> Value {
    json!({ "resource": resource, "type": kind, "id": id, "extra": [] })
}

/// The shared mobile view strips artwork and descriptions from previews.
/// Keep the first complete preview in the desktop board cache for the banner.
pub fn home_board() -> Value {
    let mut board = view("board");
    let _ = runtime::with_model(|model| {
        for page in model.board.catalogs.iter().flatten() {
            let Some(Loadable::Ready(items)) = &page.content else { continue };
            let Some(hero) = items.iter().find(|m| m.background.is_some() && m.description.as_deref().is_some_and(|d| !d.is_empty())) else { continue };
            for row in board["catalogs"].as_array_mut().into_iter().flatten() {
                let previews = row["items"].as_array_mut().into_iter().flatten();
                if let Some(item) = previews.into_iter().find(|i| i["id"] == hero.id && i["type"] == hero.r#type) {
                    item["background"] = json!(hero.background);
                    item["logo"] = json!(hero.logo);
                    item["description"] = json!(hero.description);
                    item["releaseInfo"] = json!(hero.release_info);
                    item["imdbRating"] = json!(hero.links.iter().find(|l| l.category == "imdb").map(|l| &l.name));
                    item["genres"] = json!(hero.links.iter().filter(|l| l.category.eq_ignore_ascii_case("genres")).map(|l| &l.name).collect::<Vec<_>>());
                    return;
                }
            }
        }
    });
    board
}

pub fn load_board() {
    dispatch(json!({"action": "Load", "args": {"model": "CatalogsWithExtra", "args": {"type": null, "extra": []}}}), Some("board"));
}

/// The board and search load rows only when asked (as they come into view).
pub fn load_range(field: &str, start: usize, end: usize) {
    dispatch(json!({"action": "CatalogsWithExtra", "args": {"action": "LoadRange", "args": {"start": start, "end": end}}}), Some(field));
}

pub fn search(query: &str) {
    dispatch(json!({"action": "Load", "args": {"model": "CatalogsWithExtra", "args": {"type": null, "extra": [["search", query]]}}}), Some("search"));
}

/// Details of `kind`/`id`; with `video` its streams load too (a film: its own id).
pub fn load_meta(kind: &str, id: &str, video: Option<&str>) {
    dispatch(
        json!({"action": "Load", "args": {"model": "MetaDetails", "args": {
            "metaPath": path("meta", kind, id),
            "streamPath": video.map(|v| path("stream", kind, v)),
            "guessStream": false,
        }}}),
        Some("meta_details"),
    );
}

pub fn load_library() {
    dispatch(json!({"action": "Load", "args": {"model": "LibraryWithFilters", "args": {"request": {"type": null, "sort": "lastwatched", "page": 1}}}}), Some("library"));
}

pub fn login(email: &str, password: &str) {
    dispatch(json!({"action": "Ctx", "args": {"action": "Authenticate", "args": {"type": "Login", "email": email, "password": password, "facebook": false}}}), None);
}

pub fn logout() {
    dispatch(json!({"action": "Ctx", "args": {"action": "Logout"}}), None);
}

/// Changes some of the profile's settings (the core takes the whole object).
pub fn update_settings(changes: Value) {
    let mut settings = view("ctx").get("settingsAll").cloned().unwrap_or(Value::Null);
    if let (Some(all), Some(changes)) = (settings.as_object_mut(), changes.as_object()) {
        for (k, v) in changes {
            all.insert(k.clone(), v.clone());
        }
        dispatch(json!({"action": "Ctx", "args": {"action": "UpdateSettings", "args": settings}}), None);
    }
}

pub fn time_changed(time_ms: u64, duration_ms: u64) {
    dispatch(json!({"action": "Player", "args": {"action": "TimeChanged", "args": {"time": time_ms, "duration": duration_ms, "device": "desktop"}}}), Some("player"));
}

pub fn paused_changed(paused: bool) {
    dispatch(json!({"action": "Player", "args": {"action": "PausedChanged", "args": {"paused": paused}}}), Some("player"));
}

pub fn ended() {
    dispatch(json!({"action": "Player", "args": {"action": "Ended"}}), Some("player"));
}

pub fn unload_player() {
    dispatch(json!({"action": "Unload"}), Some("player"));
}

/// Save the original preview so the library retains its artwork and metadata.
pub fn save_suggestion(id: &str, kind: &str) -> bool {
    let preview = runtime::with_model(|model| {
        model.board.catalogs.iter().flatten().find_map(|page| match &page.content {
            Some(Loadable::Ready(items)) => items.iter().find(|m| m.id == id && m.r#type == kind).cloned(),
            _ => None,
        })
    });
    let Ok(Some(preview)) = preview else { return false };
    runtime::dispatch_action(None, Action::Ctx(ActionCtx::AddToLibrary(preview))).is_ok()
}

/// Adds or removes the details page's title from the library.
pub fn toggle_library() {
    let action = runtime::with_model(|model| {
        let details = &model.meta_details;
        if let Some(item) = details.library_item.as_ref().filter(|i| !i.removed && !i.temp) {
            return Some(ActionCtx::RemoveFromLibrary(item.id.clone()));
        }
        details.meta_items.iter().find_map(|m| match &m.content {
            Some(Loadable::Ready(meta)) => Some(ActionCtx::AddToLibrary(meta.preview.clone())),
            _ => None,
        })
    });
    if let Ok(Some(action)) = action {
        let _ = runtime::dispatch_action(None, Action::Ctx(action));
    }
}

/// Marks a library item (continue watching row) as watched or not.
pub fn mark_watched(id: &str, watched: bool) {
    let _ = runtime::dispatch_action(None, Action::Ctx(ActionCtx::LibraryItemMarkAsWatched { id: id.to_owned(), is_watched: watched }));
}

/// Marks one episode of the open series as watched or not (synced to the account).
pub fn mark_video_watched(video_id: &str, watched: bool) {
    let video = runtime::with_model(|model| {
        model.meta_details.meta_items.iter().find_map(|item| match &item.content {
            Some(Loadable::Ready(meta)) => meta.videos.iter().find(|v| v.id == video_id).cloned(),
            _ => None,
        })
    });
    if let Ok(Some(video)) = video {
        let _ = runtime::dispatch_action(Some(AppModelField::MetaDetails), Action::MetaDetails(ActionMetaDetails::MarkVideoAsWatched(video, watched)));
    }
}

pub fn remove_from_library(id: &str) {
    let _ = runtime::dispatch_action(None, Action::Ctx(ActionCtx::RemoveFromLibrary(id.to_owned())));
}

pub fn uninstall_addon(transport_url: &str) {
    let descriptor = runtime::with_model(|model| {
        model.ctx.profile.addons.iter().find(|a| a.transport_url.as_str() == transport_url).cloned()
    });
    if let Ok(Some(descriptor)) = descriptor {
        let _ = runtime::dispatch_action(None, Action::Ctx(ActionCtx::UninstallAddon(descriptor)));
    }
}

/// Turns an addon off (it stays in the account, but nothing is asked of it) or on.
pub fn set_addon_disabled(transport_url: &str, disabled: bool) {
    crate::settings::update(|s| {
        s.disabled_addons.retain(|url| url != transport_url);
        if disabled {
            s.disabled_addons.push(transport_url.to_owned());
        }
    });
    env::set_disabled_addons(&crate::settings::get().disabled_addons);
    // Its rows leave the home, or come back.
    let _ = runtime::dispatch_action(Some(AppModelField::Board), Action::Unload);
    load_board();
}

/// Installs the addon whose manifest is at `url` (stremio:// links too).
pub async fn install_addon(url: &str) -> Result<String, String> {
    let url = url.trim().replacen("stremio://", "https://", 1);
    let manifest: Value = reqwest::get(&url).await.map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    let name = manifest.get("name").and_then(Value::as_str).unwrap_or("Addon").to_owned();
    let descriptor = serde_json::from_value(json!({"manifest": manifest, "transportUrl": url, "flags": {"official": false, "protected": false}}))
        .map_err(|e| format!("manifest: {e}"))?;
    runtime::dispatch_action(None, Action::Ctx(ActionCtx::InstallAddon(descriptor)))?;
    Ok(name)
}

/// Discover: the selected catalog's items and what can be picked (type, catalog, genre).
pub fn discover_view() -> Value {
    runtime::with_model(|model| {
        let d = &model.discover;
        let items: Vec<Value> = d
            .catalog
            .iter()
            .filter_map(|page| match &page.content {
                Some(Loadable::Ready(items)) => Some(items.iter().map(|i| {
                    let library = model.ctx.library.items.get(&i.id).filter(|l| !l.removed && !l.temp);
                    let rating = i.links.iter().find(|l| l.category.eq_ignore_ascii_case("imdb")).and_then(|l| l.name.trim().parse::<f64>().ok());
                    json!({
                        "id": i.id, "type": i.r#type, "name": i.name, "poster": i.poster.as_ref().map(|u| u.as_str()),
                        "releaseInfo": i.release_info, "runtime": i.runtime, "rating": rating,
                        "inLibrary": library.is_some(),
                        "watched": model.ctx.library.items.get(&i.id).map(|l| l.watched()).unwrap_or(false),
                    })
                })),
                _ => None,
            })
            .flatten()
            .collect();
        let loading = d.catalog.last().map(|p| matches!(p.content, Some(Loadable::Loading))).unwrap_or(false);
        json!({
            "types": d.selectable.types.iter().map(|t| json!({"label": t.r#type, "selected": t.selected})).collect::<Vec<_>>(),
            "catalogs": d.selectable.catalogs.iter().map(|c| json!({"label": c.catalog, "selected": c.selected})).collect::<Vec<_>>(),
            "genres": d.selectable.extra.iter().find(|e| e.name == "genre").map(|e| e.options.iter().map(|o| json!({
                "label": o.value.clone().unwrap_or_else(|| "Todos".into()), "selected": o.selected,
            })).collect::<Vec<_>>()).unwrap_or_default(),
            "items": items,
            "libraryEmpty": !model.ctx.library.items.values().any(|item| !item.removed && !item.temp),
            "loading": loading,
            "hasMore": d.selectable.next_page.is_some(),
        })
    })
    .unwrap_or(Value::Null)
}

pub fn load_discover() {
    let _ = runtime::dispatch_action(Some(AppModelField::Discover), Action::Load(ActionLoad::CatalogWithFilters(None)));
}

/// Picks entry `index` of "types", "catalogs" or "genres" in Discover.
pub fn discover_select(kind: &str, index: usize) {
    let request = runtime::with_model(|model| {
        let s = &model.discover.selectable;
        match kind {
            "types" => s.types.get(index).map(|t| t.request.clone()),
            "catalogs" => s.catalogs.get(index).map(|c| c.request.clone()),
            _ => s.extra.iter().find(|e| e.name == "genre").and_then(|e| e.options.get(index)).map(|o| o.request.clone()),
        }
    });
    if let Ok(Some(request)) = request {
        use stremio_core::models::catalog_with_filters::Selected;
        let _ = runtime::dispatch_action(Some(AppModelField::Discover), Action::Load(ActionLoad::CatalogWithFilters(Some(Selected { request }))));
    }
}

pub fn discover_next_page() {
    let _ = runtime::dispatch_action(Some(AppModelField::Discover), Action::CatalogWithFilters(ActionCatalogWithFilters::LoadNextPage));
}

/// What the player needs to play the details page's stream at (group, index)
/// without the Node server: a torrent's info hash, file and trackers.
pub struct TorrentSource {
    pub info_hash: String,
    pub file_idx: Option<u16>,
    pub trackers: Vec<String>,
    pub file_name: Option<String>,
}

pub fn torrent_at(group: usize, index: usize) -> Option<TorrentSource> {
    use stremio_core::types::resource::StreamSource;
    runtime::with_model(|model| {
        let (stream, _) = stremio_mobile::app::view::stream_at(model, group, index)?;
        match &stream.source {
            StreamSource::Torrent { info_hash, file_idx, announce, .. } => Some(TorrentSource {
                info_hash: hex(&info_hash),
                file_idx: file_idx.map(|i| i as u16),
                trackers: announce.iter().filter_map(|a| a.strip_prefix("tracker:").map(str::to_owned).or_else(|| (!a.starts_with("dht:")).then(|| a.clone()))).collect(),
                file_name: stream.behavior_hints.filename.clone(),
            }),
            _ => None,
        }
    })
    .ok()
    .flatten()
}

/// The torrent behind the stream the player has loaded (binge: the next episode).
pub fn player_torrent() -> Option<TorrentSource> {
    use stremio_core::types::resource::StreamSource;
    runtime::with_model(|model| {
        let stream = &model.player.selected.as_ref()?.stream;
        match &stream.source {
            StreamSource::Torrent { info_hash, file_idx, announce, .. } => Some(TorrentSource {
                info_hash: hex(&info_hash),
                file_idx: file_idx.map(|i| i as u16),
                trackers: announce.iter().filter_map(|a| a.strip_prefix("tracker:").map(str::to_owned)).collect(),
                file_name: stream.behavior_hints.filename.clone(),
            }),
            _ => None,
        }
    })
    .ok()
    .flatten()
}

fn hex(bytes: &[u8; 20]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Include the installed version, which the mobile view omits.
pub fn installed_addons() -> Value {
    let failing = env::failing_addons();
    runtime::with_model(|model| {
        let addons: Vec<Value> = model.ctx.profile.addons.iter().map(|a| json!({
            "name": a.manifest.name,
            "description": a.manifest.description,
            "logo": a.manifest.logo,
            "transportUrl": a.transport_url.as_str(),
            "version": a.manifest.version.to_string(),
            "protected": a.flags.protected,
            "disabled": env::is_addon_disabled(a.transport_url.as_str()),
            "failing": failing.iter().any(|url| url == a.transport_url.as_str()),
        })).collect();
        json!({ "addons": addons })
    }).unwrap_or(Value::Null)
}

/// Addons to install (the official collection and community), by type.
pub fn load_remote_addons() {
    let _ = runtime::dispatch_action(Some(AppModelField::RemoteAddons), Action::Load(ActionLoad::CatalogWithFilters(None)));
}

pub fn remote_addons_view() -> Value {
    runtime::with_model(|model| {
        let r = &model.remote_addons;
        let installed: Vec<&str> = model.ctx.profile.addons.iter().map(|a| a.transport_url.as_str()).collect();
        let items: Vec<Value> = r
            .catalog
            .iter()
            .filter_map(|page| match &page.content {
                Some(Loadable::Ready(items)) => Some(items.iter().map(|d| json!({
                    "logo": d.manifest.logo, "name": d.manifest.name, "description": d.manifest.description,
                    "url": d.transport_url.as_str(), "version": d.manifest.version.to_string(),
                    "installed": installed.contains(&d.transport_url.as_str()),
                }))),
                _ => None,
            })
            .flatten()
            .collect();
        json!({
            "loading": r.catalog.iter().any(|page| matches!(page.content, Some(Loadable::Loading))),
            "failed": r.catalog.iter().any(|page| matches!(page.content, Some(Loadable::Err(_)))),
            "types": r.selectable.types.iter().map(|t| json!({"label": t.r#type, "selected": t.selected})).collect::<Vec<_>>(),
            "items": items,
        })
    })
    .unwrap_or(Value::Null)
}

pub fn remote_addons_type(index: usize) {
    let request = runtime::with_model(|model| model.remote_addons.selectable.types.get(index).map(|t| t.request.clone()));
    if let Ok(Some(request)) = request {
        use stremio_core::models::catalog_with_filters::Selected;
        let _ = runtime::dispatch_action(Some(AppModelField::RemoteAddons), Action::Load(ActionLoad::CatalogWithFilters(Some(Selected { request }))));
    }
}

pub fn install_remote(url: &str) {
    let descriptor = runtime::with_model(|model| {
        model
            .remote_addons
            .catalog
            .iter()
            .filter_map(|page| match &page.content {
                Some(Loadable::Ready(items)) => Some(items.iter()),
                _ => None,
            })
            .flatten()
            .find(|addon| addon.transport_url.as_str() == url)
            .cloned()
    });
    if let Ok(Some(descriptor)) = descriptor {
        let _ = runtime::dispatch_action(None, Action::Ctx(ActionCtx::InstallAddon(descriptor)));
    }
}

/// Login on another device: a code and QR to open there.
pub fn load_link() {
    dispatch(json!({"action": "Load", "args": {"model": "Link"}}), Some("auth_link"));
}

pub fn read_link() {
    dispatch(json!({"action": "Link", "args": {"action": "ReadData"}}), Some("auth_link"));
}

pub fn login_with_token(token: &str) {
    dispatch(json!({"action": "Ctx", "args": {"action": "Authenticate", "args": {"type": "LoginWithToken", "token": token}}}), None);
}

/// Library items of one type ("" all), most recently watched first.
pub fn library_view(kind: &str) -> Value {
    runtime::with_model(|model| {
        let mut items: Vec<_> = model
            .ctx
            .library
            .items
            .values()
            .filter(|i| !i.removed && !i.temp && (kind.is_empty() || i.r#type == kind))
            .collect();
        items.sort_by(|a, b| b.state.last_watched.cmp(&a.state.last_watched).then(b.mtime.cmp(&a.mtime)));
        let mut types: Vec<String> = model.ctx.library.items.values().filter(|i| !i.removed && !i.temp).map(|i| i.r#type.clone()).collect();
        types.sort();
        types.dedup();
        json!({
            "types": types,
            "items": items.iter().map(|i| json!({
                "id": i.id, "type": i.r#type, "name": i.name,
                "poster": i.poster.as_ref().map(|u| u.as_str()),
                "progress": i.progress(), "videoId": i.state.video_id,
            })).collect::<Vec<_>>(),
        })
    })
    .unwrap_or(Value::Null)
}

/// Episodes already watched of the details page's series.
pub fn watched_videos() -> std::collections::HashSet<String> {
    runtime::with_model(|model| {
        let details = &model.meta_details;
        let meta = details.meta_items.iter().find_map(|m| match &m.content {
            Some(Loadable::Ready(meta)) => Some(meta),
            _ => None,
        });
        match (&details.watched, meta) {
            (Some(watched), Some(meta)) => meta.videos.iter().filter(|v| watched.get_video(&v.id)).map(|v| v.id.clone()).collect(),
            _ => Default::default(),
        }
    })
    .unwrap_or_default()
}

/// The runtime of the details page's title in ms ("120 min", "2h 10min"), for the bitrate.
pub fn runtime_ms(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    let number = |unit: &str| -> Option<u64> {
        let at = lower.find(unit)?;
        lower[..at].trim_end().rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
    };
    let hours = number("h").unwrap_or(0);
    let minutes = number("min").or_else(|| number("m")).unwrap_or(0);
    let total = hours * 60 + minutes;
    (total > 0).then_some(total * 60_000)
}

/// One library entry with what statistics and recommendations need.
#[derive(Clone, Debug, Default)]
pub struct LibEntry {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub poster: Option<String>,
    pub removed: bool,
    pub watched_ms: u64,
    pub finished: bool,
    /// Seconds since 1970 of the last watch (0 never).
    pub last_watched: i64,
}

/// Every library item (removed ones too: they were watched once).
pub fn library_entries() -> Vec<LibEntry> {
    runtime::with_model(|model| {
        model
            .ctx
            .library
            .items
            .values()
            .filter(|i| !i.temp || i.state.overall_time_watched > 0)
            .map(|i| LibEntry {
                id: i.id.clone(),
                kind: i.r#type.clone(),
                name: i.name.clone(),
                poster: i.poster.as_ref().map(|u| u.to_string()),
                removed: i.removed || i.temp,
                watched_ms: i.state.overall_time_watched,
                finished: i.state.times_watched > 0 || i.state.flagged_watched > 0,
                last_watched: i.state.last_watched.map(|t| t.timestamp()).unwrap_or(0),
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Channel catalogs of the installed addons: (addon base URL, addon name, catalog id, catalog name).
pub fn tv_catalogs() -> Vec<(String, String, String, String)> {
    runtime::with_model(|model| {
        model
            .ctx
            .profile
            .addons
            .iter()
            .filter(|addon| !env::is_addon_disabled(addon.transport_url.as_str()))
            .flat_map(|addon| {
                let base = addon.transport_url.as_str().trim_end_matches("/manifest.json").to_owned();
                addon
                    .manifest
                    .catalogs
                    .iter()
                    .filter(|c| c.r#type == "tv" && !c.has_required_extra())
                    .map(move |c| (base.clone(), addon.manifest.name.clone(), c.id.clone(), c.name.clone().unwrap_or_else(|| c.id.clone())))
                    .collect::<Vec<_>>()
            })
            .collect()
    })
    .unwrap_or_default()
}

pub fn addon_installed(id: &str) -> bool {
    runtime::with_model(|model| model.ctx.profile.addons.iter().any(|a| a.manifest.id == id)).unwrap_or(false)
}
