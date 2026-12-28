//! Playback: what to play (a details page's source, the next episode, a
//! magnet, a file), mpv, the torrent engine, progress back to the account,
//! subtitles in time, tracks, the mini player and picture-in-picture.

use crate::i18n::{tr, trf};
use crate::screens::{self, app, toast};
use crate::segments::{self, Segment};
use crate::subtitles::{self, Candidate, Synced};
use crate::{backend, faces, frames, integrations, intro, languages, mpv::Mpv, settings, torrent, xray, App, Track};
use serde_json::Value;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The playback the background work belongs to; older results are dropped.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub enum Direct {
    Url(String),
    Torrent(librqbit::AddTorrent<'static>),
}

#[derive(Default)]
struct Subs {
    candidates: Arc<Mutex<Vec<Candidate>>>,
    request: Option<tokio::sync::watch::Sender<Option<String>>>,
    synced: Vec<Synced>,
    unsynced: Vec<Candidate>,
    /// The candidates are offered as they are, for the languages with none in sync:
    /// while the speech is still being measured (after a while), when it cannot be,
    /// and once the check is over.
    no_speech: bool,
    status: String,
    lang: String,
    chosen: String,
    user_chose: bool,
    added: HashMap<String, i64>,
    started: bool,
}

#[derive(Default)]
struct Play {
    /// The source's name and description (to mark it when it is not ready).
    source: Option<(String, String)>,
    length_checked: bool,
    active: bool,
    mini: bool,
    pip: bool,
    fullscreen: bool,
    from_core: bool,
    url: String,
    torrent: Option<usize>,
    video_id: Option<String>,
    filename: Option<String>,
    title: String,
    loaded: bool,
    load_started: Option<Instant>,
    last_report: Option<Instant>,
    reported_paused: Option<bool>,
    /// Since when it plays without a pause, until its first save.
    playing_since: Option<Instant>,
    saved_early: bool,
    /// The torrent's first look, the last one and the bytes it sent (see `sends_nothing`).
    sending: Option<(Instant, Instant, f64)>,
    told_dead: bool,
    ended: bool,
    speed: Option<settings::SpeedSession>,
    buffering: bool,
    next_title: String,
    has_next: bool,
    subs: Subs,
    saved_geometry: Option<(slint::PhysicalPosition, slint::PhysicalSize)>,
    controls_until: Option<Instant>,
    tracks_checked: Option<Instant>,
    track_list: String,
    /// Skip segments (ms): from the core's intro, this PC's marks and the services.
    segments: Vec<Segment>,
    core_segments: Vec<Segment>,
    remote_segments: Vec<Segment>,
    /// The intro this app heard, when nobody else knows it.
    heard_segments: Vec<Segment>,
    /// What the services answered is in (`remote_segments`).
    segments_asked: bool,
    intro_started: bool,
    mark_starts: HashMap<String, f64>,
    segments_started: bool,
    /// The details page source playing, and the ones that failed before it.
    source_at: Option<(usize, usize)>,
    tried: Vec<(usize, usize)>,
    /// The title (for per-title languages, X-Ray, AI subtitles).
    meta: Meta,
    prefs_applied: bool,
    ai_status: String,
    tech_checked: Option<Instant>,
    strip_until: Option<Instant>,
    strip_center: f64,
    /// The arrows paused the video to choose a scene: whether it was playing.
    choosing: Option<bool>,
    preview_at: Option<f64>,
    frames_started: bool,
    xray: XrayState,
    live: bool,
}

#[derive(Default, Clone)]
struct Meta {
    id: String,
    kind: String,
    name: String,
    genres: Vec<String>,
    billing: Vec<String>,
}

#[derive(Default)]
struct XrayState {
    cast: Vec<xray::Member>,
    loading: bool,
    loaded: bool,
    /// Second of the video whose faces were asked for, and the answer.
    asked: Option<u64>,
    scene: Vec<usize>,
    paused_since: Option<Instant>,
    playing_since: Option<Instant>,
    animation: bool,
}

thread_local! {
    static P: RefCell<Play> = RefCell::new(Play::default());
    static MPV: RefCell<Option<Rc<Mpv>>> = const { RefCell::new(None) };
}

fn p<T>(f: impl FnOnce(&mut Play) -> T) -> T {
    P.with(|p| f(&mut p.borrow_mut()))
}

pub fn mpv() -> Option<Rc<Mpv>> {
    MPV.with(|m| m.borrow().clone())
}

pub fn active() -> bool {
    p(|p| p.active)
}

/// The current video has started (until then the screen stays black, not on
/// the previous video's last frame).
pub fn loaded() -> bool {
    p(|p| p.loaded)
}

pub fn mini() -> bool {
    p(|p| p.active && p.mini)
}

/// The shaders folder: next to the program, or the project's while developing.
fn shaders_dir() -> PathBuf {
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("shaders").join("anime4k")));
    match beside {
        Some(dir) if dir.is_dir() => dir,
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("shaders").join("anime4k"),
    }
}

fn anime4k_shaders(mode: &str) -> String {
    let list: &[&str] = match mode {
        "a" => &["Anime4K_Clamp_Highlights.glsl", "Anime4K_Restore_CNN_VL.glsl", "Anime4K_Upscale_CNN_x2_VL.glsl", "Anime4K_AutoDownscalePre_x2.glsl", "Anime4K_AutoDownscalePre_x4.glsl", "Anime4K_Upscale_CNN_x2_M.glsl"],
        "b" => &["Anime4K_Clamp_Highlights.glsl", "Anime4K_Restore_CNN_Soft_VL.glsl", "Anime4K_Upscale_CNN_x2_VL.glsl", "Anime4K_AutoDownscalePre_x2.glsl", "Anime4K_AutoDownscalePre_x4.glsl", "Anime4K_Upscale_CNN_x2_M.glsl"],
        "c" => &["Anime4K_Clamp_Highlights.glsl", "Anime4K_Upscale_Denoise_CNN_x2_VL.glsl", "Anime4K_AutoDownscalePre_x2.glsl", "Anime4K_AutoDownscalePre_x4.glsl", "Anime4K_Upscale_CNN_x2_M.glsl"],
        "a-fast" => &["Anime4K_Clamp_Highlights.glsl", "Anime4K_Restore_CNN_M.glsl", "Anime4K_Upscale_CNN_x2_M.glsl", "Anime4K_AutoDownscalePre_x2.glsl", "Anime4K_AutoDownscalePre_x4.glsl", "Anime4K_Upscale_CNN_x2_S.glsl"],
        "b-fast" => &["Anime4K_Clamp_Highlights.glsl", "Anime4K_Restore_CNN_Soft_M.glsl", "Anime4K_Upscale_CNN_x2_M.glsl", "Anime4K_AutoDownscalePre_x2.glsl", "Anime4K_AutoDownscalePre_x4.glsl", "Anime4K_Upscale_CNN_x2_S.glsl"],
        "c-fast" => &["Anime4K_Clamp_Highlights.glsl", "Anime4K_Upscale_Denoise_CNN_x2_M.glsl", "Anime4K_AutoDownscalePre_x2.glsl", "Anime4K_AutoDownscalePre_x4.glsl", "Anime4K_Upscale_CNN_x2_S.glsl"],
        _ => &[],
    };
    let dir = shaders_dir();
    let own = if settings::get().own_shaders { glsl_files(&own_shaders_dir()) } else { Vec::new() };
    let separator = if cfg!(windows) { ";" } else { ":" };
    list.iter().map(|f| dir.join(f)).chain(own).map(|f| f.to_string_lossy().into_owned()).collect::<Vec<_>>().join(separator)
}

/// Where the user puts shaders of their own; they run after Anime4K's.
fn own_shaders_dir() -> PathBuf {
    settings::data_dir().join("shaders")
}

/// The folder's shaders, by name: a number in front puts them in order.
fn glsl_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("glsl")) && path.is_file())
        .collect();
    files.sort();
    files
}

/// Turns the user's own shaders on or off; read from the folder each time.
pub fn set_own_shaders(on: bool) {
    if on {
        let _ = std::fs::create_dir_all(own_shaders_dir());
    }
    set_anime4k(&settings::get().anime4k);
}

/// mpv's unsharp mask: over 1 it draws halos around everything.
pub fn set_sharpness(level: &str) {
    if let Some(mpv) = mpv() {
        mpv.set_string("sharpen", match level {
            "light" => "0.25",
            "medium" => "0.5",
            "strong" => "1",
            _ => "0",
        });
    }
}

pub fn set_debanding(level: &str) {
    let Some(mpv) = mpv() else { return };
    mpv.set_string("deband", if level == "off" { "no" } else { "yes" });
    // mpv's own numbers are 1 pass and a threshold of 48; a second pass
    // reaches the wide steps of heavily compressed files.
    let (passes, threshold) = if level == "strong" { ("2", "64") } else { ("1", "48") };
    mpv.set_string("deband-iterations", passes);
    mpv.set_string("deband-threshold", threshold);
}

/// The player, as the old shell set it up (quality scaling, debanding,
/// hardware decoding, the user's mpv.conf in the data folder).
pub fn create() -> Result<Rc<Mpv>, String> {
    let config = settings::get();
    let dir = settings::data_dir();
    let log = std::env::var("STREMIO_MPV_LOG").unwrap_or_default();
    // Compiled video shaders kept between plays (the first video compiled them for nothing otherwise).
    let shader_cache = settings::cache_dir().join("mpv-shaders");
    let _ = std::fs::create_dir_all(&shader_cache);
    let mpv = Mpv::new(&[
        ("config", "yes"),
        ("config-dir", &dir.to_string_lossy()),
        ("hwdec", if config.hardware_decoding { "auto-safe" } else { "no" }),
        ("title", "Stremio"),
        ("audio-client-name", "Stremio"),
        ("keep-open", "yes"),
        ("idle", "yes"),
        ("cache", "yes"),
        ("demuxer-max-bytes", "96MiB"),
        ("demuxer-max-back-bytes", "32MiB"),
        ("scale", "spline36"),
        ("cscale", "spline36"),
        ("dscale", "mitchell"),
        ("deband", "yes"),
        ("dither-depth", "auto"),
        ("sub-auto", "no"),
        ("input-default-bindings", "no"),
        ("ytdl", "no"),
        ("log-file", &log),
        ("glsl-shaders", &anime4k_shaders(&config.anime4k)),
        ("gpu-shader-cache", "yes"),
        ("gpu-shader-cache-dir", &shader_cache.to_string_lossy()),
        ("tone-mapping", &config.tone_mapping),
        ("target-colorspace-hint", if config.hdr_passthrough { "yes" } else { "no" }),
    ])?;
    let mpv = Rc::new(mpv);
    MPV.with(|m| *m.borrow_mut() = Some(mpv.clone()));
    // Only what was changed here: the rest stays as the user's mpv.conf says.
    if config.sharpness != "off" {
        set_sharpness(&config.sharpness);
    }
    if config.debanding != "normal" {
        set_debanding(&config.debanding);
    }
    Ok(mpv)
}

/// "#RRGGBBAA" or "#RRGGBB" (the account's colours) to mpv's "#AARRGGBB".
fn mpv_color(color: &str) -> Option<String> {
    let hex = color.trim().trim_start_matches('#').to_ascii_uppercase();
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        8 => Some(format!("#{}{}", &hex[6..], &hex[..6])),
        6 => Some(format!("#FF{hex}")),
        _ => None,
    }
}

