//! What the old shell did around the interface: one instance (links opened
//! later go to the open window), the stremio:// and magnet: links, Discord
//! Rich Presence, an external player (VLC), and the update check.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::Sender;
use std::sync::Mutex;

/// Port of the single-instance socket (a line per link; not HTTP).
const INSTANCE_PORT: u16 = 11479;

/// Ok(listener) when this is the first instance; Err(()) after handing the
/// arguments to the running one (which then shows its window).
pub fn single_instance(args: &[String]) -> Result<TcpListener, ()> {
    match TcpListener::bind(("127.0.0.1", INSTANCE_PORT)) {
        Ok(listener) => Ok(listener),
        Err(_) => {
            // The running instance answers "ok"; a frozen one (or another
            // program on the port) does not, and this one runs instead.
            // A live instance answers within milliseconds.
            let timeout = std::time::Duration::from_millis(300);
            let address = std::net::SocketAddr::from(([127, 0, 0, 1], INSTANCE_PORT));
            if let Ok(mut stream) = TcpStream::connect_timeout(&address, timeout) {
                let _ = writeln!(stream, "show");
                for arg in args {
                    let _ = writeln!(stream, "open {arg}");
                }
                let _ = stream.shutdown(std::net::Shutdown::Write);
                let _ = stream.set_read_timeout(Some(timeout));
                let mut answer = String::new();
                let _ = BufReader::new(stream).read_line(&mut answer);
                if answer.trim() == "ok" {
                    return Err(());
                }
            }
            TcpListener::bind(("127.0.0.1", 0)).map_err(|_| ())
        }
    }
}

/// Lines from later instances ("show", "open <link>") into `tx`.
pub fn listen(listener: TcpListener, tx: Sender<String>) {
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let Ok(reader) = stream.try_clone() else { return };
                for line in BufReader::new(reader).lines().map_while(Result::ok) {
                    let _ = tx.send(line);
                }
                let mut stream = stream;
                let _ = writeln!(stream, "ok");
            });
        }
    });
}

/// stremio:// opens this app (as the official one does); magnet: only when no
/// other program handles it.
#[cfg(windows)]
pub fn register_links() {
    // reg.exe, seven times: off the way of the window.
    std::thread::spawn(register_links_now);
}

#[cfg(windows)]
fn register_links_now() {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let Ok(exe) = std::env::current_exe() else { return };
    let command = format!("\"{}\" \"%1\"", exe.display());
    let has_handler = |scheme: &str| {
        std::process::Command::new("reg")
            .creation_flags(NO_WINDOW)
            .args(["query", &format!(r"HKCR\{scheme}\shell\open\command")])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    };
    for scheme in ["stremio", "magnet"] {
        if scheme == "magnet" && has_handler("magnet") {
            continue;
        }
        let key = format!(r"HKCU\Software\Classes\{scheme}");
        let run = |args: &[&str]| {
            let _ = std::process::Command::new("reg").creation_flags(NO_WINDOW).args(args).output();
        };
        run(&["add", &key, "/ve", "/d", &format!("URL:{scheme}"), "/f"]);
        run(&["add", &key, "/v", "URL Protocol", "/d", "", "/f"]);
        run(&["add", &format!(r"{key}\shell\open\command"), "/ve", "/d", &command, "/f"]);
    }
}

/// Linux: a .desktop entry handling stremio: (and magnet: when nothing else
/// does), made the default through xdg-mime. macOS: the app's Info.plist.
#[cfg(target_os = "linux")]
pub fn register_links() {
    std::thread::spawn(|| {
        let Ok(exe) = std::env::current_exe() else { return };
        let Some(home) = std::env::var_os("HOME") else { return };
        let apps = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::Path::new(&home).join(".local/share")).join("applications");
        let query = |scheme: &str| {
            std::process::Command::new("xdg-mime")
                .args(["query", "default", &format!("x-scheme-handler/{scheme}")])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .unwrap_or_default()
        };
        let magnet = matches!(query("magnet").as_str(), "" | "stremio-native.desktop");
        let mime = if magnet { "x-scheme-handler/stremio;x-scheme-handler/magnet;" } else { "x-scheme-handler/stremio;" };
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Stremio\nComment=Stremio, native\nExec=\"{}\" %u\nIcon=stremio-native\nTerminal=false\nCategories=AudioVideo;Video;Player;\nMimeType={mime}\n",
            exe.display()
        );
        let _ = std::fs::create_dir_all(&apps);
        if std::fs::read_to_string(apps.join("stremio-native.desktop")).ok().as_deref() != Some(entry.as_str()) {
            let _ = std::fs::write(apps.join("stremio-native.desktop"), entry);
        }
        for scheme in ["stremio"].into_iter().chain(magnet.then_some("magnet")) {
            if query(scheme) != "stremio-native.desktop" {
                let _ = std::process::Command::new("xdg-mime").args(["default", "stremio-native.desktop", &format!("x-scheme-handler/{scheme}")]).output();
            }
        }
    });
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn register_links() {}

