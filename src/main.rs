//! Stremio Fork desktop, native: a Slint interface (GPU, OpenGL), libmpv for
//! video in the same window, stremio-core for the catalog and account, and
//! librqbit for torrents. No browser engine, no web page, no Node.js.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod avatar;
mod backend;
mod companion;
mod extras;
mod faces;
mod flags;
mod frames;
mod i18n;
mod images;
mod integrations;
mod intro;
mod languages;
mod lists;
mod live;
mod mpv;
mod party;
mod player;
mod screens;
mod seasons;
mod segments;
mod settings;
mod shortcuts;
mod stats;
mod store;
mod streams;
mod subtitles;
mod taste;
mod themes;
mod torrent;
mod tray;
mod xray;

use glow::HasContext;
use slint::ComponentHandle;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

slint::include_modules!();

/// The async runtime (the core's, shared: one pool of threads for everything).
pub fn runtime() -> &'static tokio::runtime::Runtime {
    &stremio_mobile::app::env::TOKIO
}

/// "Termina às 22:47", with this much left and playing from now.
pub fn ends_at(seconds: f64) -> String {
    let end = chrono::Local::now() + chrono::Duration::milliseconds((seconds.max(0.0) * 1000.0) as i64);
    i18n::trf("Termina às {}", &[&end.format("%H:%M").to_string()])
}

pub fn clock(seconds: f32) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// The mini player's texture: mpv draws into it, then it is copied into the
/// window's corner after the interface.
struct MiniTarget {
    fbo: glow::Framebuffer,
    texture: glow::Texture,
    size: (i32, i32),
}

struct Video {
    renderer: Option<mpv::Renderer>,
    gl: Option<glow::Context>,
    mini: Option<MiniTarget>,
    /// mpv's render context could not be made (no retry every frame).
    failed: bool,
}

/// The mini player's place in the window (physical pixels, from the top left),
/// as laid out in app.slint: 320×180 at 16 px from the right, above a 36 px bar.
fn mini_rect(window: &slint::Window) -> (i32, i32, i32, i32) {
    let scale = window.scale_factor();
    let size = window.size();
    let w = (320.0 * scale) as i32;
    let h = (180.0 * scale) as i32;
    let x = size.width as i32 - ((336.0 * scale) as i32);
    let y = size.height as i32 - (((16.0 + 36.0 + 180.0) * scale) as i32);
    (x, y, w, h)
}