/// The account's subtitle size, height and colours (shared with the TV, web
/// and phone apps) on mpv's text subtitles. A visible background draws a box
/// behind the lines, in place of the outline.
pub fn apply_subtitle_style() {
    let Some(mpv) = mpv() else { return };
    let style = crate::extras::subtitle_style();
    mpv.set_string("sub-scale", &format!("{:.2}", style.size.clamp(25, 400) as f64 / 100.0));
    mpv.set_string("sub-pos", &(100 - style.offset.clamp(0, 100)).to_string());
    if let Some(text) = mpv_color(&style.text) {
        mpv.set_string("sub-color", &text);
    }
    let background = mpv_color(&style.background).filter(|c| !c.starts_with("#00"));
    mpv.set_string("sub-border-style", if background.is_some() { "opaque-box" } else { "outline-and-shadow" });
    if let Some(border) = background.or_else(|| mpv_color(&style.outline)) {
        mpv.set_string("sub-border-color", &border);
    }
}

pub fn set_anime4k(mode: &str) {
    if let Some(mpv) = mpv() {
        mpv.set_string("glsl-shaders", &anime4k_shaders(mode));
    }
}

pub fn set_tone_mapping(mode: &str) {
    if let Some(mpv) = mpv() {
        mpv.set_string("tone-mapping", mode);
    }
}

pub fn set_hdr_passthrough(on: bool) {
    if let Some(mpv) = mpv() {
        mpv.set_string("target-colorspace-hint", if on { "yes" } else { "no" });
    }
}

pub fn set_hardware_decoding(on: bool) {
    if let Some(mpv) = mpv() {
        mpv.set_string("hwdec", if on { "auto-safe" } else { "no" });
    }
}

// ---- Starting ----

/// Plays the details page's source at (group, index).
pub fn play_source(group: usize, index: usize) {
    play_source_after(group, index, vec![]);
}

fn play_source_after(group: usize, index: usize, tried: Vec<(usize, usize)>) {
    let video = backend::view("meta_details")["selectedVideoId"].as_str().map(str::to_owned);
    if let Err(e) = backend::play(group, index) {
        toast(&trf("Não foi possível tocar: {}", &[&e]));
        return;
    }
    crate::live::leave_channels();
    begin_core(video);
    p(|p| {
        p.source_at = Some((group, index));
        p.tried = tried;
    });
}

/// A source failed: the next one in the same language, when allowed (Settings).
fn fail(message: &str) {
    // Live TV: the channel's next programme.
    if p(|p| p.live) && crate::live::fallback() {
        settings::log(format!("[live] source failed ({message}); trying the channel's next one"));
        return;
    }
    let (source, mut tried, from_core) = p(|p| (p.source_at, p.tried.clone(), p.from_core));
    if let (Some(failed), true, true) = (source, from_core, settings::get().auto_fallback) {
        tried.push(failed);
        if tried.len() <= 5 {
            if let Some((group, index)) = screens::next_source(failed, &tried) {
                settings::log(format!("[player] source failed ({message}); trying the next one"));
                toast(&tr("A fonte falhou; tentando a próxima no mesmo idioma…"));
                play_source_after(group, index, tried);
                return;
            }
        }
    }
    show_error(message);
}

/// Whether `fail` would go on to another source.
fn has_next_source() -> bool {
    let (source, mut tried, from_core) = p(|p| (p.source_at, p.tried.clone(), p.from_core));
    let (Some(source), true, true) = (source, from_core, settings::get().auto_fallback) else { return false };
    tried.push(source);
    tried.len() <= 5 && screens::next_source(source, &tried).is_some()
}

/// A torrent whose peers send next to nothing: a film that starts takes 10-25 s,
/// and less than 3 MB in 45 s is not one that will. Asked at every tick.
fn sends_nothing(bytes_per_second: f64) -> bool {
    let now = Instant::now();
    p(|p| {
        let (since, last, received) = p.sending.unwrap_or((now, now, 0.0));
        let received = received + bytes_per_second * (now - last).as_secs_f64();
        p.sending = Some((since, now, received));
        received < 3e6 && now - since >= Duration::from_secs(45)
    })
}

/// Plays a live channel (Live TV page; CH+/CH− keep the channel row).
pub fn play_live(what: Direct, name: String, on_air: String) {
    let gen = open(&name, &on_air, false, None, None);
    p(|p| p.live = true);
    if let Some(app) = app() {
        app.set_channel_mode(true);
    }
    match what {
        Direct::Url(url) => load(gen, url, None, None),
        Direct::Torrent(add) => start_torrent(gen, add, None, vec![], None),
    }
}

/// Plays what the core's player has loaded (a source, the next episode).
fn begin_core(video: Option<String>) {
    let view = backend::view("player");
    let stream = &view["stream"];
    let shown_source = (stream["name"].as_str().unwrap_or("").to_owned(), stream["description"].as_str().unwrap_or("").to_owned());
    let kind = stream["kind"].as_str().unwrap_or("");
    let (title, mut detail) = screens::detail_labels(video.as_deref());
    let title = if title.is_empty() { view["title"].as_str().unwrap_or("Stremio").to_owned() } else { title };
    if detail.is_empty() {
        detail = stream["name"].as_str().unwrap_or("").replace('\n', " ");
    }
    let resume = match (view["timeOffset"].as_u64(), view["videoId"].as_str(), video.as_deref()) {
        (Some(offset), Some(v), Some(current)) if v == current && offset > 5000 => Some(offset),
        (Some(offset), None, _) if offset > 5000 => Some(offset),
        _ => None,
    };
    match kind {
        "torrent" => {
            let Some(source) = backend::player_torrent() else {
                toast(&crate::i18n::tr("Torrent sem informações suficientes."));
                return;
            };
            let gen = open(&title, &detail, true, video, source.file_name.clone());
            p(|p| p.source = Some(shown_source.clone()));
            set_loading_detail("Procurando pares do torrent…");
            let add = torrent::magnet(&source.info_hash, &source.trackers);
            start_torrent(gen, add, source.file_idx.map(|i| i as usize), source.trackers, resume);
        }
        "url" => match stream["url"].as_str() {
            Some(url) => {
                let gen = open(&title, &detail, true, video, None);
                p(|p| p.source = Some(shown_source.clone()));
                load(gen, url.to_owned(), None, resume);
            }
            None => toast(&crate::i18n::tr("Esta fonte não tem um endereço tocável.")),
        },
        _ => match stream["externalUrl"].as_str() {
            Some(url) => {
                integrations::open_in_browser(url);
                toast(&crate::i18n::tr("Aberto no navegador."));
            }
            None => toast(&crate::i18n::tr("Este tipo de fonte não é suportado.")),
        },
    }
}

/// A magnet, a .torrent, a link or a file, outside the catalog.
pub fn play_direct(what: Direct, title: String) {
    crate::live::leave_channels();
    match what {
        Direct::Url(url) => {
            let gen = open(&title, "", false, None, None);
            load(gen, url, None, None);
        }
        Direct::Torrent(add) => {
            let gen = open(&title, "", false, None, None);
            set_loading_detail("Procurando pares do torrent…");
            start_torrent(gen, add, None, vec![], None);
        }
    }
}

fn start_torrent(gen: u64, add: librqbit::AddTorrent<'static>, file: Option<usize>, trackers: Vec<String>, resume: Option<u64>) {
    crate::runtime().spawn(async move {
        let result = torrent::play(add, file, trackers).await;
        let _ = slint::invoke_from_event_loop(move || match result {
            Ok(playing) => {
                if GENERATION.load(Ordering::SeqCst) != gen {
                    crate::runtime().spawn(torrent::stop(playing.id));
                    return;
                }
                p(|p| {
                    p.torrent = Some(playing.id);
                    if p.filename.is_none() {
                        p.filename = Some(playing.name.clone());
                    }
                });
                if !p(|p| p.from_core) {
                    if let Some(app) = app() {
                        app.set_media_title(playing.name.clone().into());
                    }
                }
                load(gen, playing.url, Some(playing.id), resume);
            }
            Err(e) => {
                crate::settings::log(format!("[torrent] {e}"));
                if GENERATION.load(Ordering::SeqCst) == gen {
                    fail(&trf("Não foi possível abrir o torrent: {}", &[&e]));
                }
            }
        });
    });
}

/// Opens the player screen for a new playback; returns its generation.
fn open(title: &str, detail: &str, from_core: bool, video: Option<String>, filename: Option<String>) -> u64 {
    stop_current(false);
    let gen = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    p(|p| {
        let (mini, pip, fullscreen, geometry) = (p.mini, p.pip, p.fullscreen, p.saved_geometry.take());
        *p = Play {
            active: true,
            mini: mini && p.active,
            pip,
            fullscreen,
            saved_geometry: geometry,
            from_core,
            video_id: video.clone(),
            filename,
            title: title.to_owned(),
            speed: Some(settings::SpeedSession::new()),
            controls_until: Some(Instant::now() + Duration::from_secs(3)),
            ..Default::default()
        };
    });
    let meta = if from_core { current_meta() } else { Meta::default() };
    p(|p| {
        p.meta = meta;
        p.choosing = None;
        p.strip_until = None;
    });
    frames::stop();
    if let Some(app) = app() {
        app.set_media_title(title.into());
        app.set_media_detail(detail.into());
        app.set_player_error("".into());
        app.set_skip_label("".into());
        app.set_at_credits(false);
        app.set_loop_a(-1.0);
        app.set_loop_b(-1.0);
        app.set_preview_frame(slint::Image::default());
        app.set_strip_visible(false);
        app.set_ai_status("".into());
        app.set_ai_available(false);
        app.set_xray_visible(false);
        app.set_xray_people(ModelRc::new(VecModel::from(vec![])));
        app.set_channel_mode(crate::live::in_channel_mode() && !from_core);
        app.set_can_mark(video.as_deref().and_then(segments::parse_episode).is_some());
        app.set_seek_step(settings::get().seek_step.clamp(1, 30) as i32);
        app.set_loading(true);
        app.set_loading_detail("".into());
        app.set_position(0.0);
        app.set_duration(0.0);
        app.set_buffered(0.0);
        app.set_skip_intro(false);
        app.set_next_available(false);
        app.set_menu(0);
        app.set_audio_tracks(ModelRc::new(VecModel::from(vec![])));
        app.set_subtitle_languages(ModelRc::new(VecModel::from(vec![])));
        app.set_subtitle_tracks(ModelRc::new(VecModel::from(vec![])));
        app.set_subtitle_status("".into());
        app.set_subtitle_delay(0.0);
        app.set_speed_value(1.0);
        app.set_mini(p(|p| p.mini));
        app.set_playing(true);
        app.window().request_redraw();
    }
    integrations::discord_watching(title, if detail.is_empty() { "Assistindo" } else { detail });
    if from_core {
        on_player_state();
    }
    gen
}

fn load(gen: u64, url: String, torrent: Option<usize>, resume: Option<u64>) {
    load_when_ready(gen, url, torrent, resume, Instant::now());
}

