//! The screens: core views (JSON) into the interface's models, and what the
//! user does on them back into core actions. Runs on the interface thread.

use crate::streams::{self, Debrid, Sort, StreamInfo};
use crate::{backend, images, integrations, player, settings, Addon, App, Choice, Credit, Episode, Item, Row, Source};
use serde_json::Value;
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;

pub const HOME: i32 = 0;
pub const DISCOVER: i32 = 1;
pub const LIBRARY: i32 = 2;
pub const SEARCH: i32 = 3;
pub const ADDONS: i32 = 4;
pub const SETTINGS: i32 = 5;
pub const DETAILS: i32 = 6;
pub const LIVE: i32 = 7;
pub const STATS: i32 = 8;

pub const SORTS: [(Sort, &str, &str); 5] = [
    (Sort::Best, "best", "Melhor combinação"),
    (Sort::Addon, "addon", "Ordem dos addons"),
    (Sort::Quality, "quality", "Qualidade"),
    (Sort::Seeders, "seeders", "Seeders"),
    (Sort::Size, "size", "Menor tamanho"),
];

pub const ANIME4K: [(&str, &str); 7] = [
    ("off", "Desligado"),
    ("a", "Modo A (HQ)"),
    ("b", "Modo B (HQ)"),
    ("c", "Modo C (HQ)"),
    ("a-fast", "Modo A (rápido)"),
    ("b-fast", "Modo B (rápido)"),
    ("c-fast", "Modo C (rápido)"),
];

pub const SHARPNESS: [(&str, &str); 4] = [("off", "Desligada"), ("light", "Leve"), ("medium", "Média"), ("strong", "Forte")];
pub const DEBANDING: [(&str, &str); 3] = [("off", "Desligada"), ("normal", "Normal"), ("strong", "Forte")];

#[derive(Default)]
struct Detail {
    kind: String,
    id: String,
    title: String,
    season: Option<i64>,
    videos: Vec<Value>,
    runtime_ms: Option<u64>,
    /// Milliseconds left of the chosen video, from where it stopped.
    remaining: Option<u64>,
    images: [String; 3],
    genres: Vec<String>,
    cast: Vec<String>,
}

struct RawSource {
    external: bool,
    group: usize,
    index: usize,
    addon: String,
    name: String,
    description: String,
    info: StreamInfo,
    hash: Option<String>,
    /// The addon's number, when the info's was counted now.
    listed: Option<u32>,
    /// Too few seeders right now: not listed.
    hidden: bool,
}

#[derive(Default)]
struct Screens {
    images: HashMap<String, Image>,
    history: Vec<i32>,
    board_loaded: usize,
    search_loaded: usize,
    detail: Detail,
    sources: Vec<RawSource>,
    addon_names: Vec<String>,
    sort: usize,
    addon_filter: usize,
    library_kind: String,
    library_types: Vec<String>,
    discover_loaded: bool,
    remote_loaded: bool,
    channel_filter_pending: bool,
    link_code: String,
    qr_url: String,
    /// Sources as shown (group, index), kept while addons still answer.
    shown: Vec<(usize, usize)>,
    sources_loading: bool,
    /// Seeders each torrent has now, and the torrents already asked about.
    seeders: HashMap<String, u32>,
    seeders_asked: std::collections::HashSet<String>,
    /// The language each title was made in; None while unknown.
    originals: HashMap<String, Option<String>>,
    /// Sources that sent a debrid service's "not ready yet" clip this session.
    not_ready: std::collections::HashSet<String>,
    board_seen: bool,
    // The home as it was last time, shown until the addons answer again.
    board_cache: Option<std::collections::HashMap<String, Value>>,
    board_saved: bool,
    /// Discover filters: year, runtime, rating, state (indexes into FILTERS).
    filters: [usize; 4],
    /// The details page's extra rows were asked for this title.
    rows_for: String,
}

/// Discover's filters (the web and TV apps' choices).
pub const FILTERS: [(&str, &[(&str, &str)]); 4] = [
    ("year", &[("any", "Qualquer ano"), ("2020", "De 2020 em diante"), ("2010", "De 2010 em diante"), ("2000", "De 2000 em diante"), ("older", "Antes de 2000")]),
    ("runtime", &[("any", "Qualquer duração"), ("30", "Até 30 min"), ("60", "Até 1 h"), ("120", "Até 2 h")]),
    ("rating", &[("any", "Qualquer nota"), ("6", "IMDb 6+"), ("7", "IMDb 7+"), ("8", "IMDb 8+")]),
    ("state", &[("any", "Tudo"), ("unwatched", "Não assistidos"), ("inLibrary", "Na biblioteca"), ("notInLibrary", "Fora da biblioteca")]),
];

/// Does a Discover item pass the filters?
pub fn passes(item: &Value, filters: &[usize; 4]) -> bool {
    let year = item["releaseInfo"].as_str().and_then(|r| regex::Regex::new(r"\b(18|19|20)\d{2}\b").ok()?.find(r).and_then(|m| m.as_str().parse::<u32>().ok()));
    match FILTERS[0].1[filters[0].min(4)].0 {
        "any" => {}
        "older" => {
            if year.is_none_or(|y| y >= 2000) {
                return false;
            }
        }
        from => {
            let from: u32 = from.parse().unwrap_or(0);
            if year.is_none_or(|y| y < from) {
                return false;
            }
        }
    }
    if let Ok(max) = FILTERS[1].1[filters[1].min(3)].0.parse::<u64>() {
        match item["runtime"].as_str().and_then(backend::runtime_ms) {
            Some(ms) if ms / 60_000 <= max => {}
            _ => return false,
        }
    }
    if let Ok(min) = FILTERS[2].1[filters[2].min(3)].0.parse::<f64>() {
        if item["rating"].as_f64().is_none_or(|r| r < min) {
            return false;
        }
    }
    match FILTERS[3].1[filters[3].min(3)].0 {
        "unwatched" => !item["watched"].as_bool().unwrap_or(false),
        "inLibrary" => item["inLibrary"].as_bool().unwrap_or(false),
        "notInLibrary" => !item["inLibrary"].as_bool().unwrap_or(false),
        _ => true,
    }
}

thread_local! {
    static S: RefCell<Screens> = RefCell::new(Screens::default());
    static APP: RefCell<Option<slint::Weak<App>>> = const { RefCell::new(None) };
}

pub fn app() -> Option<App> {
    APP.with(|a| a.borrow().as_ref().and_then(|w| w.upgrade()))
}

fn s<T>(f: impl FnOnce(&mut Screens) -> T) -> T {
    S.with(|s| f(&mut s.borrow_mut()))
}

/// Addons sometimes send HTML entities ("O&apos;Dea").
fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    s.replace("&apos;", "'").replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => unescape(s),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

thread_local! {
    // Images asked for now load in this order (lower first): the title
    // page's, then posters (in the order they come into view).
    static PRIORITY: std::cell::Cell<u32> = const { std::cell::Cell::new(5) };
}

fn with_priority<T>(priority: u32, f: impl FnOnce() -> T) -> T {
    let before = PRIORITY.with(|p| p.replace(priority));
    let result = f();
    PRIORITY.with(|p| p.set(before));
    result
}

fn image(url: &str, height: u32) -> Image {
    if url.is_empty() {
        return Image::default();
    }
    if let Some(found) = s(|s| s.images.get(url).cloned()) {
        return found;
    }
    images::want(url, height, PRIORITY.with(|p| p.get()));
    Image::default()
}

pub fn toast(message: &str) {
    let Some(app) = app() else { return };
    app.set_toast(message.into());
    let message = message.to_owned();
    slint::Timer::single_shot(std::time::Duration::from_secs(4), move || {
        if let Some(app) = self::app() {
            if app.get_toast() == message.as_str() {
                app.set_toast("".into());
            }
        }
    });
}