/// What a link asks for.
#[derive(Debug, PartialEq)]
pub enum Link {
    Detail { kind: String, id: String, video: Option<String> },
    Search(String),
    Addon(String),
    Magnet(String),
    TorrentFile(std::path::PathBuf),
    Video(String),
}

pub fn parse_link(input: &str) -> Option<Link> {
    let input = input.trim();
    if input.starts_with("magnet:") {
        return Some(Link::Magnet(input.to_owned()));
    }
    if let Some(rest) = input.strip_prefix("stremio://") {
        let rest = rest.trim_start_matches('/');
        if rest.ends_with("manifest.json") {
            return Some(Link::Addon(format!("https://{rest}")));
        }
        let parts: Vec<String> = rest.split('/').map(|p| percent_decode(p)).collect();
        let head = parts.first().map(|p| p.split('?').next().unwrap_or("").to_owned());
        return match head.as_deref() {
            Some("detail") if parts.len() >= 3 => Some(Link::Detail { kind: parts[1].clone(), id: parts[2].clone(), video: parts.get(3).cloned() }),
            Some("search") => {
                let query = rest.split("search=").nth(1).map(percent_decode).unwrap_or_default();
                Some(Link::Search(query))
            }
            _ => None,
        };
    }
    let path = std::path::Path::new(input);
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent")) && path.is_file() {
        return Some(Link::TorrentFile(path.to_path_buf()));
    }
    if input.starts_with("http://") || input.starts_with("https://") || path.is_file() {
        return Some(Link::Video(input.to_owned()));
    }
    None
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---- Discord ----

const DISCORD_APP_ID: &str = "1452620752263319665";

static DISCORD: Mutex<Option<discord_rich_presence::DiscordIpcClient>> = Mutex::new(None);

/// "Watching <title>" on the user's Discord profile (when Discord is open).
pub fn discord_watching(title: &str, detail: &str) {
    use discord_rich_presence::{activity, DiscordIpc};
    if !crate::settings::get().discord {
        return;
    }
    let (title, detail) = (title.to_owned(), detail.to_owned());
    std::thread::spawn(move || {
        let mut guard = DISCORD.lock().unwrap();
        if guard.is_none() {
            let Ok(mut client) = discord_rich_presence::DiscordIpcClient::new(DISCORD_APP_ID) else { return };
            if client.connect().is_err() {
                return;
            }
            *guard = Some(client);
        }
        if let Some(client) = guard.as_mut() {
            let activity = activity::Activity::new()
                .details(&title)
                .state(&detail)
                .assets(activity::Assets::new().large_image("stremio_logo").large_text("Stremio"));
            if client.set_activity(activity).is_err() {
                *guard = None;
            }
        }
    });
}

pub fn discord_clear() {
    use discord_rich_presence::DiscordIpc;
    std::thread::spawn(|| {
        if let Some(client) = DISCORD.lock().unwrap().as_mut() {
            let _ = client.clear_activity();
        }
    });
}

// ---- External player ----

/// Opens `url` in VLC (installed or on PATH). Err with what to show.
pub fn open_in_vlc(url: &str) -> Result<(), String> {
    let mut candidates = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(dir) = std::env::var_os(var) {
            candidates.push(std::path::PathBuf::from(dir).join(r"VideoLAN\VLC\vlc.exe"));
        }
    }
    if cfg!(target_os = "macos") {
        candidates.push("/Applications/VLC.app/Contents/MacOS/VLC".into());
    }
    candidates.push("vlc".into());
    for exe in candidates {
        if std::process::Command::new(&exe).arg("--").arg(url).spawn().is_ok() {
            return Ok(());
        }
    }
    Err("VLC não foi encontrado neste computador.".into())
}

pub fn open_in_browser(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

// ---- Updates ----

pub const RELEASES: &str = "https://api.github.com/repos/batatinhafcbatatinha-pixel/stremio-native/releases/latest";

/// A newer release than this build: (version, page URL).
pub async fn newer_release() -> Option<(String, String)> {
    let client = reqwest::Client::builder().user_agent("stremio-native").timeout(std::time::Duration::from_secs(15)).build().ok()?;
    let release: serde_json::Value = client.get(RELEASES).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
    let tag = release.get("tag_name")?.as_str()?.trim_start_matches('v').to_owned();
    let page = release.get("html_url")?.as_str()?.to_owned();
    let version = |v: &str| v.split(['.', '-']).map(|p| p.parse::<u32>().unwrap_or(0)).take(3).collect::<Vec<_>>();
    (version(&tag) > version(env!("CARGO_PKG_VERSION"))).then_some((tag, page))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_links() {
        assert_eq!(
            parse_link("stremio:///detail/movie/tt0307987/tt0307987"),
            Some(Link::Detail { kind: "movie".into(), id: "tt0307987".into(), video: Some("tt0307987".into()) })
        );
        assert_eq!(parse_link("stremio://torrentio.strem.fun/manifest.json"), Some(Link::Addon("https://torrentio.strem.fun/manifest.json".into())));
        assert!(matches!(parse_link("magnet:?xt=urn:btih:abc"), Some(Link::Magnet(_))));
        assert_eq!(parse_link("stremio:///search?search=bad%20santa"), Some(Link::Search("bad santa".into())));
    }
}
