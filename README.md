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

## Stages

1. **Player** — Slint window, mpv video underneath, controls. *(this commit)*
2. **Core** — stremio-core on Tokio: login, home catalogs, search, details,
   streams (with the "best overall" sort), library, continue watching.
3. **Torrents without Node** — librqbit inside the app; the TV and web keep
   the Node server.
4. **Subtitles** — addon subtitles, automatic timing (the consensus engine,
   ported from the TV app like the Android one), language → provider menu.
5. **Polish** — settings, accounts, keyboard and remote control, installer.

## Run

    cargo build --release
    target\release\stremio-native.exe <video URL or file> [title]

`libmpv-2.dll` must be next to the executable or on `PATH`.