pub fn init(app: &App) {
    APP.with(|a| *a.borrow_mut() = Some(app.as_weak()));
    let config = settings::get();
    let sort = SORTS.iter().position(|(_, key, _)| *key == config.sort).unwrap_or(0);
    s(|s| s.sort = sort);
    app.set_sort_names(model(SORTS.iter().map(|(_, _, name)| SharedString::from(crate::i18n::tr(name))).collect()));
    app.set_default_sort(sort as i32);
    app.set_anime4k_modes(model(ANIME4K.iter().map(|(_, name)| SharedString::from(crate::i18n::tr(name))).collect()));
    app.set_anime4k_index(ANIME4K.iter().position(|(k, _)| *k == config.anime4k).unwrap_or(0) as i32);
    let names = |list: &[(&str, &str)]| model(list.iter().map(|(_, name)| SharedString::from(crate::i18n::tr(name))).collect());
    let at = |list: &[(&str, &str)], key: &str| list.iter().position(|(k, _)| *k == key).unwrap_or(0) as i32;
    app.set_sharpness_levels(names(&SHARPNESS));
    app.set_sharpness_index(at(&SHARPNESS, &config.sharpness));
    app.set_debanding_levels(names(&DEBANDING));
    app.set_debanding_index(at(&DEBANDING, &config.debanding));
    app.set_own_shaders(config.own_shaders);
    app.set_hardware_decoding(config.hardware_decoding);
    app.set_discord(config.discord);
    app.set_scenes(config.scenes);
    app.set_sync_subtitles(config.sync_subtitles);
    app.set_find_intros(config.find_intros);
    app.set_check_updates(config.check_updates);
    app.set_subgen_url(config.subgen_url.into());
    app.set_version(env!("CARGO_PKG_VERSION").into());
    app.set_data_dir(settings::data_dir().display().to_string().into());
    load_filters(app);
    crate::extras::init(app);
    refresh_speed();
}

pub fn refresh_speed() {
    if let Some(app) = app() {
        let learnt = settings::get().speed_mbps;
        app.set_speed(if learnt > 0.0 { format!("{learnt:.0} Mbps") } else { crate::i18n::trf("ainda não medida (usando {} Mbps)", &[&format!("{:.0}", settings::DEFAULT_MBPS)]) }.into());
    }
}

// ---- Core events ----

pub fn on_core_event(json: &str) {
    let Ok(event) = serde_json::from_str::<Value>(json) else { return };
    match event.get("name").and_then(Value::as_str) {
        Some("NewState") => {
            for field in event.get("args").and_then(Value::as_array).into_iter().flatten() {
                match field.as_str().unwrap_or("") {
                    "board" => refresh_board(),
                    "search" => refresh_search(),
                    "continue_watching_preview" => refresh_continue(),
                    "meta_details" => refresh_details(),
                    "player" => player::on_player_state(),
                    "discover" => refresh_discover(),
                    "remote_addons" | "installed_addons" => refresh_addons(),
                    "auth_link" => refresh_link(),
                    "ctx" => {
                        crate::extras::account_changed();
                        refresh_account();
                        refresh_library();
                        refresh_addons();
                        refresh_continue();
                    }
                    "library" => refresh_library(),
                    _ => {}
                }
            }
        }
        Some("CoreEvent") => on_event(event.get("args").unwrap_or(&Value::Null)),
        _ => {}
    }
}

fn on_event(event: &Value) {
    let name = event.get("event").and_then(Value::as_str).unwrap_or("");
    let args = event.get("args").unwrap_or(&Value::Null);
    match name {
        "UserAuthenticated" => {
            toast(&crate::i18n::tr("Conectado à sua conta."));
            if let Some(app) = app() {
                app.set_login_error("".into());
            }
            backend::load_board();
        }
        "UserLoggedOut" => toast(&crate::i18n::tr("Você saiu da conta.")),
        "AddonInstalled" => toast(&crate::i18n::tr("Addon instalado.")),
        "AddonUninstalled" => toast(&crate::i18n::tr("Addon removido.")),
        "Error" => {
            let error = args.get("error").unwrap_or(&Value::Null);
            let message = error.get("message").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| error.to_string());
            let source = args.get("source").and_then(|s| s.get("event")).and_then(Value::as_str).unwrap_or("");
            crate::settings::log(format!("[core] {source}: {message}"));
            if source == "UserAuthenticated" || source.contains("Auth") || source.contains("Login") {
                if let Some(app) = app() {
                    app.set_login_error(message.clone().into());
                }
            }
            if !source.contains("Pull") && !source.contains("Sync") {
                toast(&message);
            }
        }
        _ => {}
    }
}

// ---- Navigation ----

pub fn navigate(page: i32) {
    let Some(app) = app() else { return };
    let current = app.get_page();
    if current != page {
        s(|s| s.history.push(current));
    }
    app.set_page(page);
    match page {
        HOME => {
            backend::load_board();
            crate::extras::refresh_picks(false);
        }
        DISCOVER => {
            if !s(|s| std::mem::replace(&mut s.discover_loaded, true)) {
                backend::load_discover();
            }
            refresh_discover();
        }
        LIBRARY => refresh_library(),
        ADDONS => {
            if !s(|s| std::mem::replace(&mut s.remote_loaded, true)) {
                backend::load_remote_addons();
            }
            refresh_addons();
        }
        SETTINGS => {
            refresh_account();
            crate::extras::refresh_settings();
        }
        LIVE => crate::live::open(),
        STATS => crate::extras::show_stats(),
        _ => {}
    }
}

pub fn back() {
    let Some(app) = app() else { return };
    let previous = s(|s| s.history.pop()).unwrap_or(HOME);
    app.set_page(previous);
}

pub fn search(query: &str) {
    let query = query.trim();
    if query.is_empty() {
        return;
    }
    if let Some(link) = integrations::parse_link(query) {
        if !matches!(link, integrations::Link::Search(_)) {
            open_link(link);
            return;
        }
    }
    s(|s| s.search_loaded = 0);
    if let Some(app) = app() {
        app.set_search_rows(model(vec![]));
    }
    backend::search(query);
    navigate(SEARCH);
}

pub fn open_link(link: integrations::Link) {
    use integrations::Link;
    match link {
        Link::Detail { kind, id, video } => open_details(&kind, &id, video.as_deref()),
        Link::Search(query) => {
            if let Some(app) = app() {
                app.set_query(query.clone().into());
            }
            search(&query);
        }
        Link::Addon(url) => install_addon(&url),
        Link::Magnet(magnet) => player::play_direct(player::Direct::Torrent(librqbit::AddTorrent::from_url(magnet)), "Torrent".into()),
        Link::TorrentFile(path) => match std::fs::read(&path) {
            Ok(bytes) => player::play_direct(
                player::Direct::Torrent(librqbit::AddTorrent::from_bytes(bytes)),
                path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            ),
            Err(e) => toast(&format!("Não foi possível ler o torrent: {e}")),
        },
        Link::Video(url) => {
            let title = url.rsplit(['/', '\\']).next().unwrap_or(&url).to_owned();
            player::play_direct(player::Direct::Url(url), title)
        }
    }
}

// ---- Images ----

pub fn images_arrived() {
    let ready = images::take_ready();
    if ready.is_empty() {
        return;
    }
    let Some(app) = app() else { return };
    let urls: Vec<String> = ready.iter().map(|(u, _)| u.clone()).collect();
    s(|s| {
        if s.images.len() > 900 {
            s.images.clear();
            // So that what is shown again is fetched again (from the disk cache).
            images::forget();
        }
        for (url, buffer) in ready {
            s.images.insert(url, Image::from_rgba8(buffer));
        }
    });
    let lookup = |url: &str| s(|s| s.images.get(url).cloned());
    let patch = |items: &ModelRc<Item>| {
        for i in 0..items.row_count() {
            if let Some(mut item) = items.row_data(i) {
                let mut changed = false;
                if urls.contains(&item.poster_url.to_string()) {
                    if let Some(img) = lookup(&item.poster_url) {
                        item.poster = img;
                        changed = true;
                    }
                }
                if urls.contains(&item.background_url.to_string()) {
                    if let Some(img) = lookup(&item.background_url) {
                        item.background = img;
                        changed = true;
                    }
                }
                if changed {
                    items.set_row_data(i, item);
                }
            }
        }
    };
    let [hero_background, hero_logo] = HERO.with(|h| h.borrow().clone());
    if urls.contains(&hero_background) {
        app.set_hero_background(lookup(&hero_background).unwrap_or_default());
    }
    if urls.contains(&hero_logo) {
        app.set_hero_logo(lookup(&hero_logo).unwrap_or_default());
    }
    for addons in [app.get_addons(), app.get_community_addons()] {
        for i in 0..addons.row_count() {
            if let Some(mut addon) = addons.row_data(i) {
                if urls.contains(&addon.logo_url.to_string()) {
                    if let Some(img) = lookup(&addon.logo_url) {
                        addon.logo = img;
                        addons.set_row_data(i, addon);
                    }
                }
            }
        }
    }
    for rows in [app.get_board(), app.get_search_rows()] {
        for r in 0..rows.row_count() {
            if let Some(row) = rows.row_data(r) {
                patch(&row.items);
            }
        }
    }
    for rows in [app.get_home_picks(), app.get_detail_rows(), app.get_live_rows(), app.get_stats_top()] {
        for r in 0..rows.row_count() {
            if let Some(row) = rows.row_data(r) {
                patch(&row.items);
            }
        }
    }
    let people = app.get_xray_people();
    for i in 0..people.row_count() {
        if let Some(mut person) = people.row_data(i) {
            if urls.contains(&person.photo_url.to_string()) {
                if let Some(img) = lookup(&person.photo_url) {
                    person.photo = img;
                    people.set_row_data(i, person);
                }
            }
        }
    }
    patch(&app.get_continue_watching());
    patch(&app.get_discover_items());
    patch(&app.get_library());
    patch(&app.get_suggestions());
    let [background, logo, poster] = s(|s| s.detail.images.clone());
    for url in &urls {
        if *url == background {
            app.set_detail_background(lookup(url).unwrap_or_default());
        }
        if *url == logo {
            app.set_detail_logo(lookup(url).unwrap_or_default());
        }
        if *url == poster {
            app.set_detail_poster(lookup(url).unwrap_or_default());
        }
        if *url == s(|s| s.qr_url.clone()) {
            app.set_link_qr(lookup(url).unwrap_or_default());
        }
    }
}

