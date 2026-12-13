# Builds the app and puts what it needs to run in dist\stremio-native:
# the program, libmpv-2.dll (video) and the Anime4K shaders. No Node.js,
# no web runtime.
$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$env:RUSTUP_TOOLCHAIN = "stable"
Push-Location $root
try {
    cargo build --release -j 2
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    $out = Join-Path $root "dist\stremio-native"
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item "target\release\stremio-native.exe" $out -Force
    $mpv = @("target\release\libmpv-2.dll", "..\stremio-shell-ng\libmpv-2.dll") | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $mpv) { throw "libmpv-2.dll not found (put it next to the program)" }
    Copy-Item $mpv $out -Force
    New-Item -ItemType Directory -Force (Join-Path $out "shaders") | Out-Null
    Copy-Item "shaders\anime4k" (Join-Path $out "shaders") -Recurse -Force
    Compress-Archive -Path "$out\*" -DestinationPath (Join-Path $root "dist\stremio-native-windows-x64.zip") -Force
    Write-Host "dist\stremio-native ready"
} finally {
    Pop-Location
}
