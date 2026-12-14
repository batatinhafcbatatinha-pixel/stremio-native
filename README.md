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
