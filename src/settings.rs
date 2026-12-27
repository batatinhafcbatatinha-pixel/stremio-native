//! The app's own settings (the account's live in stremio-core): window,
//! player, integrations, and the internet speed learnt from playback.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub window: Option<(i32, i32, u32, u32)>,
    pub maximized: bool,
    /// Anime4K preset: "off", "a", "b", "c", "a-fast", "b-fast", "c-fast".
    pub anime4k: String,
    /// Sharpness: "off", "light", "medium", "strong".
    pub sharpness: String,
    /// Smoothing of colour steps in skies and shadows: "off", "normal", "strong".
    pub debanding: String,
    /// The user's own .glsl files, in the data folder's "shaders".
    pub own_shaders: bool,
    pub hardware_decoding: bool,
    pub discord: bool,
    /// Subgen on this PC or another: speech for subtitle timing, human subtitles.
    pub subgen_url: String,
    /// Internet speed learnt from playback (Mbps), 0 before any.
    pub speed_mbps: f64,
    pub sort: String,
    pub check_updates: bool,
    /// Seconds the skip buttons and arrow keys jump (1 to 30).
    pub seek_step: u32,
    pub cache_mib: u32,
    /// Player shortcuts: action → key (as Slint reports it), over the defaults.
    pub keys: std::collections::BTreeMap<String, String>,
    /// Interface language: "" follows the system, "pt" or "en".
    pub language: String,
    /// Theme id (a built-in one, or "url:<https link>"), as in the account's interfaceTheme.
    pub theme: String,
    /// A theme loaded from a link, kept for a fast start (its JSON).
    pub theme_json: String,
    /// HDR video on an SDR window: mpv's tone mapping ("auto", "bt.2390", "mobius", "reinhard", "clip").
    pub tone_mapping: String,
    /// Audio and subtitle language chosen per title (series or film id).
    pub track_prefs: std::collections::BTreeMap<String, TrackPref>,
    /// The cinema room during a watch party.
    pub theater: bool,
    /// This person's party avatar (look code) and name.
    pub avatar: String,
    pub party_name: String,
    /// Try the next source in the same language when one fails.
    pub auto_fallback: bool,
    /// Live TV addon offered once from this address (removing it is respected).
    pub live_tv_offered: String,
    /// X-Ray when paused.
    pub xray: bool,
    /// Scenes on the seek bar and the strip.
    pub scenes: bool,
    /// Subtitles moved into time by the speech.
    pub sync_subtitles: bool,
    /// Intros nobody marked, found by their sound.
    pub find_intros: bool,
    /// HDR straight to an HDR screen (mpv's target-colorspace-hint).
    pub hdr_passthrough: bool,
    /// Addons turned off (manifest addresses): kept in the account, asked for nothing.
    pub disabled_addons: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackPref {
    pub audio: String,
    pub subtitles: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            window: None,
            maximized: false,
            anime4k: "off".into(),
            sharpness: "off".into(),
            debanding: "normal".into(),
            own_shaders: false,
            hardware_decoding: true,
            discord: true,
            subgen_url: "http://127.0.0.1:7861".into(),
            speed_mbps: 0.0,
            sort: "best".into(),
            check_updates: true,
            seek_step: 10,
            cache_mib: 128,
            keys: Default::default(),
            language: String::new(),
            theme: String::new(),
            theme_json: String::new(),
            tone_mapping: "auto".into(),
            track_prefs: Default::default(),
            theater: true,
            avatar: String::new(),
            party_name: String::new(),
            auto_fallback: true,
            live_tv_offered: String::new(),
            xray: true,
            scenes: true,
            sync_subtitles: true,
            find_intros: true,
            hdr_passthrough: false,
            disabled_addons: Vec::new(),
        }
    }
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
static CURRENT: Mutex<Option<Settings>> = Mutex::new(None);

/// Where the app keeps its data: %APPDATA%\stremio-native (or ~/.local/share).
pub fn data_dir() -> PathBuf {
    DIR.get_or_init(|| {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| cfg!(target_os = "macos").then(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))).flatten())
            .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join("stremio-native");
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
    .clone()
}

