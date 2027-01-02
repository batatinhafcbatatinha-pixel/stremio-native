//! The screens' newer parts: the person's lists, recommendations, similar
//! titles and the director's films, statistics, themes, language, shortcuts
//! and the video settings.

use crate::i18n::{tr, trf};
use crate::screens::{app, model_of, plain_item, toast};
use crate::{backend, lists, settings, stats, taste, themes, App, Bar2, Choice, Item, Row};
use slint::{ComponentHandle, SharedString};
use std::cell::RefCell;
use std::time::{Duration, Instant};

const LIST_LABELS: [(&str, &str); 4] = [("", "Minha biblioteca"), ("favorites", "Favoritos"), ("rewatch", "Assistir novamente"), ("abandoned", "Abandonei")];
const TONE_MAPPINGS: [(&str, &str); 5] = [("auto", "Automático"), ("bt.2390", "BT.2390 (fiel)"), ("hable", "Hable (filme)"), ("mobius", "Mobius (suave)"), ("clip", "Cortar (mais claro)")];
const LANGUAGES: [(&str, &str); 3] = [("", "Do sistema"), ("pt", "Português"), ("en", "English")];

#[derive(Default)]
struct Extras {
    list: usize,
    picks_at: Option<Instant>,
    picks: Vec<taste::Pick>,
}

thread_local! {
    static X: RefCell<Extras> = RefCell::new(Extras::default());
}

fn x<T>(f: impl FnOnce(&mut Extras) -> T) -> T {
    X.with(|e| f(&mut e.borrow_mut()))
}

fn pick_item(p: &taste::Pick) -> Item {
    plain_item(&p.id, &p.kind, &p.name, p.poster.as_deref().unwrap_or(""), &if p.watched { format!("{} · ✓", p.year) } else { p.year.clone() })
}

fn row(title: &str, items: Vec<Item>) -> Row {
    Row { title: title.into(), items: model_of(items), loading: false, failed: false }
}

pub fn init(app: &App) {
    let config = settings::get();
    crate::i18n::apply(&config.language);
    apply_theme(&config.theme, &config.theme_json);
    app.set_language_names(model_of(LANGUAGES.iter().map(|(_, n)| SharedString::from(*n)).collect()));
    app.set_language_index(LANGUAGES.iter().position(|(k, _)| *k == config.language).unwrap_or(0) as i32);
    show_theme_choices(app);
    app.set_cache_mib(config.cache_mib.clamp(32, 512) as i32);
    app.set_seek_step(config.seek_step.clamp(1, 30) as i32);
    app.set_auto_fallback(config.auto_fallback);
    app.set_tone_mappings(model_of(TONE_MAPPINGS.iter().map(|(_, n)| SharedString::from(tr(n))).collect()));
    app.set_tone_mapping_index(TONE_MAPPINGS.iter().position(|(k, _)| *k == config.tone_mapping).unwrap_or(0) as i32);
    app.set_hdr_passthrough(config.hdr_passthrough);
    app.set_theater(config.theater);
    app.set_xray_on(config.xray);
    app.set_party_name(crate::party::my_name().into());
    app.set_shortcuts(model_of(crate::shortcuts::list()));
    app.set_library_lists(model_of(list_chips(0)));
    crate::party::refresh();
}

pub fn refresh_settings() {
    if let Some(app) = app() {
        app.set_shortcuts(model_of(crate::shortcuts::list()));
        app.set_compat_info(crate::player::compat_info().into());
    }
}

// ---- Themes and language ----