// ---- Rows and grids ----

/// Metahub (Cinemeta's images) serves a poster in several sizes: the small
/// one is blurry on the screen at 150 px on a scaled display.
fn sharp_poster(url: String) -> String {
    if url.contains("images.metahub.space/poster/small/") {
        url.replace("/poster/small/", "/poster/medium/")
    } else {
        url
    }
}

/// A title's backdrop: its own, else Metahub's for an IMDb id (library
/// items carry none).
fn backdrop(v: &Value) -> String {
    let own = text(v, "background");
    if !own.is_empty() {
        return own;
    }
    let id = text(v, "id");
    if id.starts_with("tt") {
        format!("https://images.metahub.space/background/medium/{id}/img")
    } else {
        String::new()
    }
}

fn item(v: &Value, subtitle: &str) -> Item {
    let poster = sharp_poster(text(v, "poster"));
    let background = backdrop(v);
    Item {
        id: text(v, "id").into(),
        kind: text(v, "type").into(),
        name: text(v, "name").into(),
        // Asked for by the poster itself when it is made (see Posters in app.slint).
        poster: s(|s| s.images.get(&poster).cloned()).unwrap_or_default(),
        poster_url: poster.into(),
        background: s(|s| s.images.get(&background).cloned()).unwrap_or_default(),
        background_url: background.into(),
        progress: (v.get("progress").and_then(Value::as_f64).unwrap_or(0.0) / 100.0) as f32,
        video_id: text(v, "videoId").into(),
        subtitle: subtitle.into(),
    }
}

