<#
.SYNOPSIS
    Builds the Fluxa Download Manager Windows x64 Portable ZIP archive.
.DESCRIPTION
    Builds the production UI bundle (with VITE_PREVIEW cleared), fluxa-host.exe (release),
    and fluxa.exe (release with custom-protocol), stages a clean portable directory containing
    portable.flag, install-firefox-host.ps1, and README-PORTABLE.txt inside a top-level
    Fluxa-<version>-portable\ folder, and writes dist/Fluxa-<version>-win64-portable.zip
    with its size and SHA-256 checksum.
#>
[CmdletBinding()]
param(
    [string]$Version = "1.0.0",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir
Set-Location -LiteralPath $repoRoot

# Ensure VITE_PREVIEW is never set for production portable builds
Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue

if (-not $SkipBuild) {
    Write-Host "==> Building production UI bundle..."
    npm --prefix ui run build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "==> Building fluxa-host.exe (release)..."
    cargo build --release -p fluxa-host
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "==> Building fluxa.exe (release, custom-protocol)..."
    cargo build --release -p fluxa-desktop --features custom-protocol
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$fluxaExe = Join-Path $repoRoot "target\release\fluxa.exe"
$hostExe = Join-Path $repoRoot "target\release\fluxa-host.exe"
$installScript = Join-Path $repoRoot "scripts\install-firefox-host.ps1"

foreach ($f in @($fluxaExe, $hostExe, $installScript)) {
    if (-not (Test-Path -LiteralPath $f -PathType Leaf)) {
        throw "Required build artifact missing: $f"
    }
}

$distDir = Join-Path $repoRoot "dist"
if (-not (Test-Path -LiteralPath $distDir)) {
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null
}

$stageDir = Join-Path $distDir "Fluxa-$Version-portable"
if (Test-Path -LiteralPath $stageDir) {
    Remove-Item -LiteralPath $stageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

Copy-Item -LiteralPath $fluxaExe -Destination (Join-Path $stageDir "fluxa.exe") -Force
Copy-Item -LiteralPath $hostExe -Destination (Join-Path $stageDir "fluxa-host.exe") -Force
Copy-Item -LiteralPath $installScript -Destination (Join-Path $stageDir "install-firefox-host.ps1") -Force

# Marker file enabling portable mode (all runtime data stored in .\data\)
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
[System.IO.File]::WriteAllText((Join-Path $stageDir "portable.flag"), "", $utf8NoBom)

$readmePortable = @"
Fluxa Download Manager v$Version — Portable Edition (Windows x64)
================================================================

1. Running Portable Mode
   Double-click fluxa.exe to start Fluxa. Because portable.flag is present
   next to fluxa.exe, all runtime files are kept inside the local .\data\
   folder instead of %APPDATA%\Fluxa:
     - .\data\fluxa.db        (download history, queues, schedules, settings)
     - .\data\logs\           (rotating diagnostic logs)
     - .\data\temp\           (active .fluxa-part partial files)
     - .\data\torrents\       (BitTorrent session state)
     - .\data\webview2\       (isolated WebView2 user profile)
     - .\data\cookies-tmp\    (ephemeral cookie files, cleaned on startup)

2. Optional Firefox Extension Integration
   Run the included PowerShell script once from this folder to register the
   portable fluxa-host.exe bridge with Firefox (per-user HKCU, no admin needed):

     powershell -ExecutionPolicy Bypass -File .\install-firefox-host.ps1

   To unregister later:

     powershell -ExecutionPolicy Bypass -File .\install-firefox-host.ps1 -Uninstall

3. Moving or Backing Up
   Close Fluxa completely ("Exit Fluxa" from the system tray), then copy this
   entire folder to a USB drive or another PC.
"@
[System.IO.File]::WriteAllText((Join-Path $stageDir "README-PORTABLE.txt"), $readmePortable, $utf8NoBom)

$zipPath = Join-Path $distDir "Fluxa-$Version-win64-portable.zip"
if (Test-Path -LiteralPath $zipPath) {
    Remove-Item -LiteralPath $zipPath -Force
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $stageDir,
    $zipPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $true
)

Remove-Item -LiteralPath $stageDir -Recurse -Force

$zipInfo = Get-Item -LiteralPath $zipPath
$sizeMiB = [Math]::Round($zipInfo.Length / 1MB, 2)
$hash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()

Write-Host ""
Write-Host "Portable ZIP built successfully:"
Write-Host "  Path:   $zipPath"
Write-Host "  Size:   $($zipInfo.Length) bytes ($sizeMiB MiB)"
Write-Host "  SHA256: $hash"
