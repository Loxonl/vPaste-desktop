# Build locally without the regular dev launcher, its single-instance logic or user profile.
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../../../..").Path
$stage = Join-Path $env:TEMP ("vpaste-trim-" + [guid]::NewGuid())
$previous = @($env:CARGO_TARGET_DIR, $env:CARGO_PROFILE_DEV_DEBUG, $env:CARGO_NET_OFFLINE)
Push-Location $root
try {
    $env:CARGO_NET_OFFLINE = 'true'
    $env:CARGO_PROFILE_DEV_DEBUG = '0'
    $env:CARGO_TARGET_DIR = Join-Path $stage 'lab'
    cargo build --locked --manifest-path labs/content-scripts/Cargo.toml -p cs-harness --features windows-content-debug --bin vpaste-trim-host --bin cs-executor
    if ($LASTEXITCODE) { throw 'Could not build Rust Live and QuickJS' }
    npm.cmd run build
    if ($LASTEXITCODE) { throw 'Frontend build failed' }
    $env:CARGO_TARGET_DIR = Join-Path $stage 'client'
    cargo build --locked --manifest-path src-tauri/Cargo.toml --features content-trim-debug --bin vPaste
    if ($LASTEXITCODE) { throw 'WinUI build failed' }
    $app = Join-Path $stage 'client/debug'
    foreach ($name in 'vpaste-trim-host.exe','cs-executor.exe') {
        Copy-Item -LiteralPath (Join-Path $stage "lab/debug/$name") -Destination $app
    }
    # Inert fixture sidecars. The host never resolves these paths.
    [IO.File]::WriteAllText((Join-Path $app 'fixture.html'), '<b>  Bold  text  </b>')
    [IO.File]::WriteAllBytes((Join-Path $app 'fixture.png'), [Convert]::FromBase64String('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='))
    Write-Host "& '$app/vPaste.exe' --synthetic-trim"
} finally {
    $env:CARGO_TARGET_DIR, $env:CARGO_PROFILE_DEV_DEBUG, $env:CARGO_NET_OFFLINE = $previous
    Pop-Location
}
