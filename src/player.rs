//! Playback: what to play (a details page's source, the next episode, a
//! magnet, a file), mpv, the torrent engine, progress back to the account,
//! subtitles in time, tracks, the mini player and picture-in-picture.

use crate::screens::{self, app, toast};
use crate::subtitles::{self, Candidate, Synced};
use crate::{backend, integrations, languages, mpv::Mpv, settings, torrent, App, Track};
use serde_json::Value;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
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
    synced: Vec<Synced>,
    unsynced: Vec<Candidate>,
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
    ended: bool,
    speed: Option<settings::SpeedSession>,
    buffering: bool,
    intro: Option<(f64, f64)>,
    next_title: String,
    has_next: bool,
    subs: Subs,
    saved_geometry: Option<(slint::PhysicalPosition, slint::PhysicalSize)>,
    controls_until: Option<Instant>,
    tracks_checked: Option<Instant>,
    track_list: String,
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
    let separator = if cfg!(windows) { ";" } else { ":" };
    list.iter().map(|f| dir.join(f).to_string_lossy().into_owned()).collect::<Vec<_>>().join(separator)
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
        ("demuxer-max-bytes", "150MiB"),
        ("demuxer-max-back-bytes", "50MiB"),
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
    ])?;
    let mpv = Rc::new(mpv);
    MPV.with(|m| *m.borrow_mut() = Some(mpv.clone()));
    Ok(mpv)
}

pub fn set_anime4k(mode: &str) {
    if let Some(mpv) = mpv() {
        mpv.set_string("glsl-shaders", &anime4k_shaders(mode));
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
    let video = backend::view("meta_details")["selectedVideoId"].as_str().map(str::to_owned);
    if let Err(e) = backend::play(group, index) {
        toast(&format!("Não foi possível tocar: {e}"));
        return;
    }
    begin_core(video);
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
                toast("Torrent sem informações suficientes.");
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
            None => toast("Esta fonte não tem um endereço tocável."),
        },
        _ => match stream["externalUrl"].as_str() {
            Some(url) => {
                integrations::open_in_browser(url);
                toast("Aberto no navegador.");
            }
            None => toast("Este tipo de fonte não é suportado."),
        },
    }
}