thread_local! {
    /// The ids behind the names in the list, in its order.
    static THEME_IDS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The list of themes, with the one in use (a theme from a link comes last).
fn show_theme_choices(app: &App) {
    let config = settings::get();
    let shown = themes::resolve(&config.theme);
    let list = themes::choices(&shown);
    let mut names: Vec<SharedString> = list.iter().map(|t| SharedString::from(t.name.as_str())).collect();
    let mut index = list.iter().position(|t| t.id == shown).unwrap_or(0) as i32;
    THEME_IDS.with(|ids| *ids.borrow_mut() = list.into_iter().map(|t| t.id).collect());
    if shown.starts_with(themes::URL_PREFIX) {
        let name = serde_json::from_str::<serde_json::Value>(&config.theme_json).ok().and_then(|j| j["name"].as_str().map(str::to_owned)).unwrap_or_else(|| tr("Tema do link"));
        names.push(name.into());
        index = names.len() as i32 - 1;
    }
    app.set_theme_names(model_of(names));
    app.set_theme_index(index);
}

fn apply_theme(id: &str, json: &str) {
    let Some(app) = app() else { return };
    let id = themes::resolve(id);
    let p = themes::palette_for(&id, json);
    let t = app.global::<crate::Theme>();
    t.set_bg(p.bg);
    t.set_panel(p.panel);
    t.set_raised(p.raised);
    t.set_hover(p.hover);
    t.set_accent(p.accent);
    t.set_accent_text(p.accent_text);
    t.set_text(p.text);
    t.set_dim(p.dim);
    t.set_good(p.good);
    t.set_warn(p.warn);
    t.set_overlay(p.overlay);
    t.set_radius(p.radius);
    t.set_curtain(p.curtain);
    t.set_seat(p.seat);
    t.set_stage(p.stage);
    t.set_light(p.light);
    let art = crate::seasons::art(&id);
    t.set_seasonal(art.is_some());
    // None: the drawings leave the memory.
    let art = art.unwrap_or_default();
    t.set_lights(art.lights);
    t.set_lights_right(art.lights_right);
    t.set_texture(art.texture);
    t.set_scene(art.scene);
    t.set_logo(art.logo);
    window_theme(&app, p.light);
}

/// The window's title bar follows the theme: dark, in the page's own color
/// (Windows draws it white otherwise). False while the window does not exist yet.
pub fn window_theme(app: &crate::App, light: bool) -> bool {
    use slint::winit_030::{winit, WinitWindowAccessor};
    let bg = app.global::<crate::Theme>().get_bg();
    app.window().with_winit_window(|w: &winit::window::Window| {
        w.set_theme(Some(if light { winit::window::Theme::Light } else { winit::window::Theme::Dark }));
        #[cfg(windows)]
        {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let Ok(handle) = w.window_handle() else { return };
            let RawWindowHandle::Win32(win32) = handle.as_raw() else { return };
            let hwnd = win32.hwnd.get() as *mut std::ffi::c_void;
            type SetAttribute = unsafe extern "system" fn(*mut std::ffi::c_void, u32, *const std::ffi::c_void, u32) -> i32;
            // SAFETY: dwmapi's documented signature; the values outlive the calls.
            unsafe {
                let Ok(dwm) = libloading::Library::new("dwmapi.dll") else { return };
                let Ok(set) = dwm.get::<SetAttribute>(b"DwmSetWindowAttribute\0") else { return };
                // DWMWA_USE_IMMERSIVE_DARK_MODE
                let dark: i32 = if light { 0 } else { 1 };
                set(hwnd, 20, &dark as *const i32 as *const _, 4);
                // DWMWA_CAPTION_COLOR (Windows 11), a COLORREF: 0x00BBGGRR.
                let caption: u32 = u32::from(bg.red()) | (u32::from(bg.green()) << 8) | (u32::from(bg.blue()) << 16);
                set(hwnd, 35, &caption as *const u32 as *const _, 4);
            }
        }
    })
    .is_some()
}

/// The theme also goes to the account (interfaceTheme), as on the web and TV.
fn theme_to_account(id: &str) {
    LAST_ACCOUNT_THEME.with(|l| *l.borrow_mut() = Some(id.to_owned()));
    let value = if id.is_empty() { serde_json::Value::Null } else { id.into() };
    backend::update_settings(serde_json::json!({ "interfaceTheme": value }));
}

pub fn set_theme(index: i32) {
    // Past the list: the theme from a link, already in use.
    let Some(id) = THEME_IDS.with(|ids| ids.borrow().get(index.max(0) as usize).cloned()) else { return };
    settings::update(|s| {
        s.theme = id.clone();
        s.theme_json.clear();
    });
    apply_theme(&id, "");
    theme_to_account(&id);
    if let Some(app) = app() {
        show_theme_choices(&app);
    }
}

pub fn load_theme_link(url: &str) {
    let url = url.trim().to_owned();
    if url.is_empty() {
        return;
    }
    toast(&tr("Carregando o tema…"));
    crate::runtime().spawn(async move {
        let result = themes::fetch_link(&url).await;
        let _ = slint::invoke_from_event_loop(move || match result {
            Ok((name, json)) => {
                let id = format!("{}{url}", themes::URL_PREFIX);
                settings::update(|s| {
                    s.theme = id.clone();
                    s.theme_json = json.clone();
                });
                apply_theme(&id, &json);
                theme_to_account(&id);
                if let Some(app) = app() {
                    show_theme_choices(&app);
                }
                toast(&trf("Tema \"{}\" aplicado.", &[&name]));
            }
            Err(e) => toast(&trf("Não deu para usar o tema: {}", &[&e])),
        });
    });
}

thread_local! {
    static LAST_ACCOUNT_THEME: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The account's settings changed: a theme chosen on another device is followed.
pub fn account_changed() {
    subtitle_style_to_ui();
    crate::player::apply_subtitle_style();
    let ctx = backend::view("ctx");
    let theme = ctx["settingsAll"]["interfaceTheme"].as_str().unwrap_or("").to_owned();
    let last = LAST_ACCOUNT_THEME.with(|l| l.borrow().clone());
    match last {
        None => {
            LAST_ACCOUNT_THEME.with(|l| *l.borrow_mut() = Some(theme.clone()));
            // An account without a theme yet takes this PC's.
            if theme.is_empty() && !settings::get().theme.is_empty() {
                theme_to_account(&settings::get().theme);
            } else if !theme.is_empty() {
                follow_account_theme(&theme);
            }
        }
        Some(last) if last != theme => {
            LAST_ACCOUNT_THEME.with(|l| *l.borrow_mut() = Some(theme.clone()));
            follow_account_theme(&theme);
        }
        _ => {}
    }
}

/// A theme chosen on another device.
fn follow_account_theme(id: &str) {
    if id == settings::get().theme {
        return;
    }
    if themes::built_in().iter().any(|t| t.id == id) {
        settings::update(|s| {
            s.theme = id.to_owned();
            s.theme_json.clear();
        });
        apply_theme(id, "");
        if let Some(app) = app() {
            show_theme_choices(&app);
        }
    } else if let Some(url) = id.strip_prefix(themes::URL_PREFIX) {
        load_theme_link(url);
    } else if id.is_empty() {
        settings::update(|s| s.theme.clear());
        apply_theme("", "");
        if let Some(app) = app() {
            show_theme_choices(&app);
        }
    }
}

pub fn set_language(index: i32) {
    let code = LANGUAGES.get(index.max(0) as usize).map(|(k, _)| *k).unwrap_or("");
    settings::update(|s| s.language = code.to_owned());
    crate::i18n::apply(code);
    // Lists made in Rust are filled again in the new language.
    if let Some(app) = app() {
        init(&app);
        crate::screens::init(&app);
        // A combo box keeps its shown text until its index changes.
        let sort = app.get_default_sort();
        app.set_default_sort(-1);
        app.set_default_sort(sort);
    }
}

// ---- Shortcuts, video ----

pub fn set_shortcut(index: i32, text: &str) {
    let Some((action, _)) = crate::shortcuts::ACTIONS.get(index.max(0) as usize) else { return };
    if crate::shortcuts::reserved(text) {
        toast(&tr("Essa tecla é reservada (Esc e Backspace saem do player)."));
        return;
    }
    crate::shortcuts::set(action, text);
    refresh_settings();
}

pub fn reset_shortcuts() {
    crate::shortcuts::reset();
    refresh_settings();
}

pub fn set_tone_mapping(index: i32) {
    let mode = TONE_MAPPINGS.get(index.max(0) as usize).map(|(k, _)| *k).unwrap_or("auto");
    settings::update(|s| s.tone_mapping = mode.to_owned());
    crate::player::set_tone_mapping(mode);
    refresh_settings();
}

pub fn set_hdr_passthrough(on: bool) {
    settings::update(|s| s.hdr_passthrough = on);
    crate::player::set_hdr_passthrough(on);
    refresh_settings();
}

// ---- Lists ----

fn list_chips(selected: usize) -> Vec<Choice> {
    let lists = lists::load();
    LIST_LABELS
        .iter()
        .enumerate()
        .map(|(i, (key, label))| {
            // A count only when there is something to count.
            let n = if key.is_empty() { 0 } else { lists.get(key).len() };
            let count = if n == 0 { String::new() } else { format!(" ({n})") };
            Choice { label: format!("{}{count}", tr(label)).into(), selected: i == selected }
        })
        .collect()
}

pub fn library_list_select(index: i32) {
    x(|x| x.list = index.clamp(0, 3) as usize);
    crate::screens::refresh_library();
}

/// Shows a custom list in the library page instead of the library; false for the library itself.
pub fn show_list(app: &App) -> bool {
    let selected = x(|x| x.list);
    app.set_library_lists(model_of(list_chips(selected)));
    app.set_library_list(selected as i32);
    if selected == 0 {
        return false;
    }
    let key = LIST_LABELS[selected].0;
    let items: Vec<Item> = lists::load().get(key).iter().map(|e| plain_item(&e.id, &e.kind, &e.name, e.poster.as_deref().unwrap_or(""), "")).collect();
    app.set_library_types(model_of(vec![]));
    app.set_library(model_of(items));
    true
}

pub fn detail_lists(app: &App, id: &str) {
    let lists = lists::load();
    app.set_detail_favorite(lists.contains("favorites", id));
    app.set_detail_rewatch(lists.contains("rewatch", id));
    app.set_detail_abandoned(lists.contains("abandoned", id));
}

pub fn toggle_list(list: &str) {
    let (kind, id, name, _, _) = crate::screens::detail_meta();
    if id.is_empty() {
        return;
    }
    let poster = backend::view("meta_details")["meta"]["poster"].as_str().map(str::to_owned);
    let entry = lists::Entry { id: id.clone(), kind, name, poster, added_at: crate::store::now() * 1000 };
    let after = lists::toggle(list, entry);
    if let Some(app) = app() {
        detail_lists(&app, &id);
    }
    if after.contains(list, &id) {
        let label = LIST_LABELS.iter().find(|(k, _)| *k == list).map(|(_, l)| tr(l)).unwrap_or_default();
        toast(&trf("Adicionado a {}.", &[&label]));
    }
    // "Gave up" changes the recommendations.
    x(|x| x.picks_at = None);
}

// ---- Recommendations, similar, director ----

/// The home's rows of the person's own: for you, favorites, watch again.
pub fn refresh_picks(force: bool) {
    let fresh = x(|x| x.picks_at.is_some_and(|t| t.elapsed() < Duration::from_secs(600)));
    show_picks();
    if fresh && !force {
        return;
    }
    x(|x| x.picks_at = Some(Instant::now()));
    let items = backend::library_entries();
    crate::runtime().spawn(async move {
        let picks = taste::recommend(items, 20).await;
        let _ = slint::invoke_from_event_loop(move || {
            x(|x| x.picks = picks);
            show_picks();
        });
    });
}

fn show_picks() {
    let Some(app) = app() else { return };
    let mut rows = Vec::new();
    let picks = x(|x| x.picks.clone());
    if !picks.is_empty() {
        rows.push(row(&tr("Recomendados para você"), picks.iter().map(pick_item).collect()));
    }
    let lists = lists::load();
    for (key, label) in [("favorites", "Favoritos"), ("rewatch", "Assistir novamente")] {
        let entries = lists.get(key);
        if !entries.is_empty() {
            rows.push(row(&tr(label), entries.iter().map(|e| plain_item(&e.id, &e.kind, &e.name, e.poster.as_deref().unwrap_or(""), "")).collect()));
        }
    }
    app.set_home_picks(model_of(rows));
}

/// The franchise, "Similar titles" and "More from <director>" on a details page.
pub fn detail_rows(kind: &str, id: &str) {
    let (kind, id) = (kind.to_owned(), id.to_owned());
    let items = backend::library_entries();
    crate::runtime().spawn(async move {
        let film = kind == "movie";
        let (similar, director, franchise) = tokio::join!(
            taste::similar(&kind, &id, items.clone(), 12),
            async { if film { taste::more_from_director(&id, items.clone(), 20).await } else { (None, vec![]) } },
            async { if film { taste::franchise(&id, items.clone()).await } else { vec![] } },
        );
        let _ = slint::invoke_from_event_loop(move || {
            let Some(app) = app() else { return };
            if crate::screens::detail_meta().1 != id {
                return;
            }
            let mut rows = Vec::new();
            if !franchise.is_empty() {
                rows.push(row(&tr("Da mesma franquia"), franchise.iter().map(pick_item).collect()));
            }
            if !similar.is_empty() {
                rows.push(row(&tr("Títulos parecidos"), similar.iter().map(pick_item).collect()));
            }
            if let (Some(name), false) = (director.0, director.1.is_empty()) {
                rows.push(row(&trf("Mais de {}", &[&name]), director.1.iter().map(pick_item).collect()));
            }
            app.set_detail_rows(model_of(rows));
        });
    });
}

// ---- Statistics ----

fn type_label(kind: &str) -> String {
    tr(match kind {
        "movie" => "Filmes",
        "series" => "Séries",
        "tv" => "TV",
        _ => "Outros",
    })
}

pub fn show_stats() {
    let Some(app) = app() else { return };
    let items = backend::library_entries();
    let data = stats::compute(&items, crate::store::now() as i64);
    let number = |label: &str, value: String| Bar2 { label: tr(label).into(), value: 0.0, detail: value.into() };
    app.set_stats_numbers(model_of(vec![
        number("Horas assistidas", stats::format_hours(data.hours)),
        number("Títulos", data.titles.to_string()),
        number("Terminados", data.completed.to_string()),
        number("Neste ano", data.this_year.to_string()),
    ]));
    const MONTHS: [&str; 12] = ["jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez"];
    const MONTHS_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let top = data.months.iter().map(|m| m.hours).fold(0.0, f64::max).max(0.01);
    app.set_stats_months(model_of(
        data.months
            .iter()
            .map(|m| Bar2 {
                label: (if crate::i18n::english() { MONTHS_EN } else { MONTHS })[(m.month as usize).clamp(1, 12) - 1].into(),
                value: (m.hours / top) as f32,
                detail: if m.hours > 0.0 { stats::format_hours(m.hours).into() } else { SharedString::default() },
            })
            .collect(),
    ));
    let most = data.by_type.iter().map(|t| t.2).fold(0.0, f64::max).max(0.01);
    app.set_stats_types(model_of(
        data.by_type
            .iter()
            .map(|(kind, titles, hours)| Bar2 { label: type_label(kind).into(), value: (hours / most) as f32, detail: format!("{titles} · {}", stats::format_hours(*hours)).into() })
            .collect(),
    ));
    let top_items: Vec<Item> = data.top.iter().map(|e| plain_item(&e.id, &e.kind, &e.name, e.poster.as_deref().unwrap_or(""), &stats::format_hours(e.watched_ms as f64 / 3_600_000.0))).collect();
    app.set_stats_top(model_of(if top_items.is_empty() { vec![] } else { vec![row(&tr("Mais assistidos"), top_items)] }));
}

// ---- Subtitle look (the account's: the same on the TV, web and phone) ----

/// Size and height in %, colours as "#RRGGBBAA".
pub struct SubtitleStyle {
    pub size: i64,
    pub offset: i64,
    pub text: String,
    pub background: String,
    pub outline: String,
}

pub fn subtitle_style() -> SubtitleStyle {
    let ctx = backend::view("ctx");
    let s = &ctx["settingsAll"];
    let text = |key: &str, default: &str| s[key].as_str().unwrap_or(default).to_owned();
    SubtitleStyle {
        size: s["subtitlesSize"].as_i64().unwrap_or(100),
        offset: s["subtitlesOffset"].as_i64().unwrap_or(5),
        text: text("subtitlesTextColor", "#FFFFFFFF"),
        background: text("subtitlesBackgroundColor", "#00000000"),
        outline: text("subtitlesOutlineColor", "#000000FF"),
    }
}

const TEXT_COLORS: [(&str, &str); 6] =
    [("#FFFFFFFF", "Branco"), ("#FFFF00FF", "Amarelo"), ("#00FFFFFF", "Ciano"), ("#00FF00FF", "Verde"), ("#FF8800FF", "Laranja"), ("#000000FF", "Preto")];
const BACKGROUND_COLORS: [(&str, &str); 4] =
    [("#00000000", "Nenhum"), ("#00000080", "Preto translúcido"), ("#000000FF", "Preto"), ("#FFFFFF80", "Branco translúcido")];
const OUTLINE_COLORS: [(&str, &str); 3] = [("#000000FF", "Preto"), ("#00000000", "Nenhum"), ("#FFFFFFFF", "Branco")];

fn colors(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        "background" => &BACKGROUND_COLORS,
        "outline" => &OUTLINE_COLORS,
        _ => &TEXT_COLORS,
    }
}

/// "#rgb…" in any case, with or without alpha, as "#RRGGBBAA".
fn full_color(value: &str) -> String {
    let hex = value.trim().to_ascii_uppercase();
    if hex.len() == 7 { format!("{hex}FF") } else { hex }
}

fn slint_color(value: &str) -> slint::Color {
    let hex = full_color(value);
    let byte = |i: usize| hex.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok()).unwrap_or(255);
    slint::Color::from_argb_u8(byte(7), byte(1), byte(3), byte(5))
}

