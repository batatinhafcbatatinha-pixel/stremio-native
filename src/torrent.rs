//! Torrents without Node.js: librqbit downloads only the file being watched,
//! pieces in playback order, and serves it to mpv on 127.0.0.1 with HTTP range
//! requests (video only; the interface is never served). Replaces Stremio's
//! Node streaming server in this app.

use librqbit::{AddTorrent, AddTorrentOptions, Api, Session, SessionOptions};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

struct Engine {
    session: Arc<Session>,
    port: u16,
}

static ENGINE: OnceLock<Engine> = OnceLock::new();
static STARTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Starts the torrent engine with its cache in `dir` (call from the Tokio runtime).
pub async fn start(dir: PathBuf) -> Result<(), String> {
    let _starting = STARTING.lock().await;
    if ENGINE.get().is_some() {
        return Ok(());
    }
    // STREMIO_TORRENT_LOG=<file>: librqbit's own log, for torrents that stall.
    if let Some(path) = std::env::var_os("STREMIO_TORRENT_LOG") {
        if let Ok(file) = std::fs::File::create(path) {
            let filter = tracing_subscriber::EnvFilter::try_from_env("STREMIO_TORRENT_FILTER")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("librqbit=debug,librqbit_dht=info,librqbit_tracker_comms=debug"));
            let _ = tracing_subscriber::fmt().with_writer(std::sync::Mutex::new(file)).with_ansi(false).with_env_filter(filter).try_init();
        }
    }
    // Torrents are a per-playback cache: what is left here is from a run that
    // did not close normally.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // The DHT state lives with ours and keeps its UDP port between runs; when
    // that port is taken (another copy still closing), a fresh state is used.
    let base = dir.clone();
    let options = |persist: bool| SessionOptions {
        default_storage_factory: Some(librqbit::storage::StorageFactoryExt::boxed(SparseFiles { base: base.clone() })),
        listen_port_range: Some(42000..42100),
        enable_upnp_port_forwarding: true,
        fastresume: false,
        disable_dht_persistence: !persist,
        dht_config: persist.then(|| librqbit::dht::PersistentDhtConfig {
            config_filename: Some(crate::settings::data_dir().join("dht.json")),
            ..Default::default()
        }),
        ..Default::default()
    };
    let session = match Session::new_with_opts(dir.clone(), options(true)).await {
        Ok(session) => session,
        Err(first) => {
            crate::settings::log(format!("[torrent] {first:#}; again without the saved DHT state"));
            Session::new_with_opts(dir, options(false)).await.map_err(|e| format!("torrent engine: {e:#}"))?
        }
    };
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let api = Api::new(session.clone(), None, None);
    let http = librqbit::http_api::HttpApi::new(api, Some(librqbit::http_api::HttpApiOptions { read_only: true, basic_auth: None }));
    tokio::spawn(async move {
        if let Err(e) = http.make_http_api_and_run(listener, None).await {
            crate::settings::log(format!("[torrent] http: {e:#}"));
        }
    });
    let _ = ENGINE.set(Engine { session, port });
    Ok(())
}

const VIDEO: [&str; 9] = ["mkv", "mp4", "avi", "m4v", "mov", "webm", "ts", "wmv", "mpg"];

pub struct Playing {
    pub url: String,
    pub id: usize,
    pub name: String,
}

