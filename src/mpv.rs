//! libmpv, loaded at run time from libmpv-2.dll (the one Stremio's desktop
//! app already ships), rendering through mpv's OpenGL render API into the
//! window's own GL context: the video is drawn under the Slint interface, in
//! the same window, by the GPU. No second window, no browser.

use libloading::Library;
use std::ffi::{c_char, c_double, c_int, c_void, CStr, CString};
use std::sync::Arc;

#[repr(C)]
struct Handle(c_void);
#[repr(C)]
struct RenderContext(c_void);

#[repr(C)]
struct RenderParam {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct OpenGlInitParams {
    get_proc_address: unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct OpenGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

#[repr(C)]
struct Event {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

const RENDER_PARAM_INVALID: c_int = 0;
const RENDER_PARAM_API_TYPE: c_int = 1;
const RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const RENDER_PARAM_OPENGL_FBO: c_int = 3;
const RENDER_PARAM_FLIP_Y: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;
const FORMAT_FLAG: c_int = 3;
const EVENT_SHUTDOWN: c_int = 1;

type Create = unsafe extern "C" fn() -> *mut Handle;
type Initialize = unsafe extern "C" fn(*mut Handle) -> c_int;
type SetOptionString = unsafe extern "C" fn(*mut Handle, *const c_char, *const c_char) -> c_int;
type Command = unsafe extern "C" fn(*mut Handle, *mut *const c_char) -> c_int;
type GetProperty = unsafe extern "C" fn(*mut Handle, *const c_char, c_int, *mut c_void) -> c_int;
type GetPropertyString = unsafe extern "C" fn(*mut Handle, *const c_char) -> *mut c_char;
type SetPropertyString = unsafe extern "C" fn(*mut Handle, *const c_char, *const c_char) -> c_int;
type Free = unsafe extern "C" fn(*mut c_void);
type SetProperty = unsafe extern "C" fn(*mut Handle, *const c_char, c_int, *mut c_void) -> c_int;
type WaitEvent = unsafe extern "C" fn(*mut Handle, c_double) -> *mut Event;
type Wakeup = unsafe extern "C" fn(*mut Handle);
type TerminateDestroy = unsafe extern "C" fn(*mut Handle);
type RenderCreate = unsafe extern "C" fn(*mut *mut RenderContext, *mut Handle, *mut RenderParam) -> c_int;
type RenderSetUpdateCallback = unsafe extern "C" fn(*mut RenderContext, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
type RenderUpdate = unsafe extern "C" fn(*mut RenderContext) -> u64;
type RenderRender = unsafe extern "C" fn(*mut RenderContext, *mut RenderParam) -> c_int;
type RenderFree = unsafe extern "C" fn(*mut RenderContext);

struct Api {
    _lib: Library,
    create: Create,
    initialize: Initialize,
    set_option_string: SetOptionString,
    command: Command,
    get_property: GetProperty,
    get_property_string: GetPropertyString,
    set_property_string: SetPropertyString,
    free: Free,
    set_property: SetProperty,
    wait_event: WaitEvent,
    wakeup: Wakeup,
    terminate_destroy: TerminateDestroy,
    render_create: RenderCreate,
    render_set_update_callback: RenderSetUpdateCallback,
    render_update: RenderUpdate,
    render_render: RenderRender,
    render_free: RenderFree,
}

/// libmpv: next to the program (the Windows zip, the Linux package), in the
/// macOS app's Frameworks, then the system's (Linux packages, Homebrew).
fn library() -> Result<Library, libloading::Error> {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    let mut candidates: Vec<std::ffi::OsString> = Vec::new();
    let names: &[&str] = if cfg!(windows) {
        &["libmpv-2.dll", "mpv-2.dll"]
    } else if cfg!(target_os = "macos") {
        &["libmpv.2.dylib", "libmpv.dylib"]
    } else {
        &["libmpv.so.2", "libmpv.so.1", "libmpv.so"]
    };
    for name in names {
        if let Some(here) = &here {
            candidates.push(here.join(name).into());
            candidates.push(here.join("lib").join(name).into());
            candidates.push(here.join("../Frameworks").join(name).into());
        }
        if cfg!(target_os = "macos") {
            candidates.push(format!("/opt/homebrew/lib/{name}").into());
            candidates.push(format!("/usr/local/lib/{name}").into());
        }
        candidates.push((*name).into());
    }
    // The error worth showing is that of a file that is there but does not
    // load (a missing library of its own), not of the last name tried.
    let (mut found, mut last) = (None, None);
    for candidate in candidates {
        let path = std::path::Path::new(&candidate);
        let present = path.is_absolute();
        if present && !path.exists() {
            continue;
        }
        match unsafe { Library::new(&candidate) } {
            Ok(lib) => return Ok(lib),
            Err(e) if present && found.is_none() => found = Some(e),
            Err(e) => last = Some(e),
        }
    }
    Err(found.or(last).unwrap_or(libloading::Error::DlOpenUnknown))
}

impl Api {
    fn load() -> Result<Api, String> {
        unsafe {
            let lib = library().map_err(|e| format!("libmpv: {e}"))?;
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get(concat!($name, "\0").as_bytes()).map_err(|e| format!("{}: {e}", $name))?
                };
            }
            Ok(Api {
                create: sym!("mpv_create"),
                initialize: sym!("mpv_initialize"),
                set_option_string: sym!("mpv_set_option_string"),
                command: sym!("mpv_command"),
                get_property: sym!("mpv_get_property"),
                get_property_string: sym!("mpv_get_property_string"),
                set_property_string: sym!("mpv_set_property_string"),
                free: sym!("mpv_free"),
                set_property: sym!("mpv_set_property"),
                wait_event: sym!("mpv_wait_event"),
                wakeup: sym!("mpv_wakeup"),
                terminate_destroy: sym!("mpv_terminate_destroy"),
                render_create: sym!("mpv_render_context_create"),
                render_set_update_callback: sym!("mpv_render_context_set_update_callback"),
                render_update: sym!("mpv_render_context_update"),
                render_render: sym!("mpv_render_context_render"),
                render_free: sym!("mpv_render_context_free"),
                _lib: lib,
            })
        }
    }
}

/// One mpv instance. Safe to share between threads (libmpv is thread-safe).
pub struct Mpv {
    api: Arc<Api>,
    handle: *mut Handle,
    events: Option<std::thread::JoinHandle<()>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

unsafe impl Send for Mpv {}
unsafe impl Sync for Mpv {}

struct SendPtr(*mut Handle);
unsafe impl Send for SendPtr {}

impl Mpv {
    pub fn new(options: &[(&str, &str)]) -> Result<Mpv, String> {
        let api = Arc::new(Api::load()?);
        unsafe {
            let handle = (api.create)();
            if handle.is_null() {
                return Err("mpv_create failed".into());
            }
            // Video goes through the render API into our window, unless the
            // caller says otherwise (vo=null: an audio-only sampler).
            let default_vo = [("vo", "libmpv")];
            let vo = if options.iter().any(|(n, _)| *n == "vo") { &[][..] } else { &default_vo[..] };
            for (name, value) in vo.iter().chain(options.iter()) {
                let (n, v) = (CString::new(*name).unwrap(), CString::new(*value).unwrap());
                (api.set_option_string)(handle, n.as_ptr(), v.as_ptr());
            }
            if (api.initialize)(handle) < 0 {
                return Err("mpv_initialize failed".into());
            }
            // Drain mpv's event queue; the UI reads properties instead.
            // mpv must not be destroyed while this thread waits on it: Drop
            // raises `stop`, wakes the thread, joins it, then destroys.
            let events_api = api.clone();
            let ptr = SendPtr(handle);
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stopping = stop.clone();
            let events = std::thread::spawn(move || {
                let ptr = ptr;
                loop {
                    let event = (events_api.wait_event)(ptr.0, -1.0);
                    if stopping.load(std::sync::atomic::Ordering::SeqCst) || event.is_null() || (*event).event_id == EVENT_SHUTDOWN {
                        break;
                    }
                }
            });
            Ok(Mpv { api, handle, events: Some(events), stop })
        }
    }

