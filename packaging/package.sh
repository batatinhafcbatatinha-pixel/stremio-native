#!/bin/sh
# Builds the app and packs it for this system, in dist/:
#   Linux: stremio-native-linux-x86_64.tar.gz (the program, the Anime4K
#          shaders, the icon and install.sh; libmpv comes from the system).
#   macOS: stremio-native-macos-<arch>.zip with Stremio.app, libmpv and its
#          libraries inside (from Homebrew: brew install mpv dylibbundler).
# No Node.js, no web runtime.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
cargo build --release ${JOBS:+-j "$JOBS"}
rm -rf dist && mkdir -p dist

case "$(uname -s)" in
Linux)
    out=dist/stremio-native
    mkdir -p "$out"
    cp target/release/stremio-native "$out/"
    cp -R shaders "$out/"
    cp images/icon.png "$out/stremio-native.png"
    cp packaging/linux/install.sh "$out/"
    chmod +x "$out/install.sh" "$out/stremio-native"
    tar -C dist -czf dist/stremio-native-linux-x86_64.tar.gz stremio-native
    ;;
Darwin)
    app="dist/Stremio.app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Frameworks"
    cp target/release/stremio-native "$app/Contents/MacOS/"
    cp -R shaders "$app/Contents/MacOS/"
    version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
    sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
    # The icon, from images/icon.png.
    iconset=dist/icon.iconset
    mkdir -p "$iconset"
    for size in 16 32 128 256 512; do
        sips -z $size $size images/icon.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
        sips -z $((size * 2)) $((size * 2)) images/icon.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$iconset" -o "$app/Contents/Resources/icon.icns"
    rm -rf "$iconset"
    # libmpv and everything it links, with their paths pointing inside the app.
    mpv="$(brew --prefix)/lib/libmpv.2.dylib"
    cp -L "$mpv" "$app/Contents/Frameworks/libmpv.2.dylib"
    chmod u+w "$app/Contents/Frameworks/libmpv.2.dylib"
    install_name_tool -id @rpath/libmpv.2.dylib "$app/Contents/Frameworks/libmpv.2.dylib"
    dylibbundler -of -cd -b -x "$app/Contents/Frameworks/libmpv.2.dylib" -d "$app/Contents/Frameworks" -p @loader_path/
    # dylibbundler can add the same rpath more than once, and macOS then
    # refuses the library ("duplicate LC_RPATH"): keep one of each.
    for lib in "$app"/Contents/Frameworks/*.dylib; do
        otool -l "$lib" | awk '/cmd LC_RPATH/ { getline; getline; print $2 }' | sort | uniq -d | while read -r rpath; do
            count=$(otool -l "$lib" | awk '/cmd LC_RPATH/ { getline; getline; print $2 }' | grep -cx "$rpath")
            while [ "$count" -gt 1 ]; do
                install_name_tool -delete_rpath "$rpath" "$lib"
                count=$((count - 1))
            done
        done
    done
    # Unsigned by Apple: an ad-hoc signature, which Apple Silicon requires.
    codesign --force --deep --sign - "$app"
    arch=$(uname -m)
    (cd dist && ditto -c -k --keepParent Stremio.app "stremio-native-macos-$arch.zip")
    ;;
*)
    echo "Windows: package.ps1" >&2
    exit 1
    ;;
esac
ls -la dist