/// mpv's render context is made on the first frame drawn with the player open
/// (see main.rs); a file opened before that would play without picture. Waits
/// for it, at most a few seconds (a hidden window draws nothing).
fn load_when_ready(gen: u64, url: String, torrent: Option<usize>, resume: Option<u64>, asked: Instant) {
    if GENERATION.load(Ordering::SeqCst) != gen {
        return;
    }
    if !crate::video_ready() && asked.elapsed() < Duration::from_secs(3) {
        if let Some(app) = app() {
            app.window().request_redraw();
        }
        slint::Timer::single_shot(Duration::from_millis(16), move || load_when_ready(gen, url, torrent, resume, asked));
        return;
    }
    let Some(mpv) = mpv() else { return };
    mpv.set_string("start", &resume.map(|ms| format!("{:.1}", ms as f64 / 1000.0)).unwrap_or_else(|| "none".into()));
    mpv.set_string("speed", "1");
    mpv.set_string("sub-delay", "0");
    apply_subtitle_style();
    mpv.set_string("ab-loop-a", "no");
    mpv.set_string("ab-loop-b", "no");
    mpv.set_flag("pause", false);
    let cache = settings::get().cache_mib.clamp(32, 512);
    mpv.set_string("demuxer-max-bytes", &format!("{}MiB", cache - cache / 4));
    mpv.set_string("demuxer-max-back-bytes", &format!("{}MiB", cache / 4));
    mpv.command(&["loadfile", &url, "replace"]);
    p(|p| {
        p.url = url;
        p.torrent = torrent.or(p.torrent);
        p.load_started = Some(Instant::now());
    });
    set_loading_detail(&if torrent.is_some() { tr("Baixando o começo do vídeo…") } else { tr("Conectando ao servidor do vídeo…") });
}

fn set_loading_detail(text: &str) {
    if let Some(app) = app() {
        app.set_loading_detail(text.into());
    }
}

fn show_error(message: &str) {
    if let Some(app) = app() {
        app.set_player_error(message.into());
        app.set_loading(false);
    }
}

// ---- Core player state ----

pub fn on_player_state() {
    if !active() {
        return;
    }
    let view = backend::view("player");
    if view.is_null() {
        return;
    }
    let next_title = view["nextVideo"]["title"].as_str().unwrap_or("").to_owned();
    let has_next = view["hasNextStream"].as_bool().unwrap_or(false) && view["nextVideo"].is_object();
    let mut core_segments = Vec::new();
    for (key, kind) in [("intro", "intro"), ("outro", "outro")] {
        if let Some(i) = view["introOutro"][key].as_object() {
            if let (Some(from), Some(to)) = (i.get("from").and_then(Value::as_f64), i.get("to").and_then(Value::as_f64)) {
                core_segments.push(Segment { kind: kind.into(), start: from, end: to });
            }
        }
    }
    let candidates: Vec<Candidate> = view["subtitles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some(Candidate {
                id: s["id"].as_str()?.to_owned(),
                lang: s["lang"].as_str().unwrap_or("").to_owned(),
                url: s["url"].as_str()?.to_owned(),
                origin: s["origin"].as_str().unwrap_or("Addon").to_owned(),
            })
        })
        .collect();
    let shared = p(|p| {
        p.next_title = next_title.clone();
        p.has_next = has_next;
        p.core_segments = core_segments;
        p.subs.candidates.clone()
    });
    *shared.lock().unwrap() = candidates;
    if let Some(app) = app() {
        app.set_next_available(has_next);
        app.set_next_title(next_title.into());
    }
}

pub fn play_next() {
    let next = backend::view("player")["nextVideo"]["id"].as_str().map(str::to_owned);
    report_progress(true);
    match backend::play_next() {
        Ok(()) => begin_core(next),
        Err(e) => toast(&trf("Sem próximo episódio: {}", &[&e])),
    }
}

fn report_progress(force: bool) {
    let Some(mpv) = mpv() else { return };
    let (from_core, loaded, last) = p(|p| (p.from_core, p.loaded, p.last_report));
    if !from_core || !loaded {
        return;
    }
    if !force && last.map(|l| l.elapsed() < Duration::from_secs(5)).unwrap_or(false) {
        return;
    }
    let position = mpv.get_f64("time-pos").unwrap_or(0.0);
    let duration = mpv.get_f64("duration").unwrap_or(0.0);
    if duration > 0.0 {
        backend::time_changed((position * 1000.0) as u64, (duration * 1000.0) as u64);
        p(|p| p.last_report = Some(Instant::now()));
    }
}

// ---- Every 250 ms ----

pub fn tick() {
    if !active() {
        return;
    }
    let (Some(mpv), Some(app)) = (mpv(), app()) else { return };
    let position = mpv.get_f64("time-pos").unwrap_or(0.0);
    let duration = mpv.get_f64("duration").unwrap_or(0.0);
    let paused = mpv.get_flag("pause").unwrap_or(false);
    let for_cache = mpv.get_flag("paused-for-cache").unwrap_or(false);
    let idle = mpv.get_flag("idle-active").unwrap_or(true);
    let seeking = mpv.get_flag("seeking").unwrap_or(false);
    let loaded = duration > 0.0;
    app.set_position(position as f32);
    app.set_duration(duration as f32);
    let ends = if loaded && !p(|p| p.live) && !app.get_channel_mode() {
        crate::ends_at((duration - position) / mpv.get_f64("speed").filter(|s| *s > 0.0).unwrap_or(1.0))
    } else {
        String::new()
    };
    app.set_ends_at(ends.into());
    app.set_paused(paused);
    app.set_buffered(mpv.get_f64("demuxer-cache-time").unwrap_or(0.0) as f32);
    app.set_volume(mpv.get_f64("volume").unwrap_or(100.0) as f32);
    app.set_muted(mpv.get_flag("mute").unwrap_or(false));
    app.set_loading(app.get_player_error().is_empty() && (!loaded || for_cache || (seeking && for_cache)));
    // A paused video still gets new frames (seeking, frame stepping).
    app.window().request_redraw();
    let awake = p(|p| p.controls_until.map(|t| Instant::now() < t).unwrap_or(false));
    app.set_controls_awake(awake);

    let (was_loaded, torrent, load_started, url, from_core) = p(|p| (p.loaded, p.torrent, p.load_started, p.url.clone(), p.from_core));
    if loaded && !was_loaded {
        p(|p| p.loaded = true);
        set_loading_detail("");
    }
    // mpv went back to idle without ever opening the file: it failed.
    if idle && !loaded && !was_loaded && load_started.map(|t| t.elapsed() > Duration::from_millis(1500)).unwrap_or(false) && !url.is_empty() {
        p(|p| p.load_started = None);
        fail(&tr("Não foi possível abrir este vídeo. Tente outra fonte."));
        return;
    }

    // What arrives, for the internet speed and the loading message.
    if let Some(id) = torrent {
        if let Some(reason) = torrent::failure(id) {
            crate::settings::log(format!("[torrent] {reason}"));
            p(|p| p.torrent = None);
            crate::runtime().spawn(torrent::stop(id));
            mpv.command(&["stop"]);
            fail(&reason);
            return;
        }
        if let Some((bytes_per_second, peers)) = torrent::stats(id) {
            p(|p| p.speed.as_mut().map(|s| s.record(bytes_per_second)));
            if !loaded || for_cache {
                set_loading_detail(&trf("{} pares · {} MB/s", &[&peers.to_string(), &format!("{:.1}", bytes_per_second / 1e6)]));
            }
        }
        if !loaded && !was_loaded && sends_nothing(torrent::stats(id).map_or(0.0, |(speed, _)| speed)) {
            let message = tr("Quem compartilha esta fonte não está enviando quase nada. Escolha outra, com mais seeders.");
            if has_next_source() {
                p(|p| p.torrent = None);
                crate::runtime().spawn(torrent::stop(id));
                mpv.command(&["stop"]);
                fail(&message);
                return;
            }
            if !p(|p| std::mem::replace(&mut p.told_dead, true)) {
                toast(&message);
            }
        }
    } else if !loaded || for_cache {
        // A link: what has arrived so far.
        let speed = mpv.get_f64("cache-speed").unwrap_or(0.0);
        let cached = mpv.get_f64("demuxer-cache-duration").unwrap_or(0.0);
        if speed > 0.0 {
            set_loading_detail(&trf("Recebendo {} MB/s · {} s prontos", &[&format!("{:.1}", speed / 1e6), &format!("{cached:.0}")]));
        }
    }
    if loaded && torrent.is_none() {
        if let Some(speed) = mpv.get_f64("cache-speed") {
            p(|p| p.speed.as_mut().map(|s| s.record(speed)));
        }
        // A link that stops to load: the internet is slower than its bitrate.
        let buffering = for_cache && !seeking && position > 3.0;
        if buffering && !p(|p| p.buffering) {
            let size = mpv.get_i64("file-size").unwrap_or(0) as f64;
            if size > 0.0 && duration > 0.0 {
                let bitrate = size * 8.0 / duration / 1e6;
                p(|p| p.speed.as_mut().map(|s| s.stalled(bitrate)));
            }
        }
        p(|p| p.buffering = buffering);
    }

    // Progress, pause and end, back to the account.
    if from_core && loaded {
        if p(|p| p.reported_paused) != Some(paused) {
            p(|p| p.reported_paused = Some(paused));
            backend::paused_changed(paused);
        }
        if !paused {
            report_progress(false);
        }
        // The core writes it down every 3 minutes, and when told that the film
        // plays: closed before that, it was not in "continue watching".
        if paused || for_cache {
            p(|p| p.playing_since = None);
        } else if p(|p| !p.saved_early && p.playing_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(10)) {
            p(|p| p.saved_early = true);
            report_progress(true);
            backend::paused_changed(false);
        }
    }
    if loaded && mpv.get_flag("eof-reached").unwrap_or(false) && !p(|p| std::mem::replace(&mut p.ended, true)) {
        if from_core {
            report_progress(true);
            backend::ended();
        }
        if p(|p| p.has_next) {
            play_next();
            return;
        }
        if p(|p| p.live) && crate::live::programme_ended() {
            return;
        }
    }

    // Recap, intro and credits
    let (list, has_next) = p(|p| {
        let local = p.video_id.as_deref().map(segments::local_marks).unwrap_or_default();
        p.segments = segments::merge(&[&local, &p.remote_segments, &p.core_segments, &p.heard_segments]);
        (p.segments.clone(), p.has_next)
    });
    match segments::offer_at(&list, position * 1000.0, has_next) {
        Some(segments::Offer::Skip { kind, .. }) => {
            app.set_skip_intro(true);
            app.set_skip_label(tr(match kind.as_str() {
                "recap" => "Pular resumo",
                "outro" => "Pular créditos",
                _ => "Pular abertura",
            }).into());
            app.set_at_credits(false);
        }
        Some(segments::Offer::Next) => {
            app.set_skip_intro(false);
            app.set_at_credits(true);
        }
        None => {
            app.set_skip_intro(false);
            app.set_at_credits(false);
        }
    }
    if loaded && !p(|p| std::mem::replace(&mut p.segments_started, true)) {
        start_segments(duration * 1000.0);
        let media = p(|p| crate::companion::media_url(&p.url).filter(|_| !p.live));
        app.set_ai_available(media.is_some());
    }
    if loaded && settings::get().scenes && !p(|p| std::mem::replace(&mut p.frames_started, true)) {
        start_frames(duration);
    }
    if loaded {
        let cached = mpv.get_f64("demuxer-cache-duration").unwrap_or(0.0);
        intro::playing_at(position, !for_cache && !seeking && cached >= 10.0);
        start_intro(position, duration);
    }
    if p(|p| p.strip_until.is_some_and(|t| Instant::now() > t)) {
        p(|p| p.strip_until = None);
        app.set_strip_visible(false);
    }
    if app.get_tech_visible() && p(|p| p.tech_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(1))) {
        p(|p| p.tech_checked = Some(Instant::now()));
        app.set_tech_info(tech_info(&mpv).into());
    }
    crate::party::tick();
    if loaded {
        xray_tick(paused, position, for_cache || seeking);
    }

    // A clip far shorter than the title (a debrid service's "not ready yet"
    // notice) is not the video: no next episode after it, and the source is
    // marked so another one is chosen. Not for a file or link opened by itself:
    // the title is then of whatever page was open before.
    if loaded && duration > 0.0 && !p(|p| std::mem::replace(&mut p.length_checked, true)) {
        let expected = screens::detail_runtime_ms().map(|ms| ms as f64 / 1000.0);
        if p(|p| p.from_core) && duration < 300.0 && expected.is_some_and(|e| e >= 900.0 && duration < e * 0.3) {
            if let Some((name, description)) = p(|p| p.source.clone()) {
                screens::mark_not_ready(&name, &description);
            }
            settings::log(format!("[player] {duration:.0} s clip for a {:.0} s title: a service notice", expected.unwrap_or(0.0)));
            p(|p| p.has_next = false);
            mpv.command(&["stop"]);
            fail(&tr("Esta fonte ainda não está pronta no serviço de debrid (veio só um aviso em vídeo). Escolha outra fonte."));
            return;
        }
    }

    // Subtitles start once the length is known.
    if loaded && !p(|p| std::mem::replace(&mut p.subs.started, true)) {
        start_subtitles((duration * 1000.0) as i64);
    }
    if p(|p| p.tracks_checked.map(|t| t.elapsed() > Duration::from_secs(1)).unwrap_or(true)) {
        p(|p| p.tracks_checked = Some(Instant::now()));
        refresh_tracks();
        if loaded && !p(|p| p.prefs_applied) && !p(|p| p.track_list.is_empty()) {
            p(|p| p.prefs_applied = true);
            apply_audio_pref();
        }
    }
}