/// The settings' subtitle rows and preview follow the account.
pub fn subtitle_style_to_ui() {
    let Some(app) = app() else { return };
    let style = subtitle_style();
    let names = |kind: &str, current: &str| {
        let list = colors(kind);
        let index = list.iter().position(|(v, _)| *v == full_color(current));
        let mut labels: Vec<SharedString> = list.iter().map(|(_, l)| SharedString::from(tr(l))).collect();
        // A colour chosen on another device that is not listed stays shown.
        if index.is_none() {
            labels.push(tr("Personalizada").into());
        }
        (slint::ModelRc::new(slint::VecModel::from(labels)), index.unwrap_or(list.len()) as i32)
    };
    let (text_names, text_index) = names("text", &style.text);
    let (back_names, back_index) = names("background", &style.background);
    let (outline_names, outline_index) = names("outline", &style.outline);
    app.set_sub_text_names(text_names);
    app.set_sub_text_index(text_index);
    app.set_sub_back_names(back_names);
    app.set_sub_back_index(back_index);
    app.set_sub_outline_names(outline_names);
    app.set_sub_outline_index(outline_index);
    app.set_sub_size(style.size as i32);
    app.set_sub_offset(style.offset as i32);
    app.set_sub_text_color(slint_color(&style.text));
    app.set_sub_back_color(slint_color(&style.background));
    app.set_sub_outline_color(slint_color(&style.outline));
}

pub fn set_sub_size(size: i32) {
    backend::update_settings(serde_json::json!({ "subtitlesSize": size.clamp(25, 400) }));
}

pub fn set_sub_offset(offset: i32) {
    backend::update_settings(serde_json::json!({ "subtitlesOffset": offset.clamp(0, 100) }));
}

/// A colour picked in one of the three lists ("text", "background", "outline").
pub fn set_sub_color(kind: &str, index: i32) {
    let Some((value, _)) = colors(kind).get(index.max(0) as usize) else { return };
    let key = match kind {
        "background" => "subtitlesBackgroundColor",
        "outline" => "subtitlesOutlineColor",
        _ => "subtitlesTextColor",
    };
    let mut changes = serde_json::Map::new();
    changes.insert(key.to_owned(), serde_json::Value::from(*value));
    backend::update_settings(serde_json::Value::Object(changes));
}