fn kind_label(kind: &str) -> String {
    match kind {
        "movie" => crate::i18n::tr("Filmes"),
        "series" => crate::i18n::tr("Séries"),
        "channel" => crate::i18n::tr("Canais"),
        "tv" => "TV".into(),
        "anime" => "Anime".into(),
        "other" => crate::i18n::tr("Outros"),
        "All" | "all" => crate::i18n::tr("Todos"),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

/// Cinemeta's genres in the interface's language (they come in English).
pub fn genre_label(genre: &str) -> String {
    if crate::i18n::english() {
        return genre.to_owned();
    }
    let pt = match genre {
        "Action" => "Ação",
        "Adventure" => "Aventura",
        "Animation" => "Animação",
        "Biography" => "Biografia",
        "Comedy" => "Comédia",
        "Documentary" => "Documentário",
        "Family" => "Família",
        "Fantasy" => "Fantasia",
        "Game-Show" => "Game show",
        "History" => "História",
        "Horror" => "Terror",
        "Music" => "Música",
        "Mystery" => "Mistério",
        "News" => "Notícias",
        "Reality-TV" => "Reality show",
        "Sci-Fi" => "Ficção científica",
        "Sport" => "Esporte",
        "Talk-Show" => "Talk show",
        "Thriller" => "Suspense",
        "War" => "Guerra",
        "Western" => "Faroeste",
        other => return other.to_owned(),
    };
    pt.to_owned()
}

/// A catalog's name in the interface's language: "Popular", "New", "Featured".
fn catalog_label(name: &str) -> String {
    match name {
        "Popular" => crate::i18n::tr("Populares"),
        "New" => crate::i18n::tr("Novidades"),
        "Featured" => crate::i18n::tr("Destaques"),
        "Top" => crate::i18n::tr("Mais vistos"),
        other => other.to_owned(),
    }
}

/// A home row's title: "Popular - Movie" → "Filmes populares".
fn row_title(raw: &str) -> String {
    let Some((name, kind)) = raw.rsplit_once(" - ") else { return catalog_label(raw) };
    match (name, kind) {
        ("Popular", "Movie" | "movie") => return crate::i18n::tr("Filmes populares"),
        ("Popular", "Series" | "series") => return crate::i18n::tr("Séries em alta"),
        ("Featured", "Movie" | "movie") => return crate::i18n::tr("Filmes em destaque"),
        ("Featured", "Series" | "series") => return crate::i18n::tr("Séries em destaque"),
        ("New", "Movie" | "movie") => return crate::i18n::tr("Novos filmes"),
        ("New", "Series" | "series") => return crate::i18n::tr("Novas séries"),
        _ => {}
    }
    let kind = match kind {
        "Movie" | "movie" => crate::i18n::tr("Filmes"),
        "Series" | "series" => crate::i18n::tr("Séries"),
        "Channel" | "channel" => crate::i18n::tr("Canais"),
        "Tv" | "TV" | "tv" => "TV".to_owned(),
        other => other.to_owned(),
    };
    format!("{kind} · {}", catalog_label(name))
}

fn rows(view: &Value) -> Vec<Row> {
    view.get("catalogs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|c| {
            let state = text(c, "state");
            let items: Vec<Item> = c.get("items").and_then(Value::as_array).into_iter().flatten().map(|i| item(i, "")).collect();
            Row { title: row_title(&text(c, "title")).into(), items: model(items), loading: state == "loading" || state == "idle", failed: state == "error" }
        })
        .collect()
}

/// Updates rows in place when the count is the same (keeps each row's scroll).
fn sync_rows(current: ModelRc<Row>, new: Vec<Row>, set: impl FnOnce(ModelRc<Row>)) {
    if current.row_count() == new.len() && !new.is_empty() {
        for (i, row) in new.into_iter().enumerate() {
            current.set_row_data(i, row);
        }
    } else {
        set(model(new));
    }
}

fn board_cache_path() -> std::path::PathBuf {
    settings::data_dir().join("board-cache.json")
}

/// Catalog title → its items, from the last start.
fn board_cache() -> std::collections::HashMap<String, Value> {
    s(|s| {
        s.board_cache
            .get_or_insert_with(|| {
                let saved: Value = std::fs::read(board_cache_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
                saved["catalogs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| (text(c, "title"), c["items"].clone()))
                    .collect()
            })
            .clone()
    })
}

/// Rows still waiting for their addon show last start's items meanwhile.
fn with_cached_items(mut view: Value) -> Value {
    let cache = board_cache();
    if cache.is_empty() {
        return view;
    }
    for catalog in view["catalogs"].as_array_mut().into_iter().flatten() {
        let state = text(catalog, "state");
        let empty = catalog["items"].as_array().is_none_or(Vec::is_empty);
        if (state == "loading" || state == "idle") && empty {
            if let Some(items) = cache.get(&text(catalog, "title")) {
                catalog["items"] = items.clone();
                catalog["state"] = "cached".into();
            }
        }
    }
    view
}

/// Once every row answered, they are kept for the next start (posters and the featured preview).
fn save_board(view: &Value) {
    let catalogs = view["catalogs"].as_array().cloned().unwrap_or_default();
    if catalogs.is_empty() || catalogs.iter().any(|c| matches!(text(c, "state").as_str(), "loading" | "idle")) {
        return;
    }
    if s(|s| std::mem::replace(&mut s.board_saved, true)) {
        return;
    }
    let keep = |item: &Value| {
        let mut small = serde_json::Map::new();
        for key in ["id", "type", "name", "poster", "background", "description", "logo", "genres", "releaseInfo", "imdbRating"] {
            if let Some(v) = item.get(key) {
                small.insert(key.into(), v.clone());
            }
        }
        Value::Object(small)
    };
    let saved: Vec<Value> = catalogs
        .iter()
        .filter(|c| c["items"].as_array().is_some_and(|i| !i.is_empty()))
        .map(|c| serde_json::json!({"title": text(c, "title"), "items": c["items"].as_array().into_iter().flatten().take(30).map(keep).collect::<Vec<_>>()}))
        .collect();
    let body = serde_json::to_vec(&serde_json::json!({ "catalogs": saved })).unwrap_or_default();
    std::thread::spawn(move || {
        let path = board_cache_path();
        let partial = path.with_extension("part");
        if std::fs::write(&partial, body).is_ok() {
            let _ = std::fs::rename(&partial, &path);
        }
    });
}

/// Last start's home, before the core has a board to show.
pub fn show_cached_board() {
    let Some(app) = app() else { return };
    let cache = board_cache();
    if cache.is_empty() || app.get_board().row_count() > 0 {
        return;
    }
    let saved: Value = std::fs::read(board_cache_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let catalogs: Vec<Value> = saved["catalogs"].as_array().into_iter().flatten().map(|c| serde_json::json!({"title": c["title"], "state": "cached", "items": c["items"]})).collect();
    let new = rows(&serde_json::json!({ "catalogs": catalogs }));
    if !new.is_empty() {
        app.set_splash(false);
        set_hero(&app, &saved);
        app.set_board(model(new));
        settings::stage("home from cache");
    }
}

thread_local! {
    /// The home banner's backdrop and logo addresses.
    static HERO: RefCell<[String; 2]> = RefCell::new([String::new(), String::new()]);
}

/// Short Portuguese synopses shared by the banner and detail page.
/// Keep the addon's text for titles outside the editorial selection.
fn synopsis(meta: &Value, field: &str) -> String {
    static PT: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../translations/pt-BR-synopses.json")).expect("Portuguese synopses")
    });
    if !crate::i18n::english() {
        if let Some(copy) = PT.get(text(meta, "id")).and_then(Value::as_str) {
            return copy.to_owned();
        }
    }
    text(meta, field)
}

/// Alternate movies and series from the loaded shelves, avoiding duplicate posters.
fn suggestions(rows: &[Row]) -> Vec<Item> {
    let mut seen = std::collections::HashSet::new();
    let mut picks = Vec::new();
    for i in 0..12 {
        for row in rows {
            if let Some(item) = row.items.row_data(i) {
                if matches!(item.kind.as_str(), "movie" | "series") && !item.poster_url.is_empty()
                    && seen.insert(item.id.to_string()) {
                    picks.push(item);
                    if picks.len() == 16 { return picks; }
                }
            }
        }
    }
    picks
}

/// The home banner: the first title of the board with its own backdrop and a
/// description (Cinemeta's catalogs carry both), still until the board changes.
fn set_hero(app: &App, view: &Value) {
    let first = view["catalogs"].as_array().into_iter().flatten().flat_map(|c| c["items"].as_array().into_iter().flatten()).find(|i| {
        !text(i, "background").is_empty() && !text(i, "description").is_empty()
    });
    let Some(meta) = first else { return };
    if app.get_hero_item().id.as_str() == text(meta, "id") {
        return;
    }
    let background = text(meta, "background");
    let logo = text(meta, "logo");
    HERO.with(|h| *h.borrow_mut() = [background.clone(), logo.clone()]);
    app.set_hero_item(item(meta, ""));
    app.set_hero_description(synopsis(meta, "description").into());
    let mut info = Vec::new();
    let year = text(meta, "releaseInfo").trim_end_matches(['–', '-', ' ']).to_owned();
    if !year.is_empty() {
        info.push(year);
    }
    let genres: Vec<String> = meta["genres"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).take(3).map(genre_label).collect();
    if !genres.is_empty() {
        info.push(genres.join(", "));
    }
    app.set_hero_info(info.join("  ·  ").into());
    app.set_hero_rating(text(meta, "imdbRating").into());
    with_priority(0, || {
        app.set_hero_background(image(&background, 1080));
        app.set_hero_logo(image(&logo, 240));
    });
}

fn refresh_board() {
    let Some(app) = app() else { return };
    let view = backend::home_board();
    save_board(&view);
    let view = with_cached_items(view);
    let new = rows(&view);
    if settings::timing() {
        let ready: Vec<String> = new.iter().take(4).map(|r| format!("{}={}{}", r.title, r.items.row_count(), if r.loading { "…" } else { "" })).collect();
        settings::stage(&format!("board: {}", ready.join(", ")));
    }
    let count = new.len();
    if count > 0 && !s(|s| std::mem::replace(&mut s.board_seen, true)) {
        app.set_splash(false);
        crate::settings::stage("home rows");
    }
    app.set_suggestions(model(suggestions(&new)));
    sync_rows(app.get_board(), new, |m| app.set_board(m));
    set_hero(&app, &view);
    if count > s(|s| s.board_loaded) {
        s(|s| s.board_loaded = count);
        backend::load_range("board", 0, count);
    }
}

fn refresh_search() {
    let Some(app) = app() else { return };
    let new = rows(&backend::view("search"));
    let count = new.len();
    sync_rows(app.get_search_rows(), new, |m| app.set_search_rows(m));
    if count > s(|s| s.search_loaded) {
        s(|s| s.search_loaded = count);
        backend::load_range("search", 0, count);
    }
}

pub fn refresh_continue() {
    let Some(app) = app() else { return };
    let view = backend::view("continue_watching_preview");
    let items: Vec<Item> = view.get("items").and_then(Value::as_array).into_iter().flatten().map(|i| item(i, "")).collect();
    crate::settings::stage(&format!("continue watching: {}", items.len()));
    app.set_continue_watching(model(items));
}

fn choices(v: &Value) -> Vec<Choice> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|c| Choice { label: kind_label(&text(c, "label")).into(), selected: c.get("selected").and_then(Value::as_bool).unwrap_or(false) })
        .collect()
}

/// The addon of a Discover catalog: its name, else the first word of its host
/// (v3-cinemeta.strem.io → v3-cinemeta).
fn catalog_addon(catalog: &Value) -> String {
    for name in [&catalog["addon"]["manifest"]["name"], &catalog["addonName"], &catalog["addon"]["name"]] {
        if let Some(name) = name.as_str().filter(|n| !n.is_empty()) {
            return name.to_owned();
        }
    }
    let address = catalog["request"]["base"].as_str().or_else(|| catalog["deepLinks"]["discover"].as_str()).unwrap_or("");
    let address = address.replace("%3A", ":").replace("%2F", "/");
    let host = address.split("://").nth(1).unwrap_or("").split(['/', '?', ':']).next().unwrap_or("");
    let host = host.trim_start_matches("www.");
    if host.is_empty() { "addon".to_owned() } else { host.split('.').next().unwrap_or(host).to_owned() }
}

// Even a catalog with thousands of pages has no matches in an empty library.
fn empty_library_filter(state: usize, library_empty: bool) -> bool {
    library_empty && FILTERS[3].1.get(state).is_some_and(|option| option.0 == "inLibrary")
}