pub fn activity() {
    p(|p| p.controls_until = Some(Instant::now() + Duration::from_secs(3)));
    if let Some(app) = app() {
        app.set_controls_awake(true);
    }
}

// ---- Controls ----

pub fn toggle_pause() {
    if choose_scene(true) {
        return;
    }
    if let Some(mpv) = mpv() {
        let paused = mpv.get_flag("pause").unwrap_or(false);
        mpv.set_flag("pause", !paused);
    }
}

/// A click on the seek bar: on the picture shown above the pointer.
pub fn seek_bar(to: f32) {
    seek(on_picture(to as f64) as f32);
}

/// `target`, or the moment of the scene shown for it.
fn on_picture(target: f64) -> f64 {
    let origin = mpv().and_then(|m| m.get_f64("time-pos")).unwrap_or(0.0);
    frames::landing(target, frames::time_of(target), origin)
}

pub fn seek(to: f32) {
    end_choice();
    if let Some(mpv) = mpv() {
        mpv.command(&["seek", &to.to_string(), "absolute"]);
    }
}

pub fn skip(by: f32) {
    if p(|p| p.choosing.is_some()) {
        return browse(by);
    }
    if let Some(mpv) = mpv() {
        let target = (mpv.get_f64("time-pos").unwrap_or(0.0) + by as f64).max(0.0);
        mpv.command(&["seek", &by.to_string(), "relative"]);
        show_strip(target);
    }
    activity();
}

/// The arrows: the video waits while the strip follows them, until Enter or
/// space (play from there), a click on a scene, or Esc (back to where it was).
fn browse(by: f32) {
    let Some(mpv) = mpv() else { return };
    if !p(|p| p.frames_started) {
        return skip(by);
    }
    if p(|p| p.choosing.is_none()) {
        let playing = !mpv.get_flag("pause").unwrap_or(false);
        mpv.set_flag("pause", true);
        let from = mpv.get_f64("time-pos").unwrap_or(0.0);
        p(|p| {
            p.choosing = Some(playing);
            p.strip_center = from;
        });
    }
    let end = mpv.get_f64("duration").filter(|d| *d > 1.0).map(|d| d - 1.0).unwrap_or(f64::MAX);
    let target = (p(|p| p.strip_center) + by as f64).clamp(0.0, end);
    show_strip(target);
    activity();
}

/// Closes the strip the arrows opened; plays again if it was playing.
/// False when there was none.
fn end_choice() -> bool {
    let Some(playing) = p(|p| p.choosing.take()) else { return false };
    p(|p| p.strip_until = None);
    if let Some(app) = app() {
        app.set_strip_visible(false);
    }
    if let Some(mpv) = mpv().filter(|_| playing) {
        mpv.set_flag("pause", false);
    }
    true
}

/// Enter or space (`go`) plays the scene in the middle, Esc gives up.
fn choose_scene(go: bool) -> bool {
    if p(|p| p.choosing.is_none()) {
        return false;
    }
    if go {
        p(|p| p.choosing = Some(true));
        seek(on_picture(p(|p| p.strip_center)) as f32);
    } else {
        end_choice();
    }
    true
}

/// A click on a scene of the strip (`at`: the moment it shows).
pub fn pick_scene(at: f32) {
    p(|p| p.choosing = p.choosing.map(|_| true));
    seek(at);
}

fn seek_step() -> f32 {
    settings::get().seek_step.clamp(1, 30) as f32
}

// ---- Scene frames ----

fn start_frames(duration: f64) {
    let (url, gen, key) = p(|p| (p.url.clone(), GENERATION.load(Ordering::SeqCst), p.video_id.clone().unwrap_or_else(|| p.title.clone())));
    if url.is_empty() || p(|p| p.live) {
        return;
    }
    let key: String = key.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let sprites = if p(|p| p.torrent.is_some()) { None } else { crate::companion::media_url(&url) };
    frames::start(gen, url.clone(), sprites, duration, if key.is_empty() { gen.to_string() } else { key });
    if let Some(app) = app() {
        app.set_previews(true);
    }
}

/// The pointer is over the seek bar at `seconds`.
pub fn preview_at(seconds: f32) {
    p(|p| p.preview_at = Some(seconds as f64));
    if frames::time_of(seconds as f64).is_none() {
        frames::want(&[seconds as f64]);
    }
    if let Some(app) = app() {
        app.set_preview_frame(frames::at(seconds as f64).map(slint::Image::from_rgba8).unwrap_or_default());
    }
}

/// Scenes around a time being sought by keys or buttons.
fn show_strip(center: f64) {
    if !p(|p| p.frames_started) || p(|p| p.live) {
        return;
    }
    p(|p| {
        let stay = if p.choosing.is_some() { Duration::from_secs(24 * 3600) } else { Duration::from_millis(1800) };
        p.strip_until = Some(Instant::now() + stay);
        p.strip_center = center;
    });
    fill_strip();
}

fn fill_strip() {
    let Some(app) = app() else { return };
    let (center, until) = p(|p| (p.strip_center, p.strip_until));
    if until.is_none() {
        return;
    }
    let duration = app.get_duration() as f64;
    let step = frames::BUCKET;
    let inside = |t: &f64| *t >= 0.0 && (duration <= 0.0 || *t <= duration);
    // The scene in the middle is the one being chosen: it goes first.
    let wanted: Vec<f64> = [0.0, 1.0, -1.0, 2.0, -2.0].iter().map(|i| center + i * step).filter(inside).collect();
    frames::want(&wanted);
    let list: Vec<crate::Frame> = (-2..=2)
        .map(|i| (center + i as f64 * step, i == 0))
        .filter(|(t, _)| inside(t))
        .map(|(t, current)| crate::Frame {
            image: frames::at(t).map(slint::Image::from_rgba8).unwrap_or_default(),
            time: frames::time_of(t).unwrap_or(t) as f32,
            current,
        })
        .collect();
    app.set_strip(ModelRc::new(VecModel::from(list)));
    app.set_strip_visible(true);
}

/// New frames came (from the sheets or the hidden player).
pub fn frames_arrived() {
    if let Some(at) = p(|p| p.preview_at) {
        if let Some(app) = app() {
            if let Some(frame) = frames::at(at) {
                app.set_preview_frame(slint::Image::from_rgba8(frame));
            }
        }
    }
    fill_strip();
}

// ---- Recap, intro and credits ----

fn start_segments(duration_ms: f64) {
    let Some(episode) = p(|p| p.video_id.clone()).filter(|v| segments::parse_episode(v).is_some()) else { return };
    let gen = GENERATION.load(Ordering::SeqCst);
    let media = p(|p| crate::companion::media_url(&p.url));
    crate::runtime().spawn(segments::remote(episode, duration_ms, media, move |found, detection| {
        let _ = slint::invoke_from_event_loop(move || {
            if GENERATION.load(Ordering::SeqCst) == gen {
                p(|p| {
                    p.remote_segments = found;
                    p.segments_asked = detection != "queued" && detection != "running";
                });
                refresh_marks();
            }
        });
    }));
    refresh_marks();
}

/// Nobody knows this episode's intro: the app listens for it, along with the film.
fn start_intro(position: f64, duration: f64) {
    let ready = p(|p| p.segments_asked && !p.intro_started && !p.live);
    if !ready || !settings::get().find_intros || position * 1000.0 > intro::WITHIN_MS as f64 {
        return;
    }
    p(|p| p.intro_started = true);
    let Some(episode) = p(|p| p.video_id.clone()).filter(|v| segments::parse_episode(v).is_some()) else { return };
    if p(|p| p.segments.iter().any(|s| s.kind == "intro")) {
        return;
    }
    let gen = GENERATION.load(Ordering::SeqCst);
    let media = p(|p| p.url.clone());
    let audio = mpv().and_then(|m| m.get_i64("aid"));
    let dir = subtitle_dir().join(gen.to_string());
    std::thread::spawn(move || {
        let stale = || GENERATION.load(Ordering::SeqCst) != gen;
        intro::listen(&episode, &media, duration * 1000.0, audio, &dir, &stale, |found| {
            let _ = slint::invoke_from_event_loop(move || {
                if GENERATION.load(Ordering::SeqCst) == gen {
                    p(|p| p.heard_segments = vec![found]);
                }
            });
        });
    });
}

fn segment_label(kind: &str) -> String {
    tr(match kind {
        "recap" => "Resumo",
        "intro" => "Abertura",
        _ => "Créditos",
    })
}

fn refresh_marks() {
    let Some(app) = app() else { return };
    let (list, starts) = p(|p| (p.segments.clone(), p.mark_starts.clone()));
    let marks: Vec<crate::SkipMark> = segments::TYPES
        .iter()
        .map(|kind| {
            let found = list.iter().find(|s| s.kind == *kind);
            let range = match (found, starts.get(*kind)) {
                (_, Some(start)) => trf("início em {}, falta o fim", &[&crate::clock((*start / 1000.0) as f32)]),
                (Some(s), None) => format!("{} – {}", crate::clock((s.start / 1000.0) as f32), crate::clock((s.end / 1000.0) as f32)),
                (None, None) => tr("não marcado"),
            };
            crate::SkipMark { kind: (*kind).into(), label: segment_label(kind).into(), range: range.into(), set: found.is_some() }
        })
        .collect();
    app.set_skip_marks(ModelRc::new(VecModel::from(marks)));
}

