//! Stremio Fork desktop, native: Slint interface over libmpv video.
//! Usage for now: stremio-native <video URL or file> [title]

mod mpv;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

slint::include_modules!();

fn clock(seconds: f32) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let media = args.next().ok_or("usage: stremio-native <video URL or file> [title]")?;
    let title = args.next().unwrap_or_else(|| media.rsplit('/').next().unwrap_or(&media).to_string());

    // OpenGL, so mpv can draw into the same context as the interface.
    slint::BackendSelector::new().require_opengl().select()?;

    let app = App::new()?;
    app.set_media_title(title.into());
    app.on_clock(|s| clock(s).into());

    let player = Arc::new(mpv::Mpv::new(&[
        ("hwdec", "auto-safe"),
        ("log-file", &std::env::var("STREMIO_MPV_LOG").unwrap_or_default()),
        ("keep-open", "yes"),
        ("cache", "yes"),
        ("demuxer-max-bytes", "150MiB"),
    ])?);

    let renderer: Rc<RefCell<Option<mpv::Renderer>>> = Rc::new(RefCell::new(None));
    {
        let player = player.clone();
        let renderer = renderer.clone();
        let weak = app.as_weak();
        let media = media.clone();
        app.window().set_rendering_notifier(move |state, api| match state {
            slint::RenderingState::RenderingSetup => {
                if let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api {
                    let weak = weak.clone();
                    // mpv has a new frame: ask Slint for a redraw, on its thread.
                    let on_frame = Box::new(move || {
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = weak.upgrade() { app.window().request_redraw(); }
                        });
                    });
                    match player.renderer(get_proc_address, on_frame) {
                        Ok(r) => {
                            *renderer.borrow_mut() = Some(r);
                            // mpv needs somewhere to draw before it opens the video.
                            player.command(&["loadfile", &media]);
                        }
                        Err(e) => eprintln!("video: {e}"),
                    }
                }
            }
            slint::RenderingState::BeforeRendering => {
                if let (Some(r), Some(app)) = (renderer.borrow().as_ref(), weak.upgrade()) {
                    let size = app.window().size();
                    r.render(size.width as i32, size.height as i32);
                }
            }
            slint::RenderingState::RenderingTeardown => { renderer.borrow_mut().take(); }
            _ => {}
        })?;
    }

    {
        let player = player.clone();
        app.on_toggle_pause(move || {
            let paused = player.get_flag("pause").unwrap_or(false);
            player.set_flag("pause", !paused);
        });
    }
    {
        let player = player.clone();
        app.on_seek(move |to| player.command(&["seek", &to.to_string(), "absolute"]));
    }
    {
        let player = player.clone();
        app.on_skip(move |by| player.command(&["seek", &by.to_string(), "relative"]));
    }

    // The interface reads mpv's state four times a second.
    let timer = slint::Timer::default();
    {
        let player = player.clone();
        let weak = app.as_weak();
        timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(250), move || {
            let Some(app) = weak.upgrade() else { return };
            let duration = player.get_f64("duration").unwrap_or(0.0);
            app.set_duration(duration as f32);
            app.set_position(player.get_f64("time-pos").unwrap_or(0.0) as f32);
            app.set_paused(player.get_flag("pause").unwrap_or(false));
            app.set_loading(duration <= 0.0 || player.get_flag("paused-for-cache").unwrap_or(false));
        });
    }

    app.run()?;
    // The renderer goes before the player.
    renderer.borrow_mut().take();
    Ok(())
}
