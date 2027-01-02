**English** | [Português (Brasil)](README.pt-BR.md)

# stremio-native

The desktop app of the Stremio fork, for Windows, Linux and macOS. It's a native Rust program: no browser engine, no web interface and no Node.js. The interface is [Slint](https://slint.dev), the logic is stremio-core, the same as in the other apps, and video is played by mpv. Torrents are streamed inside the app, so you don't need a separate streaming server.

It has the same features as the [web fork](https://github.com/batatinhafcbatatinha-pixel/stremio-web). Only AI subtitles, subtitles made by people and watch party need [stremio-subgen](https://github.com/batatinhafcbatatinha-pixel/stremio-subgen) on the PC; the rest runs in the app.

## Install

From [Releases](https://github.com/batatinhafcbatatinha-pixel/stremio-native/releases/latest):

- **Windows (x64):** extract `stremio-native-windows-x64.zip` and open `stremio-native.exe`. libmpv is included.
- **Linux (x86_64):** extract `stremio-native-linux-x86_64.tar.gz` and run `./install.sh`. It installs to `~/.local` with a menu entry that also opens `stremio://` links. Video needs the system's libmpv: `sudo apt install libmpv2 libxkbcommon-x11-0` (Ubuntu/Debian), `sudo dnf install mpv-libs` (Fedora), `sudo pacman -S mpv` (Arch).
- **macOS (Apple Silicon, 11 or newer):** extract `stremio-native-macos-arm64.zip` and drag `Stremio.app` to Applications. It isn't signed by Apple, so the first time, right click › Open (or run `xattr -dr com.apple.quarantine /Applications/Stremio.app`).

It can sit next to an official Stremio install.

## X-Ray

Pause and the people on screen show up with photo, actor and character. The app recognizes the faces by itself. For animation you get the voice cast, plus the Brazilian dub when the audio is dubbed.

![X-Ray on pause, in the TV app](docs/img/xray.jpg)

## Watch party

Watch together with synced play, pause and position. The cinema room turns the video into a movie screen with everyone's avatar in a seat, Xbox 360 party style, with reactions.

![Cinema room](docs/img/sala-de-cinema.jpg)

## Seek bar previews

Frames over the seek bar, and a strip of scenes when you seek with the keyboard.

![Scene strip](docs/img/faixa-de-cenas.jpg)

## Themes

Stremio's themes, the fork's (Cinema, AMOLED, Shinobi, Código, Vila da Folha) or one from a link. The choice is saved to your account.

| Cinema | AMOLED |
| --- | --- |
| ![Cinema theme](docs/img/tema-cinema.jpg) | ![AMOLED theme](docs/img/tema-amoled.jpg) |

## Everything else

- Skip recap, intro and credits, from the public databases or found by the sound of the episodes, and jump to the next episode from the credits. You can mark them yourself in the player.
- Subtitles that stay in sync, subtitles made by people, from a file (drag and drop works) or a link, and AI subtitles.
- Audio and subtitle language remembered per series or film.
- Best match sorting for sources, and the next source in the same language when one fails.
- Flags on each source for its audio languages, read from what the addon wrote. When it says nothing, the title's original language is used (Wikidata).
- Turn an addon off without removing it, and see which ones didn't answer.
- Technical panel, HDR passthrough or tone mapping, speed from 0.25x to 3x, seek steps from 1 to 30 seconds, A-B repeat, frame by frame and shortcuts you can change.
- Anime4K (modes A, B, C and their fast versions), hardware decoding and your own `mpv.conf`.
- Miniplayer, picture in picture and fullscreen.
- Live TV with what's on air and CH+/CH-.
- Discover filters, recommendations, similar titles, more from the director, lists (Favorites, Watch again, Gave up), stats, and a library without an account.
- `magnet:`, `stremio://`, `.torrent` files and video files open in the running window.
- Tray icon, Discord Rich Presence, external player (VLC) and update check.
- Portuguese or English, following the system or Settings.
- Seasonal themes with lights and drawings (Christmas, New Year and others), which come on by themselves on the date.
- Torrents whose seeders right now can't keep up with the file are left out of the list, and one that sends next to nothing for 45 seconds gives way to the next.
- The time the film ends, on its page and in the player.
- The other films of the same franchise on the film page.
- Sharpness, colour banding removal and your own shaders (`.glsl` files in the data folder's `shaders`).

## Files

| | Data (settings, `mpv.conf`, log) | Cache (pictures) |
|---|---|---|
| Windows | `%APPDATA%\stremio-native` | `%LOCALAPPDATA%\stremio-native` |
| Linux | `~/.local/share/stremio-native` | `~/.cache/stremio-native` |
| macOS | `~/Library/Application Support/stremio-native` | `~/Library/Caches/stremio-native` |

Errors go to `stremio-native.log` in the data folder.

## Build

Clone [stremio-mobile](https://github.com/batatinhafcbatatinha-pixel/stremio-mobile) next to this folder (its `core` is this app's core), then:

    .\package.ps1             # Windows: dist\stremio-native and the zip (downloads libmpv)
    sh packaging/package.sh   # Linux, macOS (brew install mpv dylibbundler): dist/

Linux build libraries (Ubuntu): `pkg-config libssl-dev libfontconfig1-dev libxkbcommon-dev libwayland-dev`.

## Legal

Unofficial project, not affiliated with Stremio or Smart Code. It doesn't host or distribute any content. What you watch comes from the addons you install, and how you use it is up to you. The screenshots show public domain films.