/// "Start here", "end here" or "remove" for a segment of this episode.
pub fn mark_segment(kind: &str, what: i32) {
    let Some(episode) = p(|p| p.video_id.clone()).filter(|v| segments::parse_episode(v).is_some()) else { return };
    let now = mpv().and_then(|m| m.get_f64("time-pos")).unwrap_or(0.0) * 1000.0;
    match what {
        0 => {
            p(|p| p.mark_starts.insert(kind.to_owned(), now));
        }
        1 => {
            let start = p(|p| p.mark_starts.remove(kind)).or_else(|| p(|p| p.segments.iter().find(|s| s.kind == kind).map(|s| s.start)));
            match start {
                Some(start) if now > start + 1000.0 => {
                    if kind == "intro" {
                        intro::mark(&episode, start, now);
                    }
                    segments::save_mark(&episode, kind, Some((start, now)));
                    toast(&trf("{} marcado.", &[&segment_label(kind)]));
                }
                _ => toast(&tr("Marque o início antes do fim.")),
            }
        }
        _ => {
            p(|p| {
                p.mark_starts.remove(kind);
                p.remote_segments.retain(|s| s.kind != kind);
                p.core_segments.retain(|s| s.kind != kind);
                p.heard_segments.retain(|s| s.kind != kind);
            });
            segments::save_mark(&episode, kind, None);
        }
    }
    let local = segments::local_marks(&episode);
    p(|p| p.segments = segments::merge(&[&local, &p.remote_segments, &p.core_segments, &p.heard_segments]));
    refresh_marks();
}

// ---- Repeat A-B ----

pub fn ab_loop(what: i32) {
    let (Some(mpv), Some(app)) = (mpv(), app()) else { return };
    let now = mpv.get_f64("time-pos").unwrap_or(0.0);
    match what {
        0 => {
            mpv.set_string("ab-loop-a", &format!("{now:.3}"));
            mpv.set_string("ab-loop-b", "no");
            app.set_loop_a(now as f32);
            app.set_loop_b(-1.0);
        }
        1 if app.get_loop_a() >= 0.0 && now > app.get_loop_a() as f64 + 0.5 => {
            mpv.set_string("ab-loop-b", &format!("{now:.3}"));
            app.set_loop_b(now as f32);
            mpv.command(&["seek", &format!("{:.3}", app.get_loop_a()), "absolute"]);
        }
        1 => toast(&tr("O ponto B precisa vir depois do A.")),
        _ => {
            mpv.set_string("ab-loop-a", "no");
            mpv.set_string("ab-loop-b", "no");
            app.set_loop_a(-1.0);
            app.set_loop_b(-1.0);
        }
    }
}

// ---- Technical information ----

pub fn toggle_tech() {
    let Some(app) = app() else { return };
    let on = !app.get_tech_visible();
    app.set_tech_visible(on);
    if let (true, Some(mpv)) = (on, mpv()) {
        app.set_tech_info(tech_info(&mpv).into());
    }
}

fn tech_info(mpv: &Mpv) -> String {
    let s = |name: &str| mpv.get_string(name).filter(|v| !v.is_empty()).unwrap_or_else(|| "—".into());
    let f = |name: &str| mpv.get_f64(name).unwrap_or(0.0);
    let mut lines = vec![
        format!("{}: {}×{} {} · {:.3} fps", tr("Vídeo"), s("video-params/w"), s("video-params/h"), s("video-codec").split(' ').next().unwrap_or(""), f("container-fps")),
        format!("{}: {} · {} · {}", tr("Cor"), s("video-params/pixelformat"), s("video-params/primaries"), s("video-params/gamma")),
    ];
    let gamma = s("video-params/gamma");
    if gamma == "pq" || gamma == "hlg" {
        lines.push(format!("HDR ({}) · {}: {}", gamma.to_uppercase(), tr("pico"), s("video-params/max-luma")));
    }
    lines.push(format!("{}: {} ({})", tr("Decodificação"), s("hwdec-current"), s("hwdec")));
    lines.push(format!("{}: {} · {} {} · {} kHz", tr("Áudio"), s("audio-codec-name"), s("audio-params/channel-count"), tr("canais"), f("audio-params/samplerate") as i64 / 1000));
    lines.push(format!("{}: {} · {}: {}", tr("Quadros perdidos"), mpv.get_i64("frame-drop-count").unwrap_or(0), tr("atrasados"), mpv.get_i64("decoder-frame-drop-count").unwrap_or(0)));
    lines.push(format!("{}: {:.0} s · {:.1} MB/s", tr("Cache"), f("demuxer-cache-duration"), f("cache-speed") / 1e6));
    if let Some(bitrate) = mpv.get_f64("video-bitrate") {
        lines.push(format!("{}: {:.1} Mb/s", tr("Taxa do vídeo"), bitrate / 1e6));
    }
    if let Some((speed, peers)) = p(|p| p.torrent).and_then(torrent::stats) {
        lines.push(format!("Torrent: {peers} {} · {:.1} MB/s", tr("pares"), speed / 1e6));
    }
    lines.push(format!("{}: {}", tr("Saída"), s("current-vo")));
    lines.join("\n")
}

/// Compatibility of this PC (Settings): mpv, decoding, HDR.
pub fn compat_info() -> String {
    let Some(mpv) = mpv() else { return tr("O player não está carregado.") };
    let s = |name: &str| mpv.get_string(name).filter(|v| !v.is_empty()).unwrap_or_else(|| "—".into());
    let codecs = s("hwdec-interop");
    let mut lines = vec![
        format!("mpv: {}", s("mpv-version")),
        format!("FFmpeg: {}", s("ffmpeg-version")),
        format!("{}: {}", tr("Decodificação por hardware"), s("hwdec")),
        format!("{}: {}", tr("Interoperabilidade da GPU"), codecs),
        format!("{}: {}", tr("Mapeamento de tons"), s("tone-mapping")),
        format!("{}: {}", tr("HDR direto para a tela"), s("target-colorspace-hint")),
    ];
    let displays = s("display-names");
    if displays != "—" {
        lines.push(format!("{}: {}", tr("Telas"), displays));
    }
    lines.push(tr("Vídeos HDR (PQ/HLG) são convertidos para a tela comum com o mapeamento escolhido; com o Windows em HDR e a opção ligada, vão direto."));
    lines.join("\n")
}

pub fn set_volume(volume: f32) {
    if let Some(mpv) = mpv() {
        mpv.set_string("volume", &format!("{:.0}", volume.clamp(0.0, 130.0)));
        mpv.set_flag("mute", false);
    }
}

pub fn toggle_mute() {
    if let Some(mpv) = mpv() {
        let muted = mpv.get_flag("mute").unwrap_or(false);
        mpv.set_flag("mute", !muted);
    }
}

pub fn set_speed(speed: f32) {
    let speed = speed.clamp(0.25, 3.0);
    if let Some(mpv) = mpv() {
        mpv.set_string("speed", &speed.to_string());
    }
    if let Some(app) = app() {
        app.set_speed_value(speed);
        app.set_menu(0);
    }
}

/// The skip button: past the recap and/or intro (or the credits).
pub fn skip_intro() {
    let position = mpv().and_then(|m| m.get_f64("time-pos")).unwrap_or(0.0) * 1000.0;
    let list = p(|p| p.segments.clone());
    if let Some(segments::Offer::Skip { to, .. }) = segments::offer_at(&list, position, false) {
        seek((to / 1000.0) as f32);
    }
}

pub fn frame_step(back: bool) {
    if let Some(mpv) = mpv() {
        mpv.command(&[if back { "frame-back-step" } else { "frame-step" }]);
    }
}

pub fn key(text: &str) {
    use slint::platform::Key;
    let is = |k: Key| text == char::from(k).to_string();
    let app = app();
    if (is(Key::Return) && choose_scene(true)) || (is(Key::Escape) && choose_scene(false)) {
        return;
    }
    if is(Key::Escape) {
        if p(|p| p.fullscreen) {
            toggle_fullscreen();
        } else if p(|p| p.pip) {
            toggle_pip();
        } else if let Some(app) = app.as_ref().filter(|a| a.get_menu() != 0) {
            app.set_menu(0);
        } else {
            minimize();
        }
        return;
    }
    if is(Key::Backspace) {
        close();
        return;
    }
    // "k" also pauses, as in most players, unless taken by another action.
    let action = crate::shortcuts::action_for(text).or_else(|| (text == "k" || text == "K").then_some("play_pause"));
    let Some(action) = action else { return };
    let volume = app.as_ref().map(|a| a.get_volume()).unwrap_or(100.0);
    let menu = |n: i32| {
        if let Some(app) = app.as_ref() {
            app.set_menu(if app.get_menu() == n { 0 } else { n });
        }
    };
    let speed = app.as_ref().map(|a| a.get_speed_value()).unwrap_or(1.0);
    const SPEEDS: [f32; 10] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];
    match action {
        "play_pause" => toggle_pause(),
        "back" if p(|p| p.live) => {}
        "forward" if p(|p| p.live) => {}
        "back" => browse(-seek_step()),
        "forward" => browse(seek_step()),
        "volume_up" => set_volume(volume + 5.0),
        "volume_down" => set_volume(volume - 5.0),
        "mute" => toggle_mute(),
        "fullscreen" => toggle_fullscreen(),
        "frame_back" => frame_step(true),
        "frame_forward" => frame_step(false),
        "next" => {
            if p(|p| p.has_next) {
                play_next();
            }
        }
        "skip" => skip_intro(),
        "subtitles" => menu(2),
        "audio" => menu(1),
        "speed_down" => set_speed(SPEEDS.iter().rev().copied().find(|s| *s < speed - 0.01).unwrap_or(0.25)),
        "speed_up" => set_speed(SPEEDS.iter().copied().find(|s| *s > speed + 0.01).unwrap_or(3.0)),
        "ab_loop" => {
            let (a, b) = app.as_ref().map(|a| (a.get_loop_a(), a.get_loop_b())).unwrap_or((-1.0, -1.0));
            ab_loop(if a < 0.0 { 0 } else if b < 0.0 { 1 } else { 2 });
        }
        "tech" => toggle_tech(),
        "channel_up" => crate::live::step(1),
        "channel_down" => crate::live::step(-1),
        _ => {}
    }
}

// ---- Leaving ----

fn stop_current(keep_screen: bool) {
    let (was_active, torrent, from_core) = p(|p| (p.active, p.torrent.take(), p.from_core));
    if !was_active {
        return;
    }
    report_progress(true);
    if let Some(mpv) = mpv() {
        mpv.command(&["stop"]);
    }
    if let Some(id) = torrent {
        // Once its cache is gone, the sources are ranked again with that space free.
        crate::runtime().spawn(async move {
            torrent::stop(id).await;
            let _ = slint::invoke_from_event_loop(crate::screens::show_sources);
        });
    }
    let _ = (keep_screen, from_core);
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let _ = std::fs::remove_dir_all(subtitle_dir());
    screens::refresh_speed();
}

pub fn close() {
    if !active() {
        return;
    }
    let from_core = p(|p| p.from_core);
    stop_current(false);
    if from_core {
        backend::unload_player();
    }
    if p(|p| p.pip) {
        toggle_pip();
    }
    if p(|p| p.fullscreen) {
        toggle_fullscreen();
    }
    p(|p| {
        p.active = false;
        p.mini = false;
    });
    frames::stop();
    crate::party::leave();
    crate::live::leave_channels();
    integrations::discord_clear();
    if let Some(app) = app() {
        app.set_playing(false);
        app.set_mini(false);
        app.window().request_redraw();
    }
}

pub fn minimize() {
    if p(|p| p.pip) {
        toggle_pip();
    }
    if p(|p| p.fullscreen) {
        toggle_fullscreen();
    }
    p(|p| p.mini = true);
    if let Some(app) = app() {
        app.set_mini(true);
        app.set_menu(0);
        app.window().request_redraw();
    }
}

pub fn expand() {
    p(|p| p.mini = false);
    if let Some(app) = app() {
        app.set_mini(false);
        app.window().request_redraw();
    }
    activity();
}

pub fn toggle_fullscreen() {
    let Some(app) = app() else { return };
    let full = !p(|p| p.fullscreen);
    p(|p| p.fullscreen = full);
    app.window().set_fullscreen(full);
    app.set_fullscreen(full);
}