/// A magnet, a .torrent, a link or a file, outside the catalog.
pub fn play_direct(what: Direct, title: String) {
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
                    show_error(&format!("Não foi possível abrir o torrent: {e}"));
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
            video_id: video,
            filename,
            title: title.to_owned(),
            speed: Some(settings::SpeedSession::new()),
            controls_until: Some(Instant::now() + Duration::from_secs(3)),
            ..Default::default()
        };
    });
    if let Some(app) = app() {
        app.set_media_title(title.into());
        app.set_media_detail(detail.into());
        app.set_player_error("".into());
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
    if GENERATION.load(Ordering::SeqCst) != gen {
        return;
    }
    let Some(mpv) = mpv() else { return };
    mpv.set_string("start", &resume.map(|ms| format!("{:.1}", ms as f64 / 1000.0)).unwrap_or_else(|| "none".into()));
    mpv.set_string("speed", "1");
    mpv.set_string("sub-delay", "0");
    mpv.set_flag("pause", false);
    mpv.command(&["loadfile", &url, "replace"]);
    p(|p| {
        p.url = url;
        p.torrent = torrent.or(p.torrent);
        p.load_started = Some(Instant::now());
    });
    set_loading_detail(if torrent.is_some() { "Baixando o começo do vídeo…" } else { "" });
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
    let intro = view["introOutro"]["intro"].as_object().and_then(|i| Some((i.get("from")?.as_f64()? / 1000.0, i.get("to")?.as_f64()? / 1000.0)));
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
        p.intro = intro;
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
        Err(e) => toast(&format!("Sem próximo episódio: {e}")),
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
        show_error("Não foi possível abrir este vídeo. Tente outra fonte.");
    }

    // What arrives, for the internet speed and the loading message.
    if let Some(id) = torrent {
        if let Some(reason) = torrent::failure(id) {
            crate::settings::log(format!("[torrent] {reason}"));
            p(|p| p.torrent = None);
            crate::runtime().spawn(torrent::stop(id));
            mpv.command(&["stop"]);
            show_error(&reason);
            return;
        }
        if let Some((bytes_per_second, peers)) = torrent::stats(id) {
            p(|p| p.speed.as_mut().map(|s| s.record(bytes_per_second)));
            if !loaded || for_cache {
                set_loading_detail(&format!("{peers} pares · {:.1} MB/s", bytes_per_second / 1e6));
            }
        }
    } else if loaded {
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
    }

    // Intro skip
    let intro = p(|p| p.intro);
    app.set_skip_intro(intro.map(|(from, to)| position >= from && position < to - 1.0).unwrap_or(false));

    // A clip far shorter than the title (a debrid service's "not ready yet"
    // notice) is not the video: no next episode after it, and the source is
    // marked so another one is chosen.
    if loaded && duration > 0.0 && !p(|p| std::mem::replace(&mut p.length_checked, true)) {
        let expected = screens::detail_runtime_ms().map(|ms| ms as f64 / 1000.0);
        if duration < 300.0 && expected.is_some_and(|e| e >= 900.0 && duration < e * 0.3) {
            if let Some((name, description)) = p(|p| p.source.clone()) {
                screens::mark_not_ready(&name, &description);
            }
            settings::log(format!("[player] {duration:.0} s clip for a {:.0} s title: a service notice", expected.unwrap_or(0.0)));
            p(|p| p.has_next = false);
            mpv.command(&["stop"]);
            show_error("Esta fonte ainda não está pronta no serviço de debrid (veio só um aviso em vídeo). Escolha outra fonte.");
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
    if let Some(mpv) = mpv() {
        let paused = mpv.get_flag("pause").unwrap_or(false);
        mpv.set_flag("pause", !paused);
    }
}

pub fn seek(to: f32) {
    if let Some(mpv) = mpv() {
        mpv.command(&["seek", &to.to_string(), "absolute"]);
    }
}

pub fn skip(by: f32) {
    if let Some(mpv) = mpv() {
        mpv.command(&["seek", &by.to_string(), "relative"]);
    }
    activity();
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
    if let Some(mpv) = mpv() {
        mpv.set_string("speed", &speed.to_string());
    }
    if let Some(app) = app() {
        app.set_speed_value(speed);
        app.set_menu(0);
    }
}

pub fn skip_intro() {
    if let Some((_, to)) = p(|p| p.intro) {
        seek(to as f32);
    }
}

pub fn frame_step(back: bool) {
    if let Some(mpv) = mpv() {
        mpv.command(&[if back { "frame-back-step" } else { "frame-step" }]);
    }
}

pub fn key(text: &str) {
    use slint::platform::Key;
    let Some(c) = text.chars().next() else { return };
    let is = |k: Key| c == char::from(k);
    let app = app();
    if c == ' ' || c == 'k' {
        toggle_pause();
    } else if is(Key::LeftArrow) {
        skip(-10.0);
    } else if is(Key::RightArrow) {
        skip(10.0);
    } else if is(Key::UpArrow) {
        let v = app.as_ref().map(|a| a.get_volume()).unwrap_or(100.0);
        set_volume(v + 5.0);
    } else if is(Key::DownArrow) {
        let v = app.as_ref().map(|a| a.get_volume()).unwrap_or(100.0);
        set_volume(v - 5.0);
    } else if c == 'f' || c == 'F' {
        toggle_fullscreen();
    } else if c == 'm' || c == 'M' {
        toggle_mute();
    } else if c == ',' {
        frame_step(true);
    } else if c == '.' {
        frame_step(false);
    } else if c == 'n' || c == 'N' {
        if p(|p| p.has_next) {
            play_next();
        }
    } else if is(Key::Escape) {
        if p(|p| p.fullscreen) {
            toggle_fullscreen();
        } else if p(|p| p.pip) {
            toggle_pip();
        } else if let Some(app) = app.as_ref().filter(|a| a.get_menu() != 0) {
            app.set_menu(0);
        } else {
            minimize();
        }
    } else if is(Key::Backspace) {
        close();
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
                _ => format!("Faixa {}", t["id"]),
            };
            let channels = t["demux-channel-count"].as_i64().map(|c| format!(" · {c} canais")).unwrap_or_default();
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
    if no_speech {
        for c in &unsynced {
            add(languages::key(&c.lang));
        }
    }
    let preferred = preferred_language();
    counts.sort_by_key(|(k, _)| (if *k == preferred { 0 } else if k == "eng" { 1 } else { 2 }, languages::name(k)));
    let mut langs = vec![Track { id: "off".into(), label: "Desligadas".into(), detail: "".into(), selected: lang == "off" || current_sid().is_none() && lang.is_empty() }];
    langs.extend(counts.iter().map(|(k, n)| Track {
        id: k.clone().into(),
        label: languages::name(k).into(),
        detail: format!("{n} opç{}", if *n == 1 { "ão" } else { "ões" }).into(),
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
            detail: format!("{} · em sincronia com a fala", s.origin).into(),
            id: id.into(),
        });
    }
    for (sid, l, title) in embedded.iter().filter(|(_, l, _)| *l == lang) {
        let id = format!("e:{sid}");
        tracks.push(Track {
            selected: current_sid() == Some(*sid),
            label: if title.is_empty() { languages::name(l) } else { title.clone() }.into(),
            detail: "No arquivo do vídeo".into(),
            id: id.into(),
        });
    }
    if no_speech {
        for c in unsynced.iter().filter(|c| languages::key(&c.lang) == lang).take(20) {
            let id = format!("u:{}", c.url);
            tracks.push(Track { selected: chosen == id, label: languages::name(&c.lang).into(), detail: format!("{} · sem ajuste automático", c.origin).into(), id: id.into() });
        }
    }
    app.set_subtitle_tracks(ModelRc::new(VecModel::from(tracks)));
    app.set_subtitle_status(status.into());
    if let Some(mpv) = mpv() {
        app.set_subtitle_delay(mpv.get_f64("sub-delay").unwrap_or(0.0) as f32);
    }
}

fn preferred_language() -> String {
    let ctx = backend::view("ctx");
    languages::preferred(ctx["settings"]["subtitlesLanguage"].as_str().or(ctx["settingsAll"]["subtitlesLanguage"].as_str()))
}

pub fn select_subtitle_language(lang: &str) {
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
    Synced(Vec<Synced>, bool),
    NoSpeech(Vec<Candidate>),
}

fn post(gen: u64, update: SubUpdate) {
    let _ = slint::invoke_from_event_loop(move || {
        if GENERATION.load(Ordering::SeqCst) == gen {
            on_subtitles(update);
        }
    });
}

fn start_subtitles(duration_ms: i64) {
    let gen = GENERATION.load(Ordering::SeqCst);
    let (url, candidates, video, filename, torrent) =
        p(|p| (p.url.clone(), p.subs.candidates.clone(), p.video_id.clone(), p.filename.clone(), p.torrent.is_some()));
    let audio = mpv().and_then(|m| m.get_i64("aid"));
    let service = settings::get().subgen_url;
    let dir = subtitle_dir().join(gen.to_string());
    on_subtitles(SubUpdate::Status("Alinhando as legendas à fala do vídeo…".into()));
    crate::runtime().spawn(async move {
        let stale = || GENERATION.load(Ordering::SeqCst) != gen;
        // A torrent playing here is read fastest by the app itself: Subgen
        // would fetch the same pieces over HTTP and compete with playback.
        let companion = if torrent { None } else { subtitles::companion_speech(&service, &url, duration_ms).await };
        let windows = match companion {
            Some(w) => Some(w),
            None if !stale() => {
                let (url, dir) = (url.clone(), dir.clone());
                tokio::task::spawn_blocking(move || subtitles::local_speech(&url, duration_ms, audio, &dir)).await.ok().flatten()
            }
            None => None,
        };
        if stale() {
            return;
        }
        let humans = match video.as_deref() {
            Some(id) => subtitles::human(&service, id, duration_ms, filename.as_deref()).await,
            None => vec![],
        };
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
        for round in 0..8 {
            if stale() {
                return;
            }
            let mut all = humans.clone();
            all.extend(candidates.lock().unwrap().iter().cloned());
            let synced = checker.check(&all).await;
            post(gen, SubUpdate::Synced(synced, round == 7));
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    });
}

fn on_subtitles(update: SubUpdate) {
    match update {
        SubUpdate::Status(status) => p(|p| p.subs.status = status),
        SubUpdate::NoSpeech(candidates) => p(|p| {
            p.subs.no_speech = true;
            p.subs.unsynced = candidates;
            p.subs.status = "Não deu para medir a fala deste vídeo: as legendas aparecem sem ajuste automático (use o atraso se precisar).".into();
        }),
        SubUpdate::Synced(synced, done) => {
            let count = synced.len();
            p(|p| {
                p.subs.synced = synced;
                p.subs.status = match (count, done) {
                    (0, true) => "Nenhuma legenda dos addons encaixou neste vídeo.".into(),
                    (0, false) => "Alinhando as legendas à fala do vídeo…".into(),
                    (n, _) => format!("{n} legenda{} em sincronia com a fala.", if n == 1 { "" } else { "s" }),
                };
            });
            // The best one in the account's language, unless the user picked.
            if !p(|p| p.subs.user_chose) && count > 0 {
                let preferred = preferred_language();
                let best = p(|p| {
                    p.subs
                        .synced
                        .iter()
                        .filter(|s| s.lang == preferred)
                        .max_by(|a, b| a.score.partial_cmp(&b.score).unwrap_or(std::cmp::Ordering::Equal))
                        .map(|s| s.path.clone())
                });
                if let Some(path) = best {
                    p(|p| p.subs.lang = preferred.clone());
                    select_subtitle(&format!("s:{}", path.display()));
                    p(|p| p.subs.user_chose = false);
                }
            }
        }
    }
    rebuild_subtitle_menu();
}

/// Opens a details page source in VLC (a torrent through this app's engine).
pub fn external(group: usize, index: usize) {
    let view = backend::view("meta_details");
    let stream = &view["streamGroups"][group]["streams"][index];
    match stream["kind"].as_str().unwrap_or("") {
        "torrent" => {
            let Some(source) = backend::torrent_at(group, index) else { return };
            toast("Preparando o torrent para o VLC…");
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
            None => toast("Esta fonte não tem um endereço para o VLC."),
        },
    }
}

#[allow(dead_code)]
fn unused(_: &App) {}