    pub fn command(&self, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| CString::new(*a).unwrap()).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe { (self.api.command)(self.handle, ptrs.as_mut_ptr()) };
    }

    pub fn get_f64(&self, name: &str) -> Option<f64> {
        let name = CString::new(name).unwrap();
        let mut value: c_double = 0.0;
        let status = unsafe { (self.api.get_property)(self.handle, name.as_ptr(), FORMAT_DOUBLE, &mut value as *mut _ as *mut c_void) };
        (status >= 0).then_some(value)
    }

    pub fn get_flag(&self, name: &str) -> Option<bool> {
        let name = CString::new(name).unwrap();
        let mut value: c_int = 0;
        let status = unsafe { (self.api.get_property)(self.handle, name.as_ptr(), FORMAT_FLAG, &mut value as *mut _ as *mut c_void) };
        (status >= 0).then_some(value != 0)
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let name = CString::new(name).unwrap();
        unsafe {
            let value = (self.api.get_property_string)(self.handle, name.as_ptr());
            if value.is_null() {
                return None;
            }
            let text = CStr::from_ptr(value).to_string_lossy().into_owned();
            (self.api.free)(value as *mut c_void);
            Some(text)
        }
    }

    pub fn get_i64(&self, name: &str) -> Option<i64> {
        self.get_string(name).and_then(|s| s.parse().ok())
    }