fn file() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn get() -> Settings {
    let mut current = CURRENT.lock().unwrap();
    current
        .get_or_insert_with(|| std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
        .clone()
}

pub fn update(f: impl FnOnce(&mut Settings)) {
    let mut settings = get();
    f(&mut settings);
    if let Ok(text) = serde_json::to_string_pretty(&settings) {
        let _ = std::fs::write(file(), text);
    }
    *CURRENT.lock().unwrap() = Some(settings);
}

/// Before any playback: a common home connection.
pub const DEFAULT_MBPS: f64 = 30.0;

pub fn speed_mbps() -> f64 {
    let s = get().speed_mbps;
    if s > 0.0 { s } else { DEFAULT_MBPS }
}

/// Learnt speed, like the TV, web and Android apps: the fastest download of a
/// session raises it at once; a slower session lowers it gently; a link that
/// stopped to load puts it below that file's bitrate.
pub struct SpeedSession {
    start: Option<f64>,
    peak: f64,
    ceiling: f64,
}

impl SpeedSession {
    pub fn new() -> Self {
        SpeedSession { start: Some(get().speed_mbps).filter(|s| *s > 0.0), peak: 0.0, ceiling: f64::MAX }
    }

    pub fn record(&mut self, bytes_per_second: f64) {
        let mbps = (bytes_per_second * 8.0 / 1e6).min(self.ceiling);
        if mbps <= self.peak || mbps <= 0.0 {
            return;
        }
        self.peak = mbps;
        let value = self.start.map(|s| mbps.max(s * 0.85 + mbps * 0.15)).unwrap_or(mbps);
        update(|s| s.speed_mbps = value);
    }

    /// A link stopped to load a file of `bitrate_mbps`.
    pub fn stalled(&mut self, bitrate_mbps: f64) {
        if bitrate_mbps <= 0.0 {
            return;
        }
        let ceiling = bitrate_mbps * 0.9;
        self.ceiling = self.ceiling.min(ceiling);
        self.peak = self.peak.min(self.ceiling);
        if speed_mbps() > ceiling {
            update(|s| s.speed_mbps = ceiling);
        }
    }
}

/// Appends a line to stremio-native.log (the release build has no console).
pub fn log(message: impl std::fmt::Display) {
    use std::io::Write;
    let path = data_dir().join("stremio-native.log");
    // Kept small: started over past 1 MB.
    let append = std::fs::metadata(&path).map(|m| m.len() < 1_000_000).unwrap_or(true);
    let file = std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(&path);
    if let Ok(mut file) = file {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(file, "{now} {message}");
    }
    eprintln!("{message}");
}

static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// With STREMIO_TIMING set, logs how long after start each step was reached.
/// Rebuildable files (images, compiled shaders): in Local, not in the roaming profile.
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| cfg!(target_os = "macos").then(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"))).flatten())
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")));
    match base {
        Some(base) => base.join("stremio-native"),
        None => data_dir().join("cache"),
    }
}

pub fn timing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("STREMIO_TIMING").is_some())
}

/// Milliseconds since start (as `stage` counts them).
pub fn elapsed_ms() -> u128 {
    STARTED.get_or_init(std::time::Instant::now).elapsed().as_millis()
}

pub fn stage(name: &str) {
    let first = STARTED.get().is_none();
    let start = *STARTED.get_or_init(std::time::Instant::now);
    if std::env::var_os("STREMIO_TIMING").is_some() {
        if first {
            log(format!("[timing] process start to main: {} ms", since_process_start()));
        }
        log(format!("[timing] {name}: {} ms", start.elapsed().as_millis()));
    }
}

/// Milliseconds since Windows created this process (loading the program and its DLLs).
#[cfg(windows)]
fn since_process_start() -> i64 {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(process: isize, creation: *mut u64, exit: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
        fn GetSystemTimeAsFileTime(now: *mut u64);
    }
    let (mut creation, mut other, mut now) = (0u64, 0u64, 0u64);
    unsafe {
        GetProcessTimes(GetCurrentProcess(), &mut creation, &mut other, &mut other, &mut other);
        GetSystemTimeAsFileTime(&mut now);
    }
    (now as i64 - creation as i64) / 10_000
}

#[cfg(not(windows))]
fn since_process_start() -> i64 {
    0
}