pub fn refresh_discover() {
    let Some(app) = app() else { return };
    let view = backend::discover_view();
    if view.is_null() {
        return;
    }
    app.set_discover_types(model(choices(&view["types"])));
    let list: Vec<&Value> = view["catalogs"].as_array().into_iter().flatten().collect();
    let labels: Vec<String> = list.iter().map(|c| text(c, "label")).collect();
    let catalogs: Vec<Choice> = list
        .iter()
        .zip(&labels)
        .map(|(c, label)| {
            // Two addons with a "Popular": say whose each one is.
            let repeated = labels.iter().filter(|l| *l == label).count() > 1;
            let label = if repeated { format!("{} · {}", catalog_label(label), catalog_addon(c)) } else { catalog_label(label) };
            Choice { label: label.into(), selected: c["selected"].as_bool().unwrap_or(false) }
        })
        .collect();
    app.set_discover_catalogs(model(catalogs));
    let genres: Vec<Choice> = view["genres"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| Choice { label: genre_label(&text(c, "label")).into(), selected: c["selected"].as_bool().unwrap_or(false) })
        .collect();
    app.set_discover_genres(model(genres));
    let filters = s(|s| s.filters);
    if empty_library_filter(filters[3], view["libraryEmpty"].as_bool().unwrap_or(false)) {
        app.set_discover_items(model(vec![]));
        app.set_discover_loading(false);
        return;
    }
    let items: Vec<Item> = view["items"].as_array().into_iter().flatten().filter(|i| passes(i, &filters)).map(|i| item(i, "")).collect();
    // A filter that leaves few items asks for more pages.
    let filtered_out = view["items"].as_array().map_or(0, |a| a.len()) - items.len();
    let loading = view["loading"].as_bool().unwrap_or(false);
    let fetch_more = filtered_out > 0 && items.len() < 30 && view["hasMore"].as_bool().unwrap_or(false) && !loading;
    if fetch_more {
        backend::discover_next_page();
    }
    let current = app.get_discover_items();
    // Next page: only the new items are added (keeps the scroll).
    let same_start = current.row_count() > 0 && current.row_count() <= items.len() && current.row_data(0).map(|i| i.id == items[0].id).unwrap_or(false);
    if same_start {
        if let Some(vec) = current.as_any().downcast_ref::<VecModel<Item>>() {
            for item in items.into_iter().skip(current.row_count()) {
                vec.push(item);
            }
        }
    } else {
        app.set_discover_items(model(items));
    }
    app.set_discover_loading(loading || fetch_more);
}

pub fn set_filter(kind: &str, index: i32) {
    let mut chosen = s(|s| s.filters);
    if kind == "clear" {
        chosen.fill(0);
    } else {
        let Some(slot) = FILTERS.iter().position(|(k, _)| *k == kind) else { return };
        chosen[slot] = (index.max(0) as usize).min(FILTERS[slot].1.len() - 1);
    }
    s(|s| s.filters = chosen);
    let saved: std::collections::BTreeMap<String, String> = FILTERS.iter().zip(chosen)
        .map(|((kind, options), index)| ((*kind).to_owned(), options[index].0.to_owned()))
        .collect();
    crate::store::save("discover-filters", &saved);
    if let Some(app) = app() {
        show_filters(&app, chosen);
        app.set_discover_items(model(vec![]));
    }
    refresh_discover();
}

fn load_filters(app: &App) {
    let saved: std::collections::BTreeMap<String, String> = crate::store::load("discover-filters");
    let mut chosen = [0usize; 4];
    for (i, (kind, options)) in FILTERS.iter().enumerate() {
        chosen[i] = saved.get(*kind).and_then(|v| options.iter().position(|(k, _)| k == v)).unwrap_or(0);
    }
    s(|s| s.filters = chosen);
    let names = |i: usize| model(FILTERS[i].1.iter().map(|(_, label)| SharedString::from(crate::i18n::tr(label))).collect());
    app.set_filter_years(names(0));
    app.set_filter_runtimes(names(1));
    app.set_filter_ratings(names(2));
    app.set_filter_states(names(3));
    show_filters(app, chosen);
}

fn show_filters(app: &App, chosen: [usize; 4]) {
    app.set_filter_year(chosen[0] as i32);
    app.set_filter_runtime(chosen[1] as i32);
    app.set_filter_rating(chosen[2] as i32);
    app.set_filter_state(chosen[3] as i32);
}

pub fn discover_more() {
    if let Some(app) = app() {
        if !app.get_discover_loading() {
            app.set_discover_loading(true);
            backend::discover_next_page();
        }
    }
}

pub fn refresh_library() {
    let Some(app) = app() else { return };
    if crate::extras::show_list(&app) {
        return;
    }
    let kind = s(|s| s.library_kind.clone());
    let view = backend::library_view(&kind);
    let types: Vec<String> = view["types"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_owned)).collect();
    let mut chips = vec![Choice { label: crate::i18n::tr("Todos").into(), selected: kind.is_empty() }];
    chips.extend(types.iter().map(|t| Choice { label: kind_label(t).into(), selected: *t == kind }));
    app.set_library_types(model(chips));
    s(|s| s.library_types = types);
    let items: Vec<Item> = view["items"].as_array().into_iter().flatten().map(|i| item(i, "")).collect();
    app.set_library(model(items));
}

pub fn library_type(index: i32) {
    let kind = if index <= 0 { String::new() } else { s(|s| s.library_types.get(index as usize - 1).cloned().unwrap_or_default()) };
    s(|s| s.library_kind = kind);
    refresh_library();
}

// ---- Details ----

pub fn open_item(item: &Item) {
    let video = if item.kind == "movie" {
        Some(item.id.to_string())
    } else if !item.video_id.is_empty() {
        Some(item.video_id.to_string())
    } else {
        None
    };
    open_details(&item.kind, &item.id, video.as_deref());
}

pub fn open_details(kind: &str, id: &str, video: Option<&str>) {
    let Some(app) = app() else { return };
    let video = video.map(str::to_owned).or_else(|| (kind == "movie").then(|| id.to_owned()));
    s(|s| {
        s.detail = Detail { kind: kind.into(), id: id.into(), ..Default::default() };
        s.addon_filter = 0;
        s.shown.clear();
        s.seeders_asked.clear();
    });
    app.set_detail_title("".into());
    app.set_detail_background(Image::default());
    app.set_detail_logo(Image::default());
    app.set_detail_poster(Image::default());
    app.set_detail_info("".into());
    app.set_detail_ends("".into());
    app.set_detail_genres("".into());
    app.set_detail_description("".into());
    app.set_detail_credits(model(vec![]));
    app.set_detail_rating("".into());
    app.set_sources(model(vec![]));
    app.set_episodes(model(vec![]));
    app.set_seasons(model(vec![]));
    app.set_streams_visible(video.is_some());
    app.set_detail_series(kind != "movie");
    app.set_detail_rows(model(vec![]));
    app.set_detail_loading(true);
    settings::stage("details: opened");
    backend::load_meta(kind, id, video.as_deref());
    navigate(DETAILS);
}

pub fn select_episode(episode: &Episode) {
    let (kind, id) = s(|s| (s.detail.kind.clone(), s.detail.id.clone()));
    backend::load_meta(&kind, &id, Some(&episode.id));
    s(|s| {
        s.addon_filter = 0;
        s.shown.clear();
    });
    if let Some(app) = app() {
        app.set_sources(model(vec![]));
        app.set_streams_visible(true);
    }
}

pub fn close_streams() {
    let (kind, id) = s(|s| (s.detail.kind.clone(), s.detail.id.clone()));
    backend::load_meta(&kind, &id, None);
    if let Some(app) = app() {
        app.set_streams_visible(false);
    }
}

pub fn select_season(index: i32) {
    let seasons = seasons_of(&s(|s| s.detail.videos.clone()));
    if let Some(season) = seasons.get(index as usize) {
        s(|s| s.detail.season = Some(*season));
        show_episodes();
    }
}

fn seasons_of(videos: &[Value]) -> Vec<i64> {
    let mut seasons: Vec<i64> = videos.iter().filter_map(|v| v.get("season").and_then(Value::as_i64)).collect();
    seasons.sort_by_key(|s| if *s == 0 { i64::MAX } else { *s });
    seasons.dedup();
    seasons
}

fn date(rfc3339: &str) -> String {
    let d = rfc3339.get(..10).unwrap_or("");
    let parts: Vec<&str> = d.split('-').collect();
    if parts.len() == 3 { format!("{}/{}/{}", parts[2], parts[1], parts[0]) } else { String::new() }
}

fn episode_label(video: &Value) -> String {
    let (season, number, title) = (text(video, "season"), text(video, "episode"), text(video, "title"));
    if title.is_empty() || title == format!("Episode {number}") || title == format!("Episódio {number}") {
        crate::i18n::trf("Temporada {} · Episódio {}", &[&season, &number])
    } else {
        format!("T{season}E{number} · {title}")
    }
}

