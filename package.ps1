# Builds the app and puts what it needs to run in dist\stremio-native:
# the program, libmpv-2.dll (video) and the Anime4K shaders. No Node.js,
# no web runtime.
$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$env:RUSTUP_TOOLCHAIN = "stable"
Push-Location $root
try {
    if ($env:JOBS) { cargo build --release -j $env:JOBS } else { cargo build --release -j 2 }
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    $out = Join-Path $root "dist\stremio-native"
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item "target\release\stremio-native.exe" $out -Force
    # libmpv 0.41.0, kept in this repository's "deps" release.
    $mpv = "target\release\libmpv-2.dll"
    if (-not (Test-Path $mpv)) {
        $zip = "target\libmpv-2_x64.zip"
        Invoke-WebRequest "https://github.com/batatinhafcbatatinha-pixel/stremio-native/releases/download/deps/libmpv-2_x64.zip" -OutFile $zip
        if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne "1113074D9294D989C784CBA5B1ED055644FAB07C19B299C9D2FEBEDD510E8EF5") { throw "libmpv-2_x64.zip: unexpected SHA-256" }
        Expand-Archive $zip -DestinationPath "target\release" -Force
    }
    Copy-Item $mpv $out -Force
    New-Item -ItemType Directory -Force (Join-Path $out "shaders") | Out-Null
    Copy-Item "shaders\anime4k" (Join-Path $out "shaders") -Recurse -Force
    Compress-Archive -Path "$out\*" -DestinationPath (Join-Path $root "dist\stremio-native-windows-x64.zip") -Force
    Write-Host "dist\stremio-native ready"
} finally {
    Pop-Location
}