fn save_geometry(app: &App) {
    let window = app.window();
    if window.is_fullscreen() || player::active() && app.get_pip() {
        return;
    }
    let (position, size) = (window.position(), window.size());
    let maximized = window.is_maximized();
    settings::update(|s| {
        s.maximized = maximized;
        if !maximized && size.width >= 400 && size.height >= 260 {
            s.window = Some((position.x, position.y, size.width, size.height));
        }
    });
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    settings::stage("main");
    let args: Vec<String> = std::env::args().skip(1).collect();
    // For packaging checks: is libmpv found and working? (exit code)
    if args.first().map(String::as_str) == Some("--check-mpv") {
        let mpv = mpv::Mpv::new(&[("vo", "null"), ("ao", "null")])?;
        println!("{}", mpv.get_string("mpv-version").unwrap_or_default());
        return Ok(());
    }
    // One instance: a later one hands its link to this one and quits.
    let Ok(instance) = integrations::single_instance(&args) else { return Ok(()) };
    settings::stage("single instance");
    integrations::register_links();
    settings::stage("links registered");

    // The interface's compiled GL programs, kept between starts (see vendor/femtovg).
    std::env::set_var("FEMTOVG_PROGRAM_CACHE", settings::cache_dir().join("gl-programs"));
    // OpenGL, so mpv can draw into the same context as the interface.
    slint::BackendSelector::new().require_opengl().select()?;
    settings::stage("backend selected");
    let app = App::new()?;
    settings::stage("interface created");
    screens::init(&app);

    let config = settings::get();
    if let Some((x, y, w, h)) = config.window {
        app.window().set_size(slint::PhysicalSize::new(w, h));
        app.window().set_position(slint::PhysicalPosition::new(x, y));
    }
    if config.maximized {
        app.window().set_maximized(true);
    }

    // The title bar in the theme's colors, once the window exists (the theme
    // was applied before it did).
    {
        let weak = app.as_weak();
        let timer = Rc::new(slint::Timer::default());
        let keep = timer.clone();
        let mut tries = 0;
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(100), move || {
            tries += 1;
            let applied = weak.upgrade().is_some_and(|app| extras::window_theme(&app, app.global::<Theme>().get_light()));
            if applied || tries > 100 {
                keep.stop();
            }
        });
    }

    // A window that fits the screen (the default size is taller than small laptop
    // screens), once it exists: 50 ms after the start it may not yet.
    {
        let weak = app.as_weak();
        let saved = config.window.is_some();
        let maximized = config.maximized;
        let timer = Rc::new(slint::Timer::default());
        let keep = timer.clone();
        let mut tries = 0;
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(50), move || {
            use slint::winit_030::{winit, WinitWindowAccessor};
            tries += 1;
            let Some(app) = weak.upgrade() else { return };
            let done = app.window().with_winit_window(|w: &winit::window::Window| {
                if maximized || w.is_maximized() {
                    return true;
                }
                let Some(monitor) = w.current_monitor() else { return false };
                let (mp, ms) = (monitor.position(), monitor.size());
                let outer = w.outer_size();
                let position = w.outer_position().unwrap_or_default();
                let fits = position.x >= mp.x
                    && position.y >= mp.y
                    && position.x + outer.width as i32 <= mp.x + ms.width as i32
                    && position.y + outer.height as i32 <= mp.y + ms.height as i32;
                if saved && fits {
                    return true;
                }
                let width = (ms.width as f64 * 0.9).min(outer.width.max(1280) as f64) as u32;
                let height = (ms.height as f64 * 0.86).min(outer.height.max(760) as f64) as u32;
                let _ = w.request_inner_size(winit::dpi::PhysicalSize::new(width, height));
                let x = mp.x + (ms.width as i32 - width as i32) / 2;
                let y = mp.y + ((ms.height as i32 - height as i32) / 2 - 20).max(0);
                w.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                true
            });
            if done == Some(true) || tries > 200 {
                keep.stop();
            }
        });
    }

    let mpv = player::create()?;
    settings::stage("mpv created");
    let video = Rc::new(RefCell::new(Video { renderer: None, gl: None, mini: None, failed: false }));
    {
        let mpv = mpv.clone();
        let video = video.clone();
        let weak = app.as_weak();
        app.window().set_rendering_notifier(move |state, api| match state {
            slint::RenderingState::RenderingSetup => {
                settings::stage("GL ready");
                if let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api {
                    let gl = unsafe { glow::Context::from_loader_function_cstr(|name| get_proc_address(name)) };
                    let mut video = video.borrow_mut();
                    video.gl = Some(gl);
                    // mpv's render context is made when a video first plays (below):
                    // made here, it held the first frame back by about half a second.
                    video.failed = false;
                    VIDEO_READY.with(|r| r.set(false));
                }
            }
            slint::RenderingState::BeforeRendering => {
                let Some(app) = weak.upgrade() else { return };
                if !player::active() {
                    return;
                }
                let mut video = video.borrow_mut();
                if video.renderer.is_none() && !video.failed {
                    if let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api {
                        let weak = weak.clone();
                        // mpv has a new frame: ask Slint for a redraw, on its thread.
                        let on_frame = Box::new(move || {
                            let weak = weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(app) = weak.upgrade() {
                                    app.window().request_redraw();
                                }
                            });
                        });
                        match mpv.renderer(get_proc_address, on_frame) {
                            Ok(r) => video.renderer = Some(r),
                            Err(e) => {
                                settings::log(format!("video: {e}"));
                                video.failed = true;
                            }
                        }
                        settings::stage("mpv renderer ready");
                        VIDEO_READY.with(|r| r.set(true));
                    }
                }
                let Video { renderer, gl, mini, .. } = &mut *video;
                let (Some(renderer), Some(gl)) = (renderer.as_ref(), gl.as_ref()) else { return };
                if !player::loaded() {
                    unsafe {
                        gl.clear_color(0.0, 0.0, 0.0, 1.0);
                        gl.clear(glow::COLOR_BUFFER_BIT);
                    }
                    return;
                }
                if player::mini() {
                    let (_, _, w, h) = mini_rect(app.window());
                    if mini.as_ref().map(|m| m.size != (w, h)).unwrap_or(true) {
                        unsafe {
                            if let Some(old) = mini.take() {
                                gl.delete_framebuffer(old.fbo);
                                gl.delete_texture(old.texture);
                            }
                            let texture = gl.create_texture().unwrap();
                            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
                            gl.bind_texture(glow::TEXTURE_2D, None);
                            let fbo = gl.create_framebuffer().unwrap();
                            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
                            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                            *mini = Some(MiniTarget { fbo, texture, size: (w, h) });
                        }
                    }
                    if let Some(target) = mini.as_ref() {
                        renderer.render_to(target.fbo.0.get() as i32, w, h, true);
                        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, None) };
                    }
                } else {
                    let size = app.window().size();
                    renderer.render(size.width as i32, size.height as i32);
                }
            }
            slint::RenderingState::AfterRendering => {
                FIRST_FRAME.with(|f| if !f.replace(true) { settings::stage("first frame") });
                let Some(app) = weak.upgrade() else { return };
                // While a video plays, the next frame is drawn right after this
                // one (mpv's own wake-up does not always reach the window).
                if player::active() && !app.get_paused() {
                    app.window().request_redraw();
                }
                if !player::mini() {
                    return;
                }
                let video = video.borrow();
                let (Some(gl), Some(target)) = (video.gl.as_ref(), video.mini.as_ref()) else { return };
                let (x, y, w, h) = mini_rect(app.window());
                let height = app.window().size().height as i32;
                // GL counts rows from the bottom.
                let bottom = height - y - h;
                unsafe {
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(target.fbo));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
                    gl.blit_framebuffer(0, 0, target.size.0, target.size.1, x, bottom, x + w, bottom + h, glow::COLOR_BUFFER_BIT, glow::LINEAR);
                    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                }
            }
            slint::RenderingState::RenderingTeardown => {
                let mut video = video.borrow_mut();
                video.renderer.take();
                VIDEO_READY.with(|r| r.set(false));
                let target = video.mini.take();
                if let (Some(gl), Some(target)) = (video.gl.as_ref(), target) {
                    unsafe {
                        gl.delete_framebuffer(target.fbo);
                        gl.delete_texture(target.texture);
                    }
                }
            }
            _ => {}
        })?;
    }

    wire(&app);
    // Files dropped on the window: a subtitle while playing, a video or torrent otherwise.
    {
        use slint::winit_030::{winit, EventResult, WinitWindowAccessor};
        app.window().on_winit_window_event(|_, event| {
            if let winit::event::WindowEvent::DroppedFile(path) = event {
                player::dropped(path);
            }
            EventResult::Propagate
        });
    }
    // The person's recommendations, once the library has loaded.
    slint::Timer::single_shot(Duration::from_secs(6), || extras::refresh_picks(false));

    // stremio-core: events come on its threads, the interface reads on its own.
    let data = settings::data_dir();
    backend::start(data.join("core"), |event| {
        let _ = slint::invoke_from_event_loop(move || screens::on_core_event(&event));
    })?;
    settings::stage("core started");
    images::trim_cache();
    runtime().spawn(async move {
        if let Err(e) = torrent::start(settings::data_dir().join("torrents")).await {
            settings::log(&e);
        }
    });
    screens::show_cached_board();
    backend::load_board();
    screens::refresh_account();
    // What the core loaded from disk raises no change event: read it now,
    // and again once the stored profile and library are surely in.
    screens::refresh_continue();
    slint::Timer::single_shot(Duration::from_millis(1500), || {
        screens::refresh_continue();
        screens::refresh_account();
    });

    // Links from later instances (and this one's arguments).
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    integrations::listen(instance, tx.clone());
    for arg in &args {
        let _ = tx.send(format!("open {arg}"));
    }

    // Tray icon: show the window, keep it on top, quit (none on Linux).
    let tray = Rc::new(RefCell::new(None::<tray::Tray>));
    {
        let tray = tray.clone();
        slint::Timer::single_shot(Duration::from_millis(300), move || *tray.borrow_mut() = tray::Tray::new());
    }

    // Small chores, a few times a second.
    let chores = slint::Timer::default();
    {
        let weak = app.as_weak();
        let tray = tray.clone();
        chores.start(slint::TimerMode::Repeated, Duration::from_millis(150), move || {
            let Some(app) = weak.upgrade() else { return };
            screens::images_arrived();
            while let Ok(line) = rx.try_recv() {
                if line == "show" {
                    show_window(&app);
                } else if let Some(link) = line.strip_prefix("open ") {
                    show_window(&app);
                    match integrations::parse_link(link) {
                        Some(link) => screens::open_link(link),
                        None => screens::toast(&crate::i18n::tr("Link não reconhecido.")),
                    }
                }
            }
            let actions = tray.borrow().as_ref().map(tray::Tray::actions).unwrap_or_default();
            for action in actions {
                match action {
                    tray::Action::Show => show_window(&app),
                    tray::Action::Quit => {
                        save_geometry(&app);
                        player::shutdown();
                        let _ = slint::quit_event_loop();
                    }
                    tray::Action::OnTop(on) => {
                        use slint::winit_030::{winit, WinitWindowAccessor};
                        app.window().with_winit_window(|w: &winit::window::Window| {
                            w.set_window_level(if on { winit::window::WindowLevel::AlwaysOnTop } else { winit::window::WindowLevel::Normal })
                        });
                    }
                }
            }
        });
    }
    let ticks = slint::Timer::default();
    ticks.start(slint::TimerMode::Repeated, Duration::from_millis(250), player::tick);
    let link_poll = slint::Timer::default();
    link_poll.start(slint::TimerMode::Repeated, Duration::from_secs(3), screens::poll_link);
    let ends = slint::Timer::default();
    ends.start(slint::TimerMode::Repeated, Duration::from_secs(10), screens::show_ends);
    // The splash goes once the home has rows, or after a few seconds anyway.
    {
        let weak = app.as_weak();
        slint::Timer::single_shot(Duration::from_secs(4), move || {
            if let Some(app) = weak.upgrade() {
                app.set_splash(false);
            }
        });
    }
    if config.check_updates {
        runtime().spawn(async {
            if let Some((version, page)) = integrations::newer_release().await {
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = screens::app() {
                        app.set_update_available(version.into());
                        UPDATE_PAGE.with(|p| *p.borrow_mut() = page);
                    }
                });
            }
        });
    }

    {
        let weak = app.as_weak();
        app.window().on_close_requested(move || {
            if let Some(app) = weak.upgrade() {
                save_geometry(&app);
            }
            player::shutdown();
            slint::CloseRequestResponse::HideWindow
        });
    }

    settings::stage("showing window");
    app.show()?;
    settings::stage("event loop");
    app.run()?;
    player::shutdown();
    // The renderer goes before the player.
    video.borrow_mut().renderer.take();
    drop(tray);
    drop(app);
    drop(mpv);
    player::destroy();
    // Everything is saved by now; mpv's and the torrent engine's threads
    // need no orderly teardown, so they are not waited for.
    std::process::exit(0)
}

