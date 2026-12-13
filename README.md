# stremio-native

The Stremio Fork desktop app as a native program: no browser engine, no HTML,
no JavaScript, no local web server for the interface, and no Node.js.

| Part | Choice | Why |
|---|---|---|
| Interface | **Slint** (Rust, OpenGL renderer) | Stable 1.x API, GPU rendering, and an official way to draw OpenGL *under* the interface in the same window, which is what the video needs. |
| Video | **libmpv** (the existing `libmpv-2.dll`), loaded at run time | Mature; draws into the window's GL context through mpv's render API. |
| Logic | **stremio-core**, compiled natively | Same models as the web, TV and Android apps (accounts, library, addons, streams). Already runs natively in `stremio-mobile/core`. |
| Async | **Tokio** | stremio-core's `Env` (HTTP, storage, timers) on Tokio, as on Android. |
| Torrents | **librqbit** (Rust) | Replaces Node's streaming server: torrents streamed to mpv over HTTP range requests. Debrid links need no server; mpv plays them directly. |
| Storage | Files for stremio-core's state; **SQLite** only if a cache needs queries | |

## Why not GPUI

GPUI (Zed's framework) renders fast, but its API changes between releases,
it has little documentation outside Zed, and it has no supported way on
Windows to put an external video surface (mpv) under the interface. Slint
does this with `Window::set_rendering_notifier`.

## What it does (parity with the old shell)

| Old shell (stremio-shell-ng + web UI) | Here |
|---|---|
| Home, discover, library, search, details, continue watching | Slint screens over stremio-core's models |
| Streams with "Melhor combinação" and the other sorts | `streams.rs`, the same calibrated rule as web, TV and Android |
| Login (e-mail or phone QR), logout, account sync | stremio-core `Ctx` and `Link` |
| Addons: installed, install by URL / `stremio://`, catalog, remove | stremio-core |
| Player: seek, volume, audio tracks, subtitles, delay, speed, frame step, keys, skip intro, next episode / binge, resume, progress sync | libmpv + stremio-core `Player` |
| Subtitles always in time | `subtitles.rs` (consensus engine; speech from Subgen for links, or from three video-less mpv samplers, always for torrents playing in the app); subtitles whose provider already lost characters ("t�buas") rank after clean ones |
| Torrents through Node's streaming server | librqbit inside the app, no Node. The cache is per playback (deleted on close) and its files are sparse, so only what was downloaded takes disk space; a torrent larger than the free space is ranked after the ones that fit and marked "Não cabe no disco" |
| Mini player, picture in picture, fullscreen | mpv drawn into a texture and copied to the corner; winit window level |
| Single instance; `magnet:`, `stremio://`, `.torrent` and files open in the running window | local socket + registry links |
| Tray icon, window size/position kept, splash | tray-icon, `settings.json` |
| Discord Rich Presence, external player (VLC), update check | `integrations.rs` |
| Anime4K, hardware decoding, quality scaling, user `mpv.conf` | mpv options; `mpv.conf` goes in `%APPDATA%\stremio-native` |

Not carried over:

- **RTX Video Super Resolution / True HDR** (`d3d11vpp`): needs mpv's
  Direct3D 11 output; mpv's render API, which draws the video under the
  interface, is OpenGL only.
- The web fork's extras that were never part of the shell (X-Ray, watch
  together, cinema room, frame strip, themes).

## Run

    .\package.ps1          # build + dist\stremio-native with libmpv and shaders
    stremio-native.exe [magnet: | stremio://... | file.torrent | video file or URL]

`libmpv-2.dll` must be next to the executable or on `PATH`.

Errors (torrent engine, core) go to `%APPDATA%\stremio-native\stremio-native.log`;
`STREMIO_MPV_LOG=<file>` also writes mpv's log, `STREMIO_TORRENT_LOG=<file>`
librqbit's.
`STREMIO_TIMING=1` logs when each startup step was reached, each image's
load time and each addon's answer on a title page.

## Start-up

What makes the first screen come in about a second:

- **Compiled GL programs are kept** in `%LOCALAPPDATA%\stremio-native\gl-programs`
  (`vendor/femtovg`, patched: its 38 shader programs are built when first
  drawn with, and their binaries reused at the next start; Intel's GL
  driver spent a second compiling them at every start). mpv keeps its own
  in `mpv-shaders` (`gpu-shader-cache-dir`).
- **The home of the last start is shown at once** (`board-cache.json` in the
  data folder) while the addons answer; each row takes the fresh items when
  its addon does.
- **Posters are made only near the visible part** of a row or grid, and ask
  for their picture when made: what is on screen loads first, and a home of
  twenty rows lays out a few dozen posters instead of a thousand.
- **Pictures stay on disk** in `%LOCALAPPDATA%\stremio-native\images` (up to 150 MB).
- Registering the `stremio:`/`magnet:` links runs off the way of the window.