fn show_episodes() {
    let Some(app) = app() else { return };
    let (videos, season, selected) = s(|s| (s.detail.videos.clone(), s.detail.season, String::new()));
    let seasons = seasons_of(&videos);
    let season = season.or_else(|| seasons.first().copied());
    app.set_seasons(model(
        seasons
            .iter()
            .map(|n| Choice { label: if *n == 0 { crate::i18n::tr("Especiais").into() } else { crate::i18n::trf("Temporada {}", &[&n.to_string()]).into() }, selected: Some(*n) == season })
            .collect(),
    ));
    let watched = backend::watched_videos();
    let episodes: Vec<Episode> = videos
        .iter()
        .filter(|v| seasons.is_empty() || v.get("season").and_then(Value::as_i64) == season)
        .map(|v| {
            let id = text(v, "id");
            Episode {
                title: {
                    let t = text(v, "title");
                    let number = text(v, "episode");
                    if number.is_empty() { t }
                    else if t.is_empty() || t == format!("Episode {number}") || t == format!("Episódio {number}") {
                        crate::i18n::trf("Episódio {}", &[&number])
                    } else { format!("{number}. {t}") }
                }.into(),
                number: v.get("episode").and_then(Value::as_i64).unwrap_or(0) as i32,
                released: date(&text(v, "released")).into(),
                overview: synopsis(v, "overview").replace('\n', " ").into(),
                selected: id == selected,
                watched: watched.contains(&id),
                id: id.into(),
            }
        })
        .collect();
    let common_date = episodes.first().filter(|first| episodes.len() > 1 && episodes.iter().all(|e| e.released == first.released));
    app.set_season_date(common_date.map(|e| e.released.clone()).unwrap_or_default());
    app.set_next_episode(episodes.iter().position(|e| !e.watched).unwrap_or(0) as i32);
    app.set_episodes(model(episodes));
}

fn refresh_details() {
    let Some(app) = app() else { return };
    if app.get_page() != DETAILS && !player::active() {
        return;
    }
    let view = backend::view("meta_details");
    let meta = &view["meta"];
    if meta.is_object() {
        let id = text(meta, "id");
        let matches = s(|s| s.detail.id == id || s.detail.id.is_empty());
        if !matches {
            return;
        }
        let title = text(meta, "name");
        app.set_detail_title(title.clone().into());
        let mut info = Vec::new();
        for key in ["releaseInfo", "runtime"] {
            let t = text(meta, key).trim_end_matches(['–', '-', ' ']).to_owned();
            if !t.is_empty() {
                info.push(t);
            }
        }
        app.set_detail_rating(text(meta, "imdbRating").into());
        app.set_detail_info(info.join("  ·  ").into());
        let list = |key: &str| unescape(&meta[key].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(", "));
        let genres: Vec<String> = meta["genres"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).map(genre_label).collect();
        app.set_detail_genres(unescape(&genres.join(", ")).into());
        app.set_detail_description(synopsis(meta, "description").into());
        let mut credits = Vec::new();
        for (key, label) in [("directors", "Direção"), ("writers", "Roteiro"), ("cast", "Elenco")] {
            let names = list(key);
            if !names.is_empty() {
                credits.push(Credit { label: crate::i18n::tr(label).into(), names: names.into() });
            }
        }
        app.set_detail_credits(model(credits));
        let images = [text(meta, "background"), text(meta, "logo"), text(meta, "poster")];
        with_priority(0, || {
            app.set_detail_background(image(&images[0], 1080));
            app.set_detail_logo(image(&images[1], 200));
            app.set_detail_poster(image(&images[2], 400));
        });
        let videos: Vec<Value> = meta["videos"].as_array().cloned().unwrap_or_default();
        let kind = text(meta, "type");
        let series = kind != "movie" && videos.len() > 1;
        app.set_detail_series(series);
        let runtime_ms = backend::runtime_ms(&text(meta, "runtime"));
        let selected = view["selectedVideoId"].as_str().map(str::to_owned);
        let strings = |key: &str| meta[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(unescape)).collect::<Vec<_>>();
        let (genres, cast) = (strings("genres"), strings("cast"));
        s(|s| {
            s.detail.title = title.clone();
            s.detail.images = images;
            s.detail.genres = genres;
            s.detail.cast = cast;
            s.detail.runtime_ms = runtime_ms;
            if s.detail.season.is_none() {
                s.detail.season = selected
                    .as_ref()
                    .and_then(|sel| videos.iter().find(|v| text(v, "id") == *sel))
                    .and_then(|v| v.get("season").and_then(Value::as_i64))
                    .or_else(|| seasons_of(&videos).first().copied());
            }
            s.detail.videos = videos.clone();
        });
        if series {
            show_episodes();
        }
        let streams_title = match selected.as_ref().and_then(|sel| videos.iter().find(|v| text(v, "id") == *sel)) {
            Some(v) if series => episode_label(v),
            _ => crate::i18n::tr("Fontes"),
        };
        app.set_streams_title(streams_title.into());
        app.set_streams_visible(selected.is_some());
        app.set_detail_in_library(view["inLibrary"].as_bool().unwrap_or(false));
        crate::extras::detail_lists(&app, &id);
        if !id.is_empty() && s(|s| s.rows_for != id) {
            s(|s| s.rows_for = id.clone());
            crate::extras::detail_rows(&kind, &id);
        }
    }
    if settings::timing() {
        let groups: Vec<String> = view["streamGroups"].as_array().into_iter().flatten().map(|g| format!("{}:{}", text(g, "addon"), if text(g, "state") == "loading" { "…".to_owned() } else { g["streams"].as_array().map_or(0, |a| a.len()).to_string() })).collect();
        settings::stage(&format!("details: meta {} | {}", text(&view, "metaState"), groups.join(" ")));
    }
    app.set_detail_loading(text(&view, "metaState") == "loading");
    if text(&view, "metaState") == "error" {
        app.set_detail_title(crate::i18n::tr("Não foi possível carregar este título.").into());
    }

    // Sources
    let mut sources = Vec::new();
    let mut loading = 0;
    for (g, group) in view["streamGroups"].as_array().into_iter().flatten().enumerate() {
        if text(group, "state") == "loading" {
            loading += 1;
        }
        let addon = text(group, "addon");
        for (i, st) in group["streams"].as_array().into_iter().flatten().enumerate() {
            let name = text(st, "name");
            let description = text(st, "description");
            let torrent = text(st, "kind") == "torrent";
            sources.push(RawSource { hash: st["infoHash"].as_str().map(str::to_owned), listed: None, hidden: false, external: text(st, "kind") == "external", group: g, index: i, addon: addon.clone(), info: StreamInfo::parse(&name, &description, torrent), name, description });
        }
    }
    let status = if loading > 0 {
        crate::i18n::tr("Procurando fontes…")
    } else if sources.is_empty() && view["selectedVideoId"].is_string() {
        crate::i18n::tr("Nenhuma fonte encontrada nos seus addons.")
    } else {
        String::new()
    };
    app.set_sources_status(status.into());
    s(|s| {
        s.sources = sources;
        s.sources_loading = loading > 0;
        s.detail.remaining = view["remaining"].as_u64();
        hide_starved(s);
    });
    show_ends();
    show_sources();
    count_seeders();
    ask_original();
}

/// A source that names no language is heard in the one the title was made in:
/// asked once per title, and the rows then get their flags.
fn ask_original() {
    let Some(id) = s(|s| {
        let id = s.rows_for.clone();
        (!s.sources.is_empty() && !id.is_empty() && !s.originals.contains_key(&id)).then(|| {
            s.originals.insert(id.clone(), None);
            id
        })
    }) else { return };
    crate::runtime().spawn(async move {
        let language = stremio_mobile::app::languages_heard::original(&id).await;
        let _ = slint::invoke_from_event_loop(move || {
            if language.is_none() {
                return;
            }
            s(|s| s.originals.insert(id, language));
            show_sources();
        });
    });
}

/// Marks the torrents that the seeders there are now cannot feed: they would
/// only end in an error. With no healthy torrent left, the weak ones stay.
fn hide_starved(s: &mut Screens) {
    let runtime = s.detail.runtime_ms;
    for r in &mut s.sources {
        let now = r.hash.as_ref().and_then(|hash| s.seeders.get(hash)).copied();
        if let Some(now) = now {
            r.listed = r.listed.or(r.info.seeders).or(Some(0));
            r.info.seeders = Some(now);
        }
        r.hidden = now.is_some_and(|now| r.info.starved(now, r.listed, runtime));
    }
    if s.sources.iter().all(|r| r.hidden || r.external) {
        s.sources.iter_mut().for_each(|r| r.hidden = false);
    }
    let chosen = s.addon_filter.checked_sub(1).and_then(|i| s.addon_names.get(i)).cloned();
    let mut seen = std::collections::HashSet::new();
    s.addon_names = s.sources.iter().filter(|r| !r.hidden && seen.insert(r.addon.as_str())).map(|r| r.addon.clone()).collect();
    // The addon picked stays picked while others come and go.
    s.addon_filter = chosen.and_then(|name| s.addon_names.iter().position(|a| *a == name)).map_or(0, |i| i + 1);
}