    pub fn set_string(&self, name: &str, value: &str) {
        let (name, value) = (CString::new(name).unwrap(), CString::new(value).unwrap_or_default());
        unsafe { (self.api.set_property_string)(self.handle, name.as_ptr(), value.as_ptr()) };
    }

    pub fn set_flag(&self, name: &str, value: bool) {
        let name = CString::new(name).unwrap();
        let mut value: c_int = value as c_int;
        unsafe { (self.api.set_property)(self.handle, name.as_ptr(), FORMAT_FLAG, &mut value as *mut _ as *mut c_void) };
    }

    /// The renderer for the window's GL context; call from the rendering thread.
    pub fn renderer(&self, get_proc_address: &dyn Fn(&CStr) -> *const c_void, on_frame: Box<dyn Fn() + Send>) -> Result<Renderer, String> {
        unsafe extern "C" fn resolve(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
            let get = &*(ctx as *const &dyn Fn(&CStr) -> *const c_void);
            get(CStr::from_ptr(name)) as *mut c_void
        }
        unsafe extern "C" fn updated(ctx: *mut c_void) {
            let callback = &*(ctx as *const Box<dyn Fn() + Send>);
            callback();
        }
        let api_type = CString::new("opengl").unwrap();
        let get_ref: &dyn Fn(&CStr) -> *const c_void = get_proc_address;
        let mut init = OpenGlInitParams {
            get_proc_address: resolve,
            get_proc_address_ctx: &get_ref as *const _ as *mut c_void,
        };
        let mut params = [
            RenderParam { kind: RENDER_PARAM_API_TYPE, data: api_type.as_ptr() as *mut c_void },
            RenderParam { kind: RENDER_PARAM_OPENGL_INIT_PARAMS, data: &mut init as *mut _ as *mut c_void },
            RenderParam { kind: RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        let mut context: *mut RenderContext = std::ptr::null_mut();
        // mpv resolves every GL function here, while get_proc_address is alive.
        let status = unsafe { (self.api.render_create)(&mut context, self.handle, params.as_mut_ptr()) };
        if status < 0 || context.is_null() {
            return Err(format!("mpv_render_context_create: {status}"));
        }
        let on_frame = Box::new(on_frame);
        unsafe {
            (self.api.render_set_update_callback)(context, Some(updated), &*on_frame as *const Box<dyn Fn() + Send> as *mut c_void);
        }
        Ok(Renderer { api: self.api.clone(), context, _on_frame: on_frame })
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        unsafe { (self.api.wakeup)(self.handle) };
        if let Some(events) = self.events.take() {
            let _ = events.join();
        }
        unsafe { (self.api.terminate_destroy)(self.handle) };
    }
}

/// Draws the current video frame into the bound framebuffer.
pub struct Renderer {
    api: Arc<Api>,
    context: *mut RenderContext,
    _on_frame: Box<Box<dyn Fn() + Send>>,
}

impl Renderer {
    /// Into the window's framebuffer.
    pub fn render(&self, width: i32, height: i32) {
        self.render_to(0, width, height, true)
    }

    /// Into framebuffer `fbo` (the mini player's texture), `flip` for the window's.
    pub fn render_to(&self, fbo: i32, width: i32, height: i32, flip: bool) {
        unsafe {
            (self.api.render_update)(self.context);
            let mut fbo = OpenGlFbo { fbo, w: width, h: height, internal_format: 0 };
            let mut flip: c_int = flip as c_int;
            let mut params = [
                RenderParam { kind: RENDER_PARAM_OPENGL_FBO, data: &mut fbo as *mut _ as *mut c_void },
                RenderParam { kind: RENDER_PARAM_FLIP_Y, data: &mut flip as *mut _ as *mut c_void },
                RenderParam { kind: RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
            ];
            (self.api.render_render)(self.context, params.as_mut_ptr());
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe { (self.api.render_free)(self.context) };
    }
}