thread_local! {
    static FIRST_FRAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static UPDATE_PAGE: RefCell<String> = const { RefCell::new(String::new()) };
    static VIDEO_READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// mpv's render context exists (or could not be made). A file opened before
/// it exists plays without picture, so `player::load` waits for it.
pub fn video_ready() -> bool {
    VIDEO_READY.with(|r| r.get())
}

fn show_window(app: &App) {
    use slint::winit_030::{winit, WinitWindowAccessor};
    let _ = app.show();
    app.window().with_winit_window(|w: &winit::window::Window| {
        w.set_minimized(false);
        w.focus_window();
    });
}

/// The interface's callbacks.
fn wire(app: &App) {
    app.on_clock(|s| clock(s).into());

    // Navigation
    app.on_navigate(screens::navigate);
    app.on_back(screens::back);
    app.on_search(|q| screens::search(&q));
    app.on_open_item(|item| screens::open_item(&item));
    app.on_open_link(|link| {
        if let Some(link) = integrations::parse_link(&link) {
            screens::open_link(link);
        }
    });
    app.on_remove_continue(|item| backend::remove_from_library(&item.id));

    // Discover, library
    app.on_discover_select(|kind, index| backend::discover_select(&kind, index.max(0) as usize));
    app.on_discover_more(screens::discover_more);
    app.on_library_type(screens::library_type);

    // Details
    app.on_save_suggestion(|item| {
        if !backend::save_suggestion(&item.id, &item.kind) {
            screens::toast(&i18n::tr("Título indisponível. Tente novamente."));
        }
    });
    app.on_toggle_library(backend::toggle_library);
    app.on_select_season(screens::select_season);
    app.on_select_episode(|e| screens::select_episode(&e));
    app.global::<Posters>().on_want(|url| images::want_poster(&url));

    // Keyboard outside the player: an arrow a screen does not handle moves the
    // focus like Tab / Shift+Tab; Escape closes the page opened on top.
    let weak = app.as_weak();
    app.global::<Nav>().on_step(move |forward| {
        let weak = weak.clone();
        // After the current key event: Slint handles a Tab nobody took.
        slint::Timer::single_shot(Duration::ZERO, move || {
            let Some(app) = weak.upgrade() else { return };
            let key: slint::SharedString = if forward { slint::platform::Key::Tab.into() } else { slint::platform::Key::Backtab.into() };
            app.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: key.clone() });
            app.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: key });
        });
    });
    app.global::<Nav>().on_escape(|| {
        if player::active() {
            player::key(&slint::SharedString::from(slint::platform::Key::Escape));
            return;
        }
        if let Some(app) = screens::app() {
            if matches!(app.get_page(), screens::DETAILS | screens::SEARCH | screens::STATS) {
                screens::back();
            }
        }
    });
    app.on_toggle_watched(|e| backend::mark_video_watched(&e.id, !e.watched));
    app.on_sort_sources(screens::sort_sources);
    app.on_filter_addon(screens::filter_addon);
    app.on_play_source(|s| player::play_source(s.group as usize, s.index as usize));
    app.on_external_source(|s| player::external(s.group as usize, s.index as usize));
    app.on_close_streams(screens::close_streams);

    // Addons
    app.on_install_addon(|url| screens::install_addon(&url));
    app.on_channel_addons(screens::channel_addons);
    app.on_install_community(|url| backend::install_remote(&url));
    app.on_addon_type(|i| backend::remote_addons_type(i.max(0) as usize));
    app.on_uninstall_addon(|url| backend::uninstall_addon(&url));
    app.on_disable_addon(|url, disabled| {
        backend::set_addon_disabled(&url, disabled);
        screens::refresh_addons();
    });
    app.on_open_addon_page(|url| integrations::open_in_browser(&url));

    // Settings, account
    app.on_login(|email, password| {
        if let Some(app) = screens::app() {
            app.set_login_error("".into());
        }
        backend::login(email.trim(), &password);
    });
    app.on_login_link(screens::login_link);
    app.on_logout(backend::logout);
    app.on_set_anime4k(|i| {
        let mode = screens::ANIME4K.get(i.max(0) as usize).map(|(k, _)| *k).unwrap_or("off");
        settings::update(|s| s.anime4k = mode.into());
        player::set_anime4k(mode);
    });
    app.on_set_sharpness(|i| {
        let level = screens::SHARPNESS.get(i.max(0) as usize).map_or("off", |(k, _)| *k);
        settings::update(|s| s.sharpness = level.into());
        player::set_sharpness(level);
    });
    app.on_set_debanding(|i| {
        let level = screens::DEBANDING.get(i.max(0) as usize).map_or("normal", |(k, _)| *k);
        settings::update(|s| s.debanding = level.into());
        player::set_debanding(level);
    });
    app.on_set_own_shaders(|on| {
        settings::update(|s| s.own_shaders = on);
        player::set_own_shaders(on);
    });
    app.on_set_hardware_decoding(|on| {
        settings::update(|s| s.hardware_decoding = on);
        player::set_hardware_decoding(on);
    });
    app.on_set_discord(|on| {
        settings::update(|s| s.discord = on);
        if !on {
            integrations::discord_clear();
        }
    });
    app.on_set_check_updates(|on| settings::update(|s| s.check_updates = on));
    app.on_set_subgen(|url| {
        settings::update(|s| s.subgen_url = url.trim().trim_end_matches('/').to_owned());
        screens::toast(&crate::i18n::tr("Endereço do Subgen salvo."));
    });
    app.on_set_default_sort(|i| {
        let key = screens::SORTS.get(i.max(0) as usize).map(|(_, k, _)| *k).unwrap_or("best");
        settings::update(|s| s.sort = key.into());
        screens::sort_sources(i);
    });
    app.on_open_update(|| UPDATE_PAGE.with(|p| integrations::open_in_browser(&p.borrow())));

    // Player
    app.on_toggle_pause(player::toggle_pause);
    app.on_seek(player::seek_bar);
    app.on_skip(player::skip);
    app.on_pick_scene(player::pick_scene);
    app.on_set_volume(player::set_volume);
    app.on_toggle_mute(player::toggle_mute);
    app.on_select_audio(|id| player::select_audio(&id));
    app.on_select_subtitle_language(|id| player::select_subtitle_language(&id));
    app.on_select_subtitle(|id| player::select_subtitle(&id));
    app.on_subtitle_delay_by(player::subtitle_delay_by);
    app.on_set_speed(player::set_speed);
    app.on_do_skip_intro(player::skip_intro);
    app.on_play_next(player::play_next);
    app.on_close_player(player::close);
    app.on_minimize_player(player::minimize);
    app.on_expand_player(player::expand);
    app.on_toggle_fullscreen(player::toggle_fullscreen);
    app.on_toggle_pip(player::toggle_pip);
    app.on_frame_step(player::frame_step);
    app.on_player_key(|text| player::key(&text));
    app.on_activity(player::activity);

    // Player extras
    app.on_preview_at(player::preview_at);
    app.on_ab_loop(player::ab_loop);
    app.on_toggle_tech(player::toggle_tech);
    app.on_mark_segment(|kind, what| player::mark_segment(&kind, what));
    app.on_generate_ai(player::generate_ai);
    app.on_load_subtitle(|text| player::load_subtitle(&text));
    app.on_pick_subtitle_file(player::pick_subtitle_file);
    app.on_set_xray(player::set_xray);
    app.on_set_scenes(|on| settings::update(|s| s.scenes = on));
    app.on_set_sync_subtitles(|on| settings::update(|s| s.sync_subtitles = on));
    app.on_set_find_intros(|on| settings::update(|s| s.find_intros = on));
    app.on_channel_step(live::step);
    app.on_tune(|item| live::tune(&item.id));

    // Watch party
    app.on_party_create(party::create);
    app.on_party_join(|room| party::join(&room));
    app.on_party_leave(party::leave);
    app.on_party_emote(|e| party::emote(&e));
    app.on_set_theater(|on| {
        settings::update(|s| s.theater = on);
        if let Some(app) = screens::app() {
            app.set_theater(on);
        }
    });
    app.on_avatar_cycle(|part| {
        let code = if part == "random" { avatar::random() } else { avatar::cycle(&party::my_avatar(), &part) };
        settings::update(|s| s.avatar = code);
        party::avatar_changed();
    });
    app.on_set_party_name(|name| {
        settings::update(|s| s.party_name = name.trim().chars().take(32).collect());
        party::refresh();
        screens::toast(&i18n::tr("Nome salvo."));
    });

    // Content extras
    app.on_set_filter(|kind, index| screens::set_filter(&kind, index));
    app.on_library_list_select(extras::library_list_select);
    app.on_toggle_list(|list| extras::toggle_list(&list));

    // Settings extras
    app.on_set_language(extras::set_language);
    app.on_set_theme(extras::set_theme);
    app.on_load_theme_link(|url| extras::load_theme_link(&url));
    app.on_set_cache_mib(|size| {
        let size = size.clamp(32, 512);
        settings::update(|s| s.cache_mib = size as u32);
        if let Some(app) = screens::app() {
            app.set_cache_mib(size);
        }
    });
    app.on_set_seek_step(|step| {
        let step = step.clamp(1, 30);
        settings::update(|s| s.seek_step = step as u32);
        if let Some(app) = screens::app() {
            app.set_seek_step(step);
        }
    });
    app.on_set_auto_fallback(|on| settings::update(|s| s.auto_fallback = on));
    app.on_set_sub_size(extras::set_sub_size);
    app.on_set_sub_offset(extras::set_sub_offset);
    app.on_set_sub_color(|kind, index| extras::set_sub_color(&kind, index));
    app.on_set_tone_mapping(extras::set_tone_mapping);
    app.on_set_hdr_passthrough(extras::set_hdr_passthrough);
    app.on_refresh_compat(extras::refresh_settings);
    app.on_set_shortcut(|index, text| extras::set_shortcut(index, &text));
    app.on_reset_shortcuts(extras::reset_shortcuts);
}