/// Asks the trackers how many seeders the torrents listed have now (an
/// addon's number can be weeks old), and lists the sources again.
fn count_seeders() {
    let hashes: Vec<String> = s(|s| {
        let Screens { sources, seeders_asked, .. } = s;
        sources.iter().filter_map(|r| r.hash.clone()).filter(|hash| seeders_asked.insert(hash.clone())).collect()
    });
    if hashes.is_empty() {
        return;
    }
    crate::runtime().spawn(async move {
        let counted = stremio_mobile::app::seeders::now(&hashes).await;
        let _ = slint::invoke_from_event_loop(move || {
            if counted.is_empty() {
                return;
            }
            s(|s| {
                s.seeders.extend(counted);
                hide_starved(s);
            });
            show_sources();
        });
    });
}

/// "Termina às 22:47", for the chosen video if it starts now.
pub fn show_ends() {
    let Some(app) = app() else { return };
    let ends = s(|s| s.detail.remaining).map(|ms| crate::ends_at(ms as f64 / 1000.0)).unwrap_or_default();
    app.set_detail_ends(ends.into());
}

fn badges(info: &StreamInfo) -> String {
    let mut parts: Vec<String> = Vec::new();
    match info.debrid {
        Some(Debrid::Cached) => parts.push("Debrid ⚡".into()),
        Some(Debrid::Uncached) => parts.push("Debrid (baixando)".into()),
        None => {}
    }
    if let Some(r) = info.resolution {
        parts.push(if r >= 2160 { "4K".into() } else { format!("{r}p") });
    }
    if let Some(h) = info.hdr {
        parts.push(h.into());
    }
    if let Some(c) = info.codec {
        parts.push(c.into());
    }
    if let Some(b) = info.size_bytes {
        parts.push(format!("{:.1} GB", b as f64 / 1e9));
    }
    if let Some(n) = info.seeders {
        parts.push(format!("{n} seeders"));
    }
    if info.pack {
        parts.push("Pacote".into());
    }
    parts.join("  ·  ")
}

pub fn show_sources() {
    let Some(app) = app() else { return };
    let (sort, filter, addons, runtime) = s(|s| (s.sort, s.addon_filter, s.addon_names.clone(), s.detail.runtime_ms));
    let mut chips = vec![Choice { label: crate::i18n::tr("Todos").into(), selected: filter == 0 }];
    chips.extend(addons.iter().enumerate().map(|(i, a)| Choice { label: a.into(), selected: filter == i + 1 }));
    app.set_source_addons(model(chips));
    app.set_source_sorts(model(SORTS.iter().enumerate().map(|(i, (_, _, name))| Choice { label: (*name).into(), selected: i == sort }).collect()));
    let list = s(|s| {
        let original = s.originals.get(&s.rows_for).cloned().flatten();
        let chosen: Vec<&RawSource> = s.sources.iter().filter(|r| !r.hidden && (filter == 0 || addons.get(filter - 1) == Some(&r.addon))).collect();
        let infos: Vec<StreamInfo> = chosen.iter().map(|r| r.info.clone()).collect();
        let speed = settings::speed_mbps();
        // A torrent plays from a cache on the disk: one larger than the free
        // space stops when the disk fills, so it is not the best choice here.
        let free = crate::torrent::free_space(&settings::data_dir());
        let too_big = |i: usize| {
            let info = &infos[i];
            info.torrent && info.debrid.is_none() && info.size_bytes.zip(free).is_some_and(|(size, free)| size > free)
        };
        let not_ready = |i: usize| s.not_ready.contains(&source_key(&chosen[i].name, &chosen[i].description));
        let fits_first = |order: Vec<usize>| -> Vec<usize> {
            let (fits, big): (Vec<usize>, Vec<usize>) = order.into_iter().partition(|&i| !too_big(i) && !not_ready(i));
            fits.into_iter().chain(big).collect()
        };
        let mut order = streams::rank(&infos, SORTS[sort].0, runtime, speed);
        if SORTS[sort].0 == Sort::Best {
            order = fits_first(order);
        }
        let best = fits_first(streams::rank(&infos, Sort::Best, runtime, speed)).first().copied();
        // While addons still answer, what is on screen stays in place (no row
        // moves under the pointer); the full order comes when all answered.
        if s.sources_loading && !s.shown.is_empty() {
            let key = |i: usize| (chosen[i].group, chosen[i].index);
            let mut stable: Vec<usize> = s.shown.iter().filter_map(|k| (0..chosen.len()).find(|&i| key(i) == *k)).collect();
            let rest: Vec<usize> = order.iter().copied().filter(|i| !stable.contains(i)).collect();
            stable.extend(rest);
            order = stable;
        }
        s.shown = order.iter().map(|&i| (chosen[i].group, chosen[i].index)).collect();
        order
            .into_iter()
            .map(|i| {
                let r = chosen[i];
                Source {
                    external: r.external,
                    service: match r.name.as_str() {
                        n if n.starts_with("HBO") => "HBO".into(),
                        "Amazon Video" | "Amazon Prime Video" => "prime".into(),
                        n if n.starts_with("Universal+") => "U+".into(),
                        n => addon_initials(n),
                    },
                    group: r.group as i32,
                    index: r.index as i32,
                    addon: r.addon.clone().into(),
                    name: r.name.replace('\n', " ").into(),
                    description: match r.description.trim() {
                        "Subscription" => crate::i18n::tr("Assinatura"),
                        "Rent, Buy" | "Buy, Rent" => crate::i18n::tr("Alugar ou comprar"),
                        "Rent" => crate::i18n::tr("Alugar"),
                        "Buy" => crate::i18n::tr("Comprar"),
                        "Free" => crate::i18n::tr("Grátis"),
                        _ => r.description.clone(),
                    }.into(),
                    badges: if not_ready(i) {
                        format!("{}  ·  {}", badges(&r.info), crate::i18n::tr("Não está pronto no serviço")).into()
                    } else if too_big(i) {
                        format!("{}  ·  {}", badges(&r.info), crate::i18n::tr("Não cabe no disco")).into()
                    } else {
                        badges(&r.info).into()
                    },
                    flags: model(if r.external { Vec::new() } else { crate::flags::of(&format!("{}\n{}", r.name, r.description), original.as_deref()) }),
                    best: !r.external && Some(i) == best && infos.len() > 1,
                    torrent: r.info.torrent,
                    debrid: r.info.debrid == Some(Debrid::Cached),
                }
            })
            .collect::<Vec<_>>()
    });
    app.set_sources(model(list));
}

pub fn sort_sources(index: i32) {
    s(|s| {
        s.sort = index.clamp(0, SORTS.len() as i32 - 1) as usize;
        s.shown.clear();
    });
    show_sources();
}

pub fn filter_addon(index: i32) {
    s(|s| {
        s.addon_filter = index.max(0) as usize;
        s.shown.clear();
    });
    show_sources();
}

/// Title and episode label of what the details page has open (for the player).
pub fn detail_labels(video: Option<&str>) -> (String, String) {
    s(|s| {
        let episode = video.and_then(|id| s.detail.videos.iter().find(|v| text(v, "id") == id)).map(|v| {
            episode_label(v)
        });
        (s.detail.title.clone(), episode.unwrap_or_default())
    })
}

fn source_key(name: &str, description: &str) -> String {
    format!("{}\n{}", unescape(name), unescape(description))
}

/// The source playing sent a short notice instead of the video ("not cached
/// yet"): it goes after the others, marked, for the rest of the session.
pub fn mark_not_ready(name: &str, description: &str) {
    s(|s| {
        s.not_ready.insert(source_key(name, description));
        s.shown.clear();
    });
    show_sources();
}