/// Picture in picture: a small window over everything, in the screen's corner.
pub fn toggle_pip() {
    use slint::winit_030::{winit, WinitWindowAccessor};
    let Some(app) = app() else { return };
    let on = !p(|p| p.pip);
    if on {
        if p(|p| p.fullscreen) {
            toggle_fullscreen();
        }
        let window = app.window();
        p(|p| p.saved_geometry = Some((window.position(), window.size())));
        let scale = window.scale_factor();
        let size = slint::LogicalSize::new(480.0, 270.0).to_physical(scale);
        window.set_size(size);
        window.with_winit_window(|w: &winit::window::Window| {
            w.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
            if let Some(monitor) = w.current_monitor() {
                let (mp, ms) = (monitor.position(), monitor.size());
                let margin = (24.0 * scale) as i32;
                let x = mp.x + ms.width as i32 - size.width as i32 - margin;
                let y = mp.y + ms.height as i32 - size.height as i32 - margin * 3;
                w.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
            }
        });
    } else {
        let window = app.window();
        window.with_winit_window(|w: &winit::window::Window| w.set_window_level(winit::window::WindowLevel::Normal));
        if let Some((position, size)) = p(|p| p.saved_geometry.take()) {
            window.set_size(size);
            window.set_position(position);
        }
    }
    p(|p| {
        p.pip = on;
        if on {
            p.mini = false;
        }
    });
    app.set_pip(on);
    app.set_mini(false);
    app.set_menu(0);
}

/// Frees the player (after its renderer), on the way out.
pub fn destroy() {
    MPV.with(|m| m.borrow_mut().take());
}

/// The app is closing: progress saved, torrent stopped.
pub fn shutdown() {
    close();
}

// ---- Tracks ----

fn refresh_tracks() {
    let (Some(mpv), Some(app)) = (mpv(), app()) else { return };
    let list = mpv.get_string("track-list").unwrap_or_default();
    if p(|p| p.track_list == list) {
        return;
    }
    p(|p| p.track_list = list.clone());
    let tracks: Vec<Value> = serde_json::from_str(&list).unwrap_or_default();
    let audio: Vec<Track> = tracks
        .iter()
        .filter(|t| t["type"] == "audio")
        .map(|t| {
            let lang = t["lang"].as_str().unwrap_or("");
            let title = t["title"].as_str().unwrap_or("");
            let label = match (lang.is_empty(), title.is_empty()) {
                (false, false) => format!("{} — {title}", languages::name(lang)),
                (false, true) => languages::name(lang),
                (true, false) => title.to_owned(),
                _ => trf("Faixa {}", &[&t["id"].to_string()]),
            };
            let channels = t["demux-channel-count"].as_i64().map(|c| format!(" · {c} {}", tr("canais"))).unwrap_or_default();
            Track {
                id: t["id"].to_string().into(),
                label: label.into(),
                detail: format!("{}{channels}", t["codec"].as_str().unwrap_or("").to_uppercase()).into(),
                selected: t["selected"].as_bool().unwrap_or(false),
            }
        })
        .collect();
    app.set_audio_tracks(ModelRc::new(VecModel::from(audio)));
    rebuild_subtitle_menu();
}

pub fn select_audio(id: &str) {
    if let Some(mpv) = mpv() {
        mpv.set_string("aid", id);
        let tracks: Vec<Value> = serde_json::from_str(&mpv.get_string("track-list").unwrap_or_default()).unwrap_or_default();
        if let Some(lang) = tracks.iter().find(|t| t["type"] == "audio" && t["id"].to_string() == id).and_then(|t| t["lang"].as_str()) {
            save_pref("audio", &languages::key(lang));
        }
    }
    p(|p| p.track_list.clear());
    refresh_tracks();
}

/// Embedded subtitle tracks of the file: (sid, language key, title).
fn embedded() -> Vec<(i64, String, String)> {
    let list = p(|p| p.track_list.clone());
    let tracks: Vec<Value> = serde_json::from_str(&list).unwrap_or_default();
    tracks
        .iter()
        .filter(|t| t["type"] == "sub" && !t["external"].as_bool().unwrap_or(false))
        .filter_map(|t| Some((t["id"].as_i64()?, languages::key(t["lang"].as_str().unwrap_or("und")), t["title"].as_str().unwrap_or("").to_owned())))
        .collect()
}

fn current_sid() -> Option<i64> {
    mpv().and_then(|m| m.get_i64("sid"))
}

fn rebuild_subtitle_menu() {
    let Some(app) = app() else { return };
    let embedded = embedded();
    let (synced, unsynced, no_speech, status, lang, chosen) =
        p(|p| (p.subs.synced.clone(), p.subs.unsynced.clone(), p.subs.no_speech, p.subs.status.clone(), p.subs.lang.clone(), p.subs.chosen.clone()));
    let mut counts: Vec<(String, usize)> = Vec::new();
    let mut add = |key: String| match counts.iter_mut().find(|(k, _)| *k == key) {
        Some((_, n)) => *n += 1,
        None => counts.push((key, 1)),
    };
    for s in &synced {
        add(s.lang.clone());
    }
    for (_, l, _) in &embedded {
        add(l.clone());
    }
    let in_sync = synced_languages();
    if no_speech {
        for c in unsynced.iter().filter(|c| !in_sync.contains(&languages::key(&c.lang))) {
            add(languages::key(&c.lang));
        }
    }
    let preferred = preferred_language();
    counts.sort_by_key(|(k, _)| (if *k == preferred { 0 } else if k == "eng" { 1 } else { 2 }, languages::name(k)));
    let mut langs = vec![Track { id: "off".into(), label: tr("Desligadas").into(), detail: "".into(), selected: lang == "off" || current_sid().is_none() && lang.is_empty() }];
    langs.extend(counts.iter().map(|(k, n)| Track {
        id: k.clone().into(),
        label: languages::name(k).into(),
        detail: trf("{} opção(ões)", &[&n.to_string()]).into(),
        selected: *k == lang,
    }));
    app.set_subtitle_languages(ModelRc::new(VecModel::from(langs)));

    let mut tracks: Vec<Track> = Vec::new();
    let mut sorted = synced.clone();
    sorted.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    for (i, s) in sorted.iter().filter(|s| s.lang == lang).enumerate() {
        let id = format!("s:{}", s.path.display());
        tracks.push(Track {
            selected: chosen == id,
            label: format!("{} {}", languages::name(&s.lang), i + 1).into(),
            detail: format!("{} · {}", s.origin, tr("em sincronia com a fala")).into(),
            id: id.into(),
        });
    }
    for (sid, l, title) in embedded.iter().filter(|(_, l, _)| *l == lang) {
        let id = format!("e:{sid}");
        tracks.push(Track {
            selected: current_sid() == Some(*sid),
            label: if title.is_empty() { languages::name(l) } else { title.clone() }.into(),
            detail: tr("No arquivo do vídeo").into(),
            id: id.into(),
        });
    }
    if no_speech && !in_sync.contains(&lang) {
        for c in unsynced.iter().filter(|c| languages::key(&c.lang) == lang).take(20) {
            let id = format!("u:{}", c.url);
            tracks.push(Track { selected: chosen == id, label: languages::name(&c.lang).into(), detail: format!("{} · {}", c.origin, tr("sem ajuste automático")).into(), id: id.into() });
        }
    }
    app.set_subtitle_tracks(ModelRc::new(VecModel::from(tracks)));
    app.set_subtitle_status(status.into());
    if let Some(mpv) = mpv() {
        app.set_subtitle_delay(mpv.get_f64("sub-delay").unwrap_or(0.0) as f32);
    }
}

fn preferred_language() -> String {
    let title = p(|p| p.meta.id.clone());
    if let Some(pref) = settings::get().track_prefs.get(&title).map(|t| t.subtitles.clone()).filter(|l| !l.is_empty()) {
        return pref;
    }
    let ctx = backend::view("ctx");
    languages::preferred(ctx["settings"]["subtitlesLanguage"].as_str().or(ctx["settingsAll"]["subtitlesLanguage"].as_str()))
}

pub fn select_subtitle_language(lang: &str) {
    save_pref("subtitles", lang);
    p(|p| {
        if let Some(tx) = &p.subs.request {
            let _ = tx.send(Some(lang.to_owned()));
        }
    });
    if lang == "off" {
        if let Some(mpv) = mpv() {
            mpv.set_string("sid", "no");
        }
        p(|p| {
            p.subs.lang = "off".into();
            p.subs.chosen.clear();
            p.subs.user_chose = true;
        });
        rebuild_subtitle_menu();
        return;
    }
    p(|p| p.subs.lang = lang.to_owned());
    rebuild_subtitle_menu();
    // The best one of the language right away.
    if let Some(app) = app() {
        use slint::Model;
        if let Some(first) = app.get_subtitle_tracks().row_data(0) {
            select_subtitle(&first.id);
        }
    }
}

pub fn select_subtitle(id: &str) {
    let Some(mpv) = mpv() else { return };
    if let Some(path) = id.strip_prefix("s:").or_else(|| id.strip_prefix("u:")) {
        let known = p(|p| p.subs.added.get(path).copied());
        let tracks: Vec<Value> = serde_json::from_str(&mpv.get_string("track-list").unwrap_or_default()).unwrap_or_default();
        let existing = tracks.iter().find(|t| t["external-filename"].as_str() == Some(path)).and_then(|t| t["id"].as_i64()).or(known);
        match existing {
            Some(sid) => mpv.set_string("sid", &sid.to_string()),
            None => mpv.command(&["sub-add", path, "select"]),
        }
        if let Some(sid) = mpv.get_i64("sid") {
            p(|p| p.subs.added.insert(path.to_owned(), sid));
        }
    } else if let Some(sid) = id.strip_prefix("e:") {
        mpv.set_string("sid", sid);
    }
    p(|p| {
        p.subs.chosen = id.to_owned();
        p.subs.user_chose = true;
        p.track_list.clear();
    });
    refresh_tracks();
}

pub fn subtitle_delay_by(by: f32) {
    if let Some(mpv) = mpv() {
        let delay = mpv.get_f64("sub-delay").unwrap_or(0.0) + by as f64;
        mpv.set_string("sub-delay", &format!("{delay:.2}"));
        if let Some(app) = app() {
            app.set_subtitle_delay(delay as f32);
        }
    }
}

// ---- Subtitles in time ----

fn subtitle_dir() -> PathBuf {
    settings::data_dir().join("subtitles")
}

enum SubUpdate {
    Status(String),
    /// Those in sync so far, every candidate, and whether the check is over.
    Synced(Vec<Synced>, Vec<Candidate>, bool),
    NoSpeech(Vec<Candidate>),
    /// The speech is still being measured (a torrent can take minutes): the candidates as they are meanwhile.
    Waiting(Vec<Candidate>),
}

/// When the subtitles are offered as they are while the speech is measured: once
/// the addons have had a moment to answer. Those in sync replace them later.
const UNSYNCED_AFTER: Duration = Duration::from_secs(3);

fn post(gen: u64, update: SubUpdate) {
    let _ = slint::invoke_from_event_loop(move || {
        if GENERATION.load(Ordering::SeqCst) == gen {
            on_subtitles(update);
        }
    });
}

fn secondary_language() -> Option<String> {
    backend::view("ctx")["settingsAll"]["secondarySubtitlesLanguage"].as_str()
        .filter(|s| !s.is_empty() && *s != "off")
        .map(|s| languages::preferred(Some(s)))
}