/// Adds the torrent with only one file (`file_idx`, or its largest video) and
/// returns the URL mpv plays. Without an index the metadata is read first
/// (list only), then the torrent is added again from it, with only that file.
pub async fn play(source: AddTorrent<'static>, file_idx: Option<usize>, trackers: Vec<String>) -> Result<Playing, String> {
    use librqbit::AddTorrentResponse;
    // A start that failed (a port or file held by another program) is
    // tried again here, so its reason reaches the screen.
    if ENGINE.get().is_none() {
        start(crate::settings::data_dir().join("torrents")).await?;
    }
    let engine = ENGINE.get().ok_or("torrent engine not started")?;
    let trackers = (!trackers.is_empty()).then_some(trackers);
    // The file list first: it names the file to play (the given index, or the
    // largest video) and the info hash, which names the torrent's folder (see
    // SparseFiles).
    let listing = engine.session.add_torrent(source, Some(AddTorrentOptions { list_only: true, trackers: trackers.clone(), ..Default::default() }));
    let listed = tokio::time::timeout(std::time::Duration::from_secs(90), listing)
        .await
        .map_err(|_| "nenhum par respondeu em 90 s (torrent sem fontes ativas?)".to_owned())?
        .map_err(|e| format!("torrent: {e:#}"))?;
    let AddTorrentResponse::ListOnly(list) = listed else { return Err("torrent: no file list".into()) };
    let files: Vec<(String, u64)> = list
        .info
        .iter_file_details()
        .map_err(|e| format!("torrent: {e:#}"))?
        .map(|f| (f.filename.to_string().unwrap_or_default(), f.len))
        .collect();
    let largest_video = || {
        files
            .iter()
            .enumerate()
            .filter(|(_, (name, _))| VIDEO.iter().any(|ext| name.to_ascii_lowercase().ends_with(&format!(".{ext}"))))
            .max_by_key(|(_, (_, len))| *len)
            .map(|(i, _)| i)
            .unwrap_or(0)
    };
    let file = file_idx.filter(|i| *i < files.len()).unwrap_or_else(largest_video);
    let size = files.get(file).map(|f| f.1).unwrap_or(0);
    let free = free_space(&crate::settings::data_dir());
    if free.is_some_and(|free| free < size) {
        crate::settings::log(format!("[torrent] {} MB free for a {} MB file", free.unwrap_or(0) >> 20, size >> 20));
    }
    let handle = engine
        .session
        .add_torrent(
            AddTorrent::from_bytes(list.torrent_bytes),
            Some(AddTorrentOptions {
                overwrite: true,
                only_files: Some(vec![file]),
                trackers,
                initial_peers: Some(list.seen_peers),
                sub_folder: Some(list.info_hash.as_string()),
                ..Default::default()
            }),
        )
        .await
        .map_err(|e| format!("torrent: {e:#}"))?
        .into_handle()
        .ok_or("torrent: no handle")?;
    let name = handle
        .with_metadata(|m| m.file_infos.get(file).map(|f| f.relative_filename.to_string_lossy().into_owned()))
        .ok()
        .flatten()
        .map(|n| n.rsplit(['/', '\\']).next().unwrap_or(&n).to_owned())
        .unwrap_or_default();
    // Pieces already on disk (an earlier, interrupted play) are checked first;
    // the stream answers only once the torrent is live.
    let started = std::time::Instant::now();
    loop {
        let state = handle.with_state(|s| match s {
            librqbit::ManagedTorrentState::Live(_) => Ok(true),
            librqbit::ManagedTorrentState::Error(e) => Err(format!("{e:#}")),
            _ => Ok(false),
        });
        if state? {
            break;
        }
        if started.elapsed() > std::time::Duration::from_secs(600) {
            return Err("torrent: still checking the downloaded parts".into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let id = handle.id();
    Ok(Playing { url: format!("http://127.0.0.1:{}/torrents/{}/stream/{}", engine.port, id, file), id, name })
}

pub fn magnet(info_hash: &str, trackers: &[String]) -> AddTorrent<'static> {
    let mut url = format!("magnet:?xt=urn:btih:{info_hash}");
    for tracker in trackers {
        url.push_str("&tr=");
        url.push_str(&urlencode(tracker));
    }
    AddTorrent::from_url(url)
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Download speed (bytes per second) and connected peers of torrent `id`.
/// Why torrent `id` stopped, when it did (the disk got full...).
pub fn failure(id: usize) -> Option<String> {
    let engine = ENGINE.get()?;
    let handle = engine.session.get(librqbit::api::TorrentIdOrHash::Id(id))?;
    let error = handle.stats().error?;
    Some(if error.contains("os error 112") || error.contains("os error 28") {
        "O disco ficou cheio: libere espaço ou escolha uma fonte menor.".to_owned()
    } else {
        error
    })
}

pub fn stats(id: usize) -> Option<(f64, usize)> {
    let engine = ENGINE.get()?;
    let handle = engine.session.get(librqbit::api::TorrentIdOrHash::Id(id))?;
    let stats = handle.stats();
    let live = stats.live?;
    Some((live.download_speed.mbps * 1024.0 * 1024.0, live.snapshot.peer_stats.live))
}

/// Stops torrent `id` and deletes what it downloaded (the cache is per playback).
pub async fn stop(id: usize) {
    if let Some(engine) = ENGINE.get() {
        let _ = engine.session.delete(librqbit::api::TorrentIdOrHash::Id(id), true).await;
    }
}

/// Free bytes on the drive holding `path`.
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(dir: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut available = 0u64;
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(available)
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        (unsafe { libc::statvfs(c.as_ptr(), &mut stat) } == 0).then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = path;
        None
    }
}

/// librqbit's files, created sparse first: a torrent's file is sized up front,
/// and on NTFS a plain file of that size takes (and zero-fills) the whole
/// space, so a 5 GB movie would need 5 GB free before the first second plays.
/// Sparse, only what was downloaded takes room.
struct SparseFiles {
    base: PathBuf,
}

impl librqbit::storage::StorageFactory for SparseFiles {
    type Storage = librqbit::storage::filesystem::FilesystemStorage;

    fn create(&self, shared: &librqbit::ManagedTorrentShared, metadata: &librqbit::TorrentMetadata) -> anyhow::Result<Self::Storage> {
        // Every torrent is added with its info hash as sub-folder (play()).
        let folder = self.base.join(shared.info_hash.as_string());
        for file in metadata.file_infos.iter().filter(|f| !f.attrs.padding) {
            let path = folder.join(&file.relative_filename);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let handle = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path)?;
            make_sparse(&handle);
        }
        librqbit::storage::StorageFactory::create(&librqbit::storage::filesystem::FilesystemStorageFactory::default(), shared, metadata)
    }

    fn clone_box(&self) -> librqbit::storage::BoxStorageFactory {
        librqbit::storage::StorageFactoryExt::boxed(SparseFiles { base: self.base.clone() })
    }
}

fn make_sparse(file: &std::fs::File) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
        #[link(name = "kernel32")]
        extern "system" {
            fn DeviceIoControl(
                handle: *mut std::ffi::c_void,
                code: u32,
                input: *const std::ffi::c_void,
                input_size: u32,
                output: *mut std::ffi::c_void,
                output_size: u32,
                returned: *mut u32,
                overlapped: *mut std::ffi::c_void,
            ) -> i32;
        }
        let mut returned = 0u32;
        unsafe {
            DeviceIoControl(file.as_raw_handle(), FSCTL_SET_SPARSE, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut());
        }
    }
    #[cfg(not(windows))]
    let _ = file;
}
