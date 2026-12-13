#!/bin/sh
# Installs Stremio for this user: the program in ~/.local/opt/stremio-native,
# a link in ~/.local/bin and the menu entry (which also opens stremio:// and,
# when nothing else does, magnet: links). Needs libmpv from the system:
#   Ubuntu/Debian: sudo apt install libmpv2 libxkbcommon-x11-0     Fedora: sudo dnf install mpv-libs
#   Arch: sudo pacman -S mpv
set -eu
here=$(cd "$(dirname "$0")" && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
dest=$HOME/.local/opt/stremio-native
mkdir -p "$dest" "$HOME/.local/bin" "$data/applications" "$data/icons/hicolor/256x256/apps"
cp -R "$here/stremio-native" "$here/shaders" "$dest/"
ln -sf "$dest/stremio-native" "$HOME/.local/bin/stremio-native"
cp "$here/stremio-native.png" "$data/icons/hicolor/256x256/apps/stremio-native.png"
cat > "$data/applications/stremio-native.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Stremio
Comment=Stremio, native
Exec="$dest/stremio-native" %u
Icon=stremio-native
Terminal=false
Categories=AudioVideo;Video;Player;
MimeType=x-scheme-handler/stremio;
DESKTOP
command -v update-desktop-database >/dev/null && update-desktop-database "$data/applications" || true
command -v xdg-mime >/dev/null && xdg-mime default stremio-native.desktop x-scheme-handler/stremio || true
if ! ldconfig -p 2>/dev/null | grep -q 'libmpv\.so'; then
    echo "Falta o libmpv (vídeo): sudo apt install libmpv2 / sudo dnf install mpv-libs / sudo pacman -S mpv"
fi
echo "Instalado: abra pelo menu ou rode stremio-native"
