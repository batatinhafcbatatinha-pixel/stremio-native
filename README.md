# stremio-native

The Stremio Fork desktop app as a native program for Windows, Linux and
macOS: no browser engine, no HTML, no JavaScript, no local web server for the
interface, and no Node.js. It replaces the old WebView shell
(stremio-shell-ng), whose Windows, Linux and macOS apps it covers.

## Install

From [Releases](https://github.com/batatinhafcbatatinha-pixel/stremio-native/releases/latest):

- **Windows (x64):** `stremio-native-windows-x64.zip`; extract it and open
  `stremio-native.exe`. libmpv comes in the zip.
- **Linux (x86_64):** `stremio-native-linux-x86_64.tar.gz`; extract it and run
  `./install.sh` (puts it in `~/.local`, with a menu entry that also opens
  `stremio://` links). Video needs the system's libmpv:
  `sudo apt install libmpv2 libxkbcommon-x11-0` (Ubuntu/Debian), `sudo dnf install mpv-libs`
  (Fedora), `sudo pacman -S mpv` (Arch).
- **macOS (Apple Silicon, 11 or newer):** `stremio-native-macos-arm64.zip`;
  extract it and drag `Stremio.app` to Applications. libmpv comes inside the
  app. It is not signed by Apple: the first time, right click › Open (or
  `xattr -dr com.apple.quarantine /Applications/Stremio.app`).

A release is made by pushing a tag `v<version>` (the one in `Cargo.toml`);
`.github/workflows/release.yml` builds the three packages and publishes them.

| Part | Choice | Why |
|---|---|---|
| Interface | **Slint** (Rust, OpenGL renderer) | Stable 1.x API, GPU rendering, and an official way to draw OpenGL *under* the interface in the same window, which is what the video needs. |
| Video | **libmpv** (`libmpv-2.dll`, `libmpv.so.2`, `libmpv.2.dylib`), loaded at run time | Mature; draws into the window's GL context through mpv's render API. |
| Logic | **stremio-core**, compiled natively | Same models as the web, TV and Android apps (accounts, library, addons, streams). Already runs natively in `stremio-mobile/core`. |
| Async | **Tokio** | stremio-core's `Env` (HTTP, storage, timers) on Tokio, as on Android. |
| Torrents | **librqbit** (Rust) | Replaces Node's streaming server: torrents streamed to mpv over HTTP range requests. Debrid links need no server; mpv plays them directly. |
| Storage | Files for stremio-core's state; **SQLite** only if a cache needs queries | |

## Why not GPUI

GPUI (Zed's framework) renders fast, but its API changes between releases,
it has little documentation outside Zed, and it has no supported way on
any system to put an external video surface (mpv) under the interface. Slint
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
| Single instance; `magnet:`, `stremio://`, `.torrent` and files open in the running window | local socket; registry links (Windows), a `.desktop` entry and `xdg-mime` (Linux) |
| Tray icon, window size/position kept, splash | tray-icon (Windows, macOS), `settings.json` |
| Discord Rich Presence, external player (VLC), update check | `integrations.rs` |
| Anime4K, hardware decoding, quality scaling, user `mpv.conf` | mpv options; `mpv.conf` goes in the data folder (below) |
| Linux and macOS apps (WebKitGTK / WKWebView over mpv) | this same program; the old shell's `linux/` and `macos/` are not needed |

### Beyond the shell (the web fork's features, natively)

Same rules and services as the web and TV apps; the companion service is
[stremio-subgen](https://github.com/batatinhafcbatatinha-pixel/stremio-subgen)
(address in Settings), and everything works, more simply, without it.

| Feature | How |
|---|---|
| Scene frames on the seek bar and a strip of scenes when seeking by keys | Subgen's sprite sheets (`/sprites`); until they cover the video, or without Subgen, a hidden second mpv writes the frame (`frames.rs`) |
| Skip recap, intro and credits; next episode from the credits | marks made here, Subgen (its marks, audio fingerprint detection, IntroDB), or TheIntroDB directly; marks can be set in the player (⋯ menu) and go to Subgen for the other devices (`segments.rs`) |
| Technical panel, compatibility and HDR | mpv properties; tone mapping and HDR passthrough in Settings |
| Speed 0.25–3×, seek step 1–30 s, A-B repeat, shortcuts you can change | `player.rs`, `shortcuts.rs` |
| Subtitles from a file (dialog or drag and drop) or a link; AI subtitles | mpv `sub-add`; Subgen `/jobs` |
| Audio and subtitle language remembered per series or film | `settings.json` |
| Next source in the same language when one fails | `screens::next_source` (Settings switch) |
| Live TV with what is on air, CH+/CH− | channel catalogs (type `tv`) of the installed addons; the fork's live TV addon (port 7862) is offered once (`live.rs`) |
| Discover filters (year, length, IMDb rating, watched/library) | `screens.rs` |
| Recommended for you, similar titles, more from the director | Cinemeta, the web's scoring (`taste.rs`) |
| Lists: Favorites, Watch again, Gave up | `lists.rs` |
| Library without an account (kept on this PC) | stremio-core's local profile |
| Statistics | `stats.rs` |
| Themes (Stremio's and the fork's, or one from an https link, the web's format) | `themes.rs`, `assets/themes.json`; also saved to the account's `interfaceTheme` |
| Portuguese or English, from the system or Settings | Slint bundled translations (`translations/en`), the same file for the app's messages (`i18n.rs`) |
| Watch together, cinema room with avatars and reactions | Subgen's party rooms over WebSocket, the web's look codes (`party.rs`, `avatar.rs`) |
| X-Ray on pause | TVmaze / Wikidata cast, faces via Subgen `/xray/faces`; for animation the voices, with the Brazilian dub from the Dublagem Wiki (`xray.rs`) |

Not carried over:

- **RTX Video Super Resolution / True HDR** (`d3d11vpp`): needs mpv's
  Direct3D 11 output; mpv's render API, which draws the video under the
  interface, is OpenGL only.
- **The web fork's extensions** (user scripts): they are JavaScript, which
  this app does not run by design (no browser engine, no JS).
- **A streaming server for other devices.** The old shell also ran Stremio's
  Node server on port 11470, which phones and TVs on the network could use.
  This app streams torrents inside itself and serves only itself. To give
  other devices a server from the PC, run the one kept in
  [stremio-mobile](https://github.com/batatinhafcbatatinha-pixel/stremio-mobile#servidor-de-streaming-no-pc)
  (Node, optional, not part of this app).
- **On Linux, no tray icon** (it needs GTK's main loop); the window does the
  same. **On macOS, links** (`stremio://`, `magnet:`) are not received yet:
  macOS hands them to a running app as an Apple Event, which the window
  library does not pass on; open them from the app (search, addons) instead.

## Build and run

Next to a clone of [stremio-mobile](https://github.com/batatinhafcbatatinha-pixel/stremio-mobile)
(its `core` is this app's core, `../stremio-mobile/core`):

    .\package.ps1             # Windows: dist\stremio-native and the zip (downloads libmpv)
    sh packaging/package.sh   # Linux, macOS (brew install mpv dylibbundler): dist/
    stremio-native [magnet: | stremio://... | file.torrent | video file or URL]

libmpv is looked for next to the program, in the macOS app's `Frameworks`,
in Homebrew's folder and then the system's.
Linux build libraries (Ubuntu): `pkg-config libssl-dev libfontconfig1-dev
libxkbcommon-dev libwayland-dev`.

| | Data (settings, `mpv.conf`, log) | Cache (pictures, GL programs) |
|---|---|---|
| Windows | `%APPDATA%\stremio-native` | `%LOCALAPPDATA%\stremio-native` |
| Linux | `~/.local/share/stremio-native` | `~/.cache/stremio-native` |
| macOS | `~/Library/Application Support/stremio-native` | `~/Library/Caches/stremio-native` |

Errors (torrent engine, core) go to `stremio-native.log` in the data folder;
`STREMIO_MPV_LOG=<file>` also writes mpv's log, `STREMIO_TORRENT_LOG=<file>`
librqbit's.
`STREMIO_TIMING=1` logs when each startup step was reached, each image's
load time and each addon's answer on a title page.

## Start-up

What makes the first screen come in about a second:

- **Compiled GL programs are kept** in the cache folder's `gl-programs`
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
- **Pictures stay on disk** in the cache folder's `images` (up to 150 MB).
- Registering the `stremio:`/`magnet:` links runs off the way of the window.