/// After the source at `failed` did not play: the next one in the order
/// shown with the same kind of audio (Portuguese or not), not tried yet.
pub fn next_source(failed: (usize, usize), tried: &[(usize, usize)]) -> Option<(usize, usize)> {
    s(|s| {
        let info = |key: (usize, usize)| s.sources.iter().find(|r| (r.group, r.index) == key);
        let failed_info = info(failed)?;
        let (pt, foreign) = (failed_info.info.portuguese_audio, failed_info.info.foreign);
        let start = s.shown.iter().position(|k| *k == failed).map(|i| i + 1).unwrap_or(0);
        let order: Vec<(usize, usize)> = s.shown.iter().skip(start).chain(s.shown.iter().take(start)).copied().collect();
        order.into_iter().find(|key| {
            !tried.contains(key)
                && info(*key).is_some_and(|r| r.info.portuguese_audio == pt && r.info.foreign == foreign && !s.not_ready.contains(&source_key(&r.name, &r.description)))
        })
    })
}

/// (type, id, name, genres, cast) of the open title.
pub fn detail_meta() -> (String, String, String, Vec<String>, Vec<String>) {
    s(|s| (s.detail.kind.clone(), s.detail.id.clone(), s.detail.title.clone(), s.detail.genres.clone(), s.detail.cast.clone()))
}

/// A poster item from plain values (lists, recommendations, channels).
pub fn plain_item(id: &str, kind: &str, name: &str, poster: &str, subtitle: &str) -> Item {
    Item {
        id: id.into(),
        kind: kind.into(),
        name: name.into(),
        poster: s(|s| s.images.get(poster).cloned()).unwrap_or_default(),
        poster_url: poster.into(),
        background: Image::default(),
        background_url: SharedString::default(),
        progress: 0.0,
        video_id: SharedString::default(),
        subtitle: subtitle.into(),
    }
}

/// An image already loaded (or none yet: asked for by whoever shows it).
pub fn cached_image(url: &str) -> Image {
    s(|s| s.images.get(url).cloned()).unwrap_or_default()
}

pub fn model_of<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    model(items)
}

pub fn detail_runtime_ms() -> Option<u64> {
    s(|s| s.detail.runtime_ms)
}

// ---- Addons ----

fn addon_initials(name: &str) -> SharedString {
    name.split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect::<String>()
        .into()
}

fn addon_name(addon: &Value) -> SharedString {
    let name = text(addon, "name");
    if !crate::i18n::english() && name == "Local Files (without catalog support)" {
        return "Arquivos locais".into();
    }
    name.into()
}

fn addon_description(addon: &Value) -> SharedString {
    let description = text(addon, "description").replace('\n', " ");
    if !crate::i18n::english() {
        let name = text(addon, "name");
        match name.as_str() {
            "WatchHub" if description.starts_with("Find where to stream") => return "Veja onde assistir a filmes e séries por assinatura, aluguel ou compra.".into(),
            "Public Domain Movies" if description.starts_with("Torrents for public domain") => return "Mais de 500 filmes em domínio público disponíveis por torrent.".into(),
            "Local Files (without catalog support)" if description.starts_with("Local add-on") => return "Reproduza torrents e arquivos MP4, MKV ou AVI deste computador.".into(),
            _ => {}
        }
        let localized = match description.trim().trim_end_matches('.') {
            "The official addon for movie and series catalogs" => "Catálogos oficiais de filmes e séries.",
            "Watch your favourite YouTube channels ad-free and get notified when they upload new videos" => "Assista aos seus canais favoritos sem anúncios e receba avisos de novos vídeos.",
            "The official add-on for subtitles from OpenSubtitles" => "Legendas em vários idiomas para filmes e séries.",
            "Subtitles for various languages" => "Legendas em vários idiomas.",
            "Local add-on for discovering local files and supporting torrent files" => "Encontre arquivos locais e abra torrents.",
            "Find where to watch movies and TV shows in a legally and convenient way. Allows you to choose from a great many streaming services, such as Netflix, Hulu, iTunes, Amazon and many others. Supports many countries" => "Veja onde assistir a filmes e séries nos serviços disponíveis no seu país.",
            "The official addon for movie and series catalogs. Contains a list of public domain movies" => "Catálogo de filmes em domínio público.",
            "OpenSubtitles v3 Addon for Stremio" => "Legendas do OpenSubtitles para filmes e séries.",
            "Free public domain movies" => "Filmes gratuitos em domínio público.",
            _ => return description.into(),
        };
        return localized.into();
    }
    description.into()
}

pub fn channel_addons() {
    s(|s| s.channel_filter_pending = true);
    navigate(ADDONS);
}

pub fn refresh_addons() {
    let Some(app) = app() else { return };
    let installed = backend::installed_addons();
    let list: Vec<Addon> = installed["addons"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| Addon {
            initials: addon_initials(&addon_name(a)),
            name: addon_name(a),
            description: addon_description(a),
            url: text(a, "transportUrl").into(),
            version: text(a, "version").into(),
            logo: image(&text(a, "logo"), 96),
            logo_url: text(a, "logo").into(),
            removable: !a["protected"].as_bool().unwrap_or(false),
            disabled: a["disabled"] == true,
            failing: a["failing"] == true && a["disabled"] != true,
        })
        .collect();
    app.set_addons(model(list));
    let remote = backend::remote_addons_view();
    if remote.is_object() {
        if s(|s| s.channel_filter_pending) && app.get_page() == ADDONS {
            if let Some(types) = remote["types"].as_array().filter(|t| !t.is_empty()) {
                s(|s| s.channel_filter_pending = false);
                if let Some(index) = types.iter().position(|t| t["label"] == "tv" || t["label"] == "channel") {
                    backend::remote_addons_type(index);
                }
            }
        }
        app.set_addon_types(model(choices(&remote["types"])));
        let community: Vec<Addon> = remote["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["installed"] != true)
            .map(|a| Addon {
                initials: addon_initials(&addon_name(a)),
                name: addon_name(a),
                description: addon_description(a),
                url: text(a, "url").into(),
                version: text(a, "version").into(),
                logo: image(&text(a, "logo"), 96),
                logo_url: text(a, "logo").into(),
                removable: false,
                disabled: false,
                failing: false,
            })
            .collect();
        let message = if !community.is_empty() { "" }
            else if remote["loading"] == true { "Carregando addons…" }
            else if remote["failed"] == true { "Não foi possível carregar os addons." }
            else if remote["types"].as_array().into_iter().flatten().any(|t| {
                t["selected"] == true && matches!(t["label"].as_str(), Some("tv" | "channel"))
            }) { "Nenhum addon de canais disponível." }
            else { "Nenhum outro addon disponível nesta categoria." };
        app.set_addon_status(crate::i18n::tr(message).into());
        app.set_community_addons(model(community));
    }
}

pub fn install_addon(url: &str) {
    let url = url.trim().to_owned();
    if url.is_empty() {
        return;
    }
    toast(&crate::i18n::tr("Instalando addon…"));
    crate::runtime().spawn(async move {
        let result = backend::install_addon(&url).await;
        let _ = slint::invoke_from_event_loop(move || match result {
            Ok(name) => toast(&format!("{name} instalado.")),
            Err(e) => toast(&format!("Não foi possível instalar: {e}")),
        });
    });
}

// ---- Account ----

pub fn refresh_account() {
    let Some(app) = app() else { return };
    let ctx = backend::view("ctx");
    let email = ctx["user"]["email"].as_str().unwrap_or("").to_owned();
    app.set_logged_in(!email.is_empty());
    app.set_account(email.into());
}

pub fn login_link() {
    backend::load_link();
}

fn refresh_link() {
    let Some(app) = app() else { return };
    let view = backend::view("auth_link");
    let code = text(&view, "code");
    app.set_link_code(code.clone().into());
    app.set_link_url(text(&view, "link").into());
    let qr = text(&view, "qrcode");
    if !qr.is_empty() {
        s(|s| s.qr_url = qr.clone());
        app.set_link_qr(image(&qr, 400));
    }
    s(|s| s.link_code = code);
    if let Some(key) = view["authKey"].as_str() {
        if !key.is_empty() && !app.get_logged_in() {
            backend::login_with_token(key);
            s(|s| s.link_code.clear());
            app.set_link_code("".into());
        }
    }
}

/// Every few seconds while a login code is shown: did the phone confirm it?
pub fn poll_link() {
    let waiting = s(|s| !s.link_code.is_empty());
    if waiting && app().map(|a| !a.get_logged_in()).unwrap_or(false) {
        backend::read_link();
    }
}