fn start_subtitles(duration_ms: i64) {
    let primary = preferred_language();
    let secondary = secondary_language();
    let (tx, mut requests) = tokio::sync::watch::channel(None::<String>);
    p(|p| p.subs.request = Some(tx));
    let gen = GENERATION.load(Ordering::SeqCst);
    let (url, candidates, video, filename, torrent) =
        p(|p| (p.url.clone(), p.subs.candidates.clone(), p.video_id.clone(), p.filename.clone(), p.torrent.is_some()));
    let audio = mpv().and_then(|m| m.get_i64("aid"));
    let service = settings::get().subgen_url;
    let dir = subtitle_dir().join(gen.to_string());
    let position_ms = (mpv().and_then(|m| m.get_f64("time-pos")).unwrap_or(0.0) * 1000.0) as i64;
    let sync = settings::get().sync_subtitles;
    on_subtitles(SubUpdate::Status(tr("Alinhando as legendas à fala do vídeo…")));
    {
        let candidates = candidates.clone();
        crate::runtime().spawn(async move {
            // Until the addons have answered (a minute at most).
            for _ in 0..20 {
                tokio::time::sleep(UNSYNCED_AFTER).await;
                if GENERATION.load(Ordering::SeqCst) != gen {
                    return;
                }
                let all = candidates.lock().unwrap().clone();
                if !all.is_empty() {
                    post(gen, SubUpdate::Waiting(all));
                    return;
                }
            }
        });
    }
    crate::runtime().spawn(async move {
        let stale = || GENERATION.load(Ordering::SeqCst) != gen;
        // A torrent playing here is read fastest by the app itself: Subgen
        // would fetch the same pieces over HTTP and compete with playback.
        let (companion, humans) = tokio::join!(
            async { if torrent || !sync { None } else { subtitles::companion_speech(&service, &url, duration_ms).await } },
            async {
                match video.as_deref() {
                    Some(id) => subtitles::human(&service, id, duration_ms, filename.as_deref()).await,
                    None => vec![],
                }
            },
        );
        let windows = match companion {
            Some(w) => Some(w),
            None if sync && !stale() => {
                // The subtitles say where to listen: those of the language that will show.
                let mut chosen = Vec::new();
                for round in 0..80 {
                    let mut all = humans.clone();
                    all.extend(candidates.lock().unwrap().iter().cloned());
                    let of = |lang: &String| all.iter().filter(|c| languages::key(&c.lang) == *lang).cloned().collect::<Vec<_>>();
                    chosen = of(&primary);
                    if chosen.is_empty() {
                        chosen = secondary.as_ref().map(of).unwrap_or_default();
                    }
                    if chosen.is_empty() && round >= 20 {
                        // Only in other languages: they tell the timing just as well.
                        chosen = all;
                    }
                    if !chosen.is_empty() || stale() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                let texts = subtitles::anchor_texts(&chosen).await;
                let (url, dir) = (url.clone(), dir.clone());
                tokio::task::spawn_blocking(move || {
                    let stale = || GENERATION.load(Ordering::SeqCst) != gen;
                    let near = if texts.is_empty() { None } else { subtitles::listen(&url, duration_ms, position_ms, &texts, audio, &dir, &stale) };
                    // All over the video only when that was not enough.
                    near.or_else(|| if stale() { None } else { subtitles::local_speech(&url, duration_ms, audio, &dir, &stale) })
                })
                .await
                .ok()
                .flatten()
            }
            None => None,
        };
        if stale() {
            return;
        }
        let Some(windows) = windows else {
            // Wait a little for the addons' subtitles, then offer them as they are.
            tokio::time::sleep(Duration::from_secs(5)).await;
            let mut all = humans.clone();
            all.extend(candidates.lock().unwrap().iter().cloned());
            post(gen, SubUpdate::NoSpeech(all));
            return;
        };
        let mut checker = subtitles::Checker::new(subtitles::Alignment::new(duration_ms, windows), dir);
        // Addons answer at different times: check again as more arrive.
        let mut round = 0;
        loop {
            if stale() {
                return;
            }
            let mut all = humans.clone();
            all.extend(candidates.lock().unwrap().iter().cloned());
            let requested = requests.borrow_and_update().clone();
            let wanted = requested.as_ref().unwrap_or(&primary);
            let target = if requested.is_none() && wanted != "off" && !all.iter().any(|c| languages::key(&c.lang) == *wanted) {
                secondary.as_ref().unwrap_or(wanted)
            } else {
                wanted
            };
            let selected: Vec<_> = all.iter().filter(|c| target != "off" && languages::key(&c.lang) == *target).cloned().collect();
            let synced = checker.check(&selected).await;
            post(gen, SubUpdate::Synced(synced, all, round >= 7));
            // After discovery, sleep until a manual selection or player teardown.
            tokio::select! {
                changed = requests.changed() => if changed.is_err() { return; },
                _ = tokio::time::sleep(Duration::from_secs(15)), if round < 7 => round += 1,
            }
        }
    });
}

fn on_subtitles(update: SubUpdate) {
    match update {
        SubUpdate::Status(status) => p(|p| p.subs.status = status),
        SubUpdate::NoSpeech(candidates) => {
            p(|p| {
                p.subs.no_speech = true;
                p.subs.unsynced = candidates;
                p.subs.status = tr("Não deu para medir a fala deste vídeo: as legendas aparecem sem ajuste automático (use o atraso se precisar).");
            });
            pick_unsynced();
        }
        SubUpdate::Waiting(candidates) => {
            // Only when nothing is in sync yet and the speech has not failed already.
            if p(|p| !p.subs.synced.is_empty() || p.subs.no_speech) {
                return;
            }
            p(|p| {
                p.subs.no_speech = true;
                p.subs.unsynced = candidates;
                p.subs.status = tr("Ainda medindo a fala do vídeo: por enquanto as legendas aparecem sem ajuste automático.");
            });
            pick_unsynced();
        }
        SubUpdate::Synced(synced, all, done) => {
            let count = synced.len();
            p(|p| {
                p.subs.synced = synced;
                p.subs.no_speech = true;
                p.subs.unsynced = all;
                p.subs.status = match (count, done) {
                    (0, true) => tr("Nenhuma legenda dos addons encaixou neste vídeo."),
                    (0, false) => tr("Alinhando as legendas à fala do vídeo…"),
                    (n, _) => trf("{} legenda(s) em sincronia com a fala.", &[&n.to_string()]),
                };
            });
            // The best one in the account's language, unless the user picked.
            if !p(|p| p.subs.user_chose) && count > 0 {
                let mut preferred = preferred_language();
                if preferred != "off" && !p(|p| p.subs.unsynced.iter().any(|c| languages::key(&c.lang) == preferred)) {
                    preferred = secondary_language().unwrap_or(preferred);
                }
                let best = p(|p| {
                    p.subs
                        .synced
                        .iter()
                        .filter(|s| s.lang == preferred)
                        .max_by(|a, b| a.score.partial_cmp(&b.score).unwrap_or(std::cmp::Ordering::Equal))
                        .map(|s| s.path.clone())
                });
                if let Some(path) = best {
                    let id = format!("s:{}", path.display());
                    if p(|p| p.subs.chosen != id) {
                        p(|p| p.subs.lang = preferred.clone());
                        select_subtitle(&id);
                        p(|p| p.subs.user_chose = false);
                    }
                }
            }
            if done {
                pick_unsynced();
            }
        }
    }
    rebuild_subtitle_menu();
}

/// Languages with a subtitle in sync: their unchecked ones are not offered.
fn synced_languages() -> HashSet<String> {
    p(|p| p.subs.synced.iter().map(|s| s.lang.clone()).collect())
}

/// With nothing chosen yet, the first unchecked subtitle in the account's
/// language (one in sync replaces it when it comes, unless the user picks).
fn pick_unsynced() {
    if p(|p| p.subs.user_chose || !p.subs.chosen.is_empty()) {
        return;
    }
    let mut preferred = preferred_language();
    if preferred != "off" && !p(|p| p.subs.unsynced.iter().any(|c| languages::key(&c.lang) == preferred)) {
        preferred = secondary_language().unwrap_or(preferred);
    }
    if synced_languages().contains(&preferred) {
        return;
    }
    let first = p(|p| p.subs.unsynced.iter().find(|c| languages::key(&c.lang) == preferred).map(|c| c.url.clone()));
    if let Some(url) = first {
        p(|p| p.subs.lang = preferred.clone());
        select_subtitle(&format!("u:{url}"));
        p(|p| p.subs.user_chose = false);
    }
}

/// Opens a details page source in VLC (a torrent through this app's engine).
pub fn external(group: usize, index: usize) {
    let view = backend::view("meta_details");
    let stream = &view["streamGroups"][group]["streams"][index];
    match stream["kind"].as_str().unwrap_or("") {
        "torrent" => {
            let Some(source) = backend::torrent_at(group, index) else { return };
            toast(&crate::i18n::tr("Preparando o torrent para o VLC…"));
            crate::runtime().spawn(async move {
                let result = torrent::play(torrent::magnet(&source.info_hash, &source.trackers), source.file_idx.map(|i| i as usize), source.trackers).await;
                let _ = slint::invoke_from_event_loop(move || match result {
                    Ok(playing) => {
                        if let Err(e) = integrations::open_in_vlc(&playing.url) {
                            toast(&e);
                        }
                    }
                    Err(e) => toast(&format!("Não foi possível abrir o torrent: {e}")),
                });
            });
        }
        _ => match stream["url"].as_str().or(stream["externalUrl"].as_str()) {
            Some(url) => {
                if let Err(e) = integrations::open_in_vlc(url) {
                    toast(&e);
                }
            }
            None => toast(&crate::i18n::tr("Esta fonte não tem um endereço para o VLC.")),
        },
    }
}

// ---- Per-title languages ----

/// Remembers the audio or subtitle language chosen for this title (a series' episodes share it).
fn save_pref(kind: &str, lang: &str) {
    let title = p(|p| p.meta.id.clone());
    if title.is_empty() || lang.is_empty() {
        return;
    }
    settings::update(|s| {
        let entry = s.track_prefs.entry(title).or_default();
        if kind == "audio" {
            entry.audio = lang.to_owned();
        } else {
            entry.subtitles = lang.to_owned();
        }
    });
}

/// The audio language chosen before for this title, when the file has it.
fn apply_audio_pref() {
    let title = p(|p| p.meta.id.clone());
    let Some(wanted) = settings::get().track_prefs.get(&title).map(|t| t.audio.clone()).filter(|a| !a.is_empty()) else { return };
    let Some(mpv) = mpv() else { return };
    let tracks: Vec<Value> = serde_json::from_str(&mpv.get_string("track-list").unwrap_or_default()).unwrap_or_default();
    let current = tracks.iter().find(|t| t["type"] == "audio" && t["selected"].as_bool() == Some(true)).and_then(|t| t["lang"].as_str()).map(languages::key);
    if current.as_deref() == Some(wanted.as_str()) {
        return;
    }
    if let Some(id) = tracks.iter().find(|t| t["type"] == "audio" && t["lang"].as_str().map(languages::key).as_deref() == Some(wanted.as_str())).and_then(|t| t["id"].as_i64()) {
        mpv.set_string("aid", &id.to_string());
        p(|p| p.track_list.clear());
    }
}

/// The title the details page has open (the player's, when it came from there).
fn current_meta() -> Meta {
    let (kind, id, name, genres, cast) = screens::detail_meta();
    Meta { id, kind, name, genres, billing: cast }
}

/// What the watch party room is watching (to tell members apart).
pub fn media_key() -> String {
    p(|p| p.video_id.clone().unwrap_or_else(|| p.title.clone()))
}

// ---- Subtitles from a file or a link ----

/// A subtitle from a link or a file path, added and shown.
pub fn load_subtitle(text: &str) {
    let text = text.trim().trim_matches('"');
    if text.is_empty() {
        return;
    }
    let Some(mpv) = mpv() else { return };
    let is_link = text.starts_with("http://") || text.starts_with("https://");
    if !is_link && !std::path::Path::new(text).is_file() {
        toast(&tr("Arquivo de legenda não encontrado."));
        return;
    }
    mpv.command(&["sub-add", text, "select"]);
    let id = format!("u:{text}");
    p(|p| {
        p.subs.chosen = id;
        p.subs.user_chose = true;
        p.track_list.clear();
    });
    refresh_tracks();
    toast(&tr("Legenda carregada."));
}

/// The system's file dialog (Windows and macOS; on Linux, paste the path or drag the file).
pub fn pick_subtitle_file() {
    #[cfg(not(target_os = "linux"))]
    {
        let picked = rfd::FileDialog::new().add_filter(&tr("Legendas"), &["srt", "vtt", "ass", "ssa", "sub"]).pick_file();
        if let Some(path) = picked {
            load_subtitle(&path.to_string_lossy());
        }
    }
    #[cfg(target_os = "linux")]
    toast(&tr("Arraste o arquivo da legenda para a janela, ou cole o caminho."));
}

/// A file dropped on the window: a subtitle while playing, a video or torrent otherwise.
pub fn dropped(path: &std::path::Path) {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if active() && ["srt", "vtt", "ass", "ssa", "sub"].contains(&ext.as_str()) {
        load_subtitle(&path.to_string_lossy());
    } else if let Some(link) = integrations::parse_link(&path.to_string_lossy()) {
        screens::open_link(link);
    }
}

// ---- AI subtitles (companion service) ----

/// Asks the companion service to transcribe and translate this video.
pub fn generate_ai() {
    let Some(base) = crate::companion::url() else {
        toast(&tr("Precisa do Subgen (Ajustes) para gerar legendas."));
        return;
    };
    let (url, video, filename, title) = p(|p| (p.url.clone(), p.video_id.clone(), p.filename.clone(), p.title.clone()));
    let Some(media) = crate::companion::media_url(&url) else {
        toast(&tr("O Subgen não consegue ler este vídeo (torrent tocando só neste PC)."));
        return;
    };
    let target = match preferred_language().as_str() {
        "por" | "pob" => "pt-BR".to_owned(),
        "eng" => "en".to_owned(),
        "spa" => "es".to_owned(),
        other if other.len() == 2 => other.to_owned(),
        _ => "pt-BR".to_owned(),
    };
    let gen = GENERATION.load(Ordering::SeqCst);
    let key = video.clone().unwrap_or(title);
    set_ai_status(&tr("Pedindo a legenda ao Subgen…"));
    crate::runtime().spawn(async move {
        let body = serde_json::json!({"mediaUrl": media, "key": key, "targets": [target], "stremioId": video, "filename": filename});
        let Some(mut job) = crate::companion::post_json(&format!("{base}/jobs"), &body, 20).await else {
            post_ai(gen, tr("O Subgen não aceitou o pedido."), vec![]);
            return;
        };
        for _ in 0..720 {
            let status = job["status"].as_str().unwrap_or("").to_owned();
            let progress = job["progress"].as_f64().map(|p| format!(" {:.0}%", p * if p <= 1.0 { 100.0 } else { 1.0 })).unwrap_or_default();
            let subtitles: Vec<(String, String)> = job["subtitles"].as_array().into_iter().flatten().filter_map(|s| Some((s["lang"].as_str()?.to_owned(), s["url"].as_str()?.to_owned()))).collect();
            match status.as_str() {
                "done" | "completed" => {
                    post_ai(gen, tr("Legenda gerada."), subtitles);
                    return;
                }
                "failed" | "error" => {
                    post_ai(gen, trf("O Subgen não conseguiu: {}", &[job["error"].as_str().unwrap_or("erro")]), vec![]);
                    return;
                }
                _ => {
                    let stage = job["stage"].as_str().unwrap_or(&status).to_owned();
                    post_ai(gen, trf("Gerando legenda: {}{}", &[&stage, &progress]), vec![]);
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
            if GENERATION.load(Ordering::SeqCst) != gen {
                return;
            }
            let Some(id) = job["id"].as_str().map(str::to_owned) else { return };
            match crate::companion::get_json(&format!("{base}/jobs/{id}"), 15).await {
                Some(next) => job = next,
                None => {
                    post_ai(gen, tr("O Subgen parou de responder."), vec![]);
                    return;
                }
            }
        }
    });
}

fn post_ai(gen: u64, status: String, subtitles: Vec<(String, String)>) {
    let _ = slint::invoke_from_event_loop(move || {
        if GENERATION.load(Ordering::SeqCst) != gen {
            return;
        }
        set_ai_status(&status);
        if let Some((_, url)) = subtitles.first() {
            load_subtitle(url);
        }
    });
}

fn set_ai_status(text: &str) {
    p(|p| p.ai_status = text.to_owned());
    if let Some(app) = app() {
        app.set_ai_status(text.into());
    }
}

// ---- X-Ray ----

pub fn set_xray(on: bool) {
    settings::update(|s| s.xray = on);
    if let Some(app) = app() {
        app.set_xray_on(on);
        if !on {
            app.set_xray_visible(false);
        }
    }
}

/// How long a video plays before X-Ray learns its cast, so that a pause only
/// has to look at the picture.
const XRAY_AHEAD: Duration = Duration::from_secs(20);

/// While paused for a moment: the cast, then who is in the frame.
fn xray_tick(paused: bool, position: f64, waiting: bool) {
    let Some(app) = app() else { return };
    if !app.get_xray_on() || p(|p| p.live) {
        return;
    }
    if !paused {
        p(|p| p.xray.paused_since = None);
        if waiting {
            p(|p| p.xray.playing_since = None);
        } else if p(|p| p.xray.playing_since.get_or_insert_with(Instant::now).elapsed()) > XRAY_AHEAD {
            load_cast();
        }
        return;
    }
    let since = p(|p| *p.xray.paused_since.get_or_insert_with(Instant::now));
    if since.elapsed() < Duration::from_millis(600) {
        return;
    }
    load_cast();
    let second = position as u64;
    let (loaded, animation, asked, has_cast) = p(|p| (p.xray.loaded, p.xray.animation, p.xray.asked, !p.xray.cast.is_empty()));
    if !loaded || !has_cast {
        return;
    }
    if !app.get_xray_visible() {
        show_xray();
    }
    // Faces: not for animation, once per paused second (and not in the middle of a seek).
    if animation || waiting || asked == Some(second) {
        return;
    }
    p(|p| {
        p.xray.asked = Some(second);
        p.xray.scene.clear();
    });
    let cast = p(|p| p.xray.cast.clone());
    let media = p(|p| crate::companion::media_url(&p.url));
    let gen = GENERATION.load(Ordering::SeqCst);
    // The picture on screen, as the player already has it.
    let picture = settings::cache_dir().join("xray-scene.jpg");
    let _ = std::fs::create_dir_all(settings::cache_dir());
    let _ = std::fs::remove_file(&picture);
    if let Some(mpv) = mpv() {
        mpv.command(&["screenshot-to-file", &picture.to_string_lossy(), "video"]);
    }
    crate::runtime().spawn(async move {
        let image = tokio::task::spawn_blocking(move || {
            let image = image::open(&picture).ok();
            let _ = std::fs::remove_file(&picture);
            image
        })
        .await
        .ok()
        .flatten();
        let found = match image {
            Some(image) => faces::on_screen(image, &cast).await,
            None => None,
        };
        let scene = match (found, media) {
            (Some(scene), _) => scene,
            // The app could not look: the companion service, if there is one.
            (None, Some(media)) => xray::faces(&media, (position * 1000.0) as u64, &cast).await.unwrap_or_default(),
            (None, None) => vec![],
        };
        let _ = slint::invoke_from_event_loop(move || {
            if GENERATION.load(Ordering::SeqCst) == gen && p(|p| p.xray.asked) == Some(second) {
                p(|p| p.xray.scene = scene);
                // Playing again by now: kept for the next pause at this second.
                if p(|p| p.xray.paused_since.is_some()) {
                    show_xray();
                }
            }
        });
    });
}

/// The title's cast, once per video, and then their faces.
fn load_cast() {
    let meta = p(|p| p.meta.clone());
    if !meta.id.starts_with("tt") || p(|p| p.xray.loaded || p.xray.loading) {
        return;
    }
    p(|p| p.xray.loading = true);
    let gen = GENERATION.load(Ordering::SeqCst);
    let video = p(|p| p.video_id.clone());
    let animation = xray::is_animation(&meta.genres);
    let dubbed = animation && audio_is_portuguese();
    crate::runtime().spawn(async move {
        let mut cast = xray::cast(&meta.kind, &meta.id, video.as_deref(), &meta.billing, dubbed).await;
        if dubbed {
            let roles = xray::dubbing(&meta.id, &meta.name, &meta.kind).await;
            cast = xray::with_dubbing(cast, &roles);
        }
        let members = cast.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if GENERATION.load(Ordering::SeqCst) != gen {
                return;
            }
            p(|p| {
                p.xray.cast = cast;
                p.xray.loaded = true;
                p.xray.loading = false;
                p.xray.animation = animation;
            });
        });
        if !animation && GENERATION.load(Ordering::SeqCst) == gen {
            faces::learn(&members).await;
        }
    });
}

fn audio_is_portuguese() -> bool {
    let Some(mpv) = mpv() else { return false };
    let tracks: Vec<Value> = serde_json::from_str(&mpv.get_string("track-list").unwrap_or_default()).unwrap_or_default();
    tracks
        .iter()
        .find(|t| t["type"] == "audio" && t["selected"].as_bool() == Some(true))
        .and_then(|t| t["lang"].as_str())
        .is_some_and(|l| matches!(languages::key(l).as_str(), "por" | "pob"))
}

fn show_xray() {
    let Some(app) = app() else { return };
    let (cast, scene, animation) = p(|p| (p.xray.cast.clone(), p.xray.scene.clone(), p.xray.animation));
    if cast.is_empty() {
        app.set_xray_visible(false);
        return;
    }
    // In the scene first (left to right), then the rest of the cast.
    let mut order: Vec<usize> = scene.clone();
    order.extend((0..cast.len()).filter(|i| !scene.contains(i)));
    let people: Vec<crate::CastMember> = order
        .iter()
        .map(|&i| {
            let m = &cast[i];
            let photo = m.photo.clone().unwrap_or_default();
            crate::CastMember {
                actor: m.actor.clone().into(),
                character: m.character.clone().unwrap_or_default().into(),
                voice: m.dubber.clone().unwrap_or_default().into(),
                photo: screens::cached_image(&photo),
                photo_url: photo.into(),
                in_scene: scene.contains(&i),
            }
        })
        .collect();
    let title = if animation {
        tr("Vozes")
    } else if scene.is_empty() {
        tr("Elenco")
    } else {
        tr("Em cena")
    };
    app.set_xray_title(title.into());
    if scene.is_empty() && !animation {
        app.set_xray_all(true);
    } else if !scene.is_empty() {
        app.set_xray_all(false);
    } else {
        app.set_xray_all(true);
    }
    app.set_xray_people(ModelRc::new(VecModel::from(people)));
    app.set_xray_visible(true);
}

#[allow(dead_code)]
fn unused(_: &App) {}
