<#
.SYNOPSIS
    Builds the Fluxa Download Manager Windows Portable ZIP archive(s) for x64 and/or x86.
.DESCRIPTION
    Builds the production UI bundle (with VITE_PREVIEW cleared), fluxa-host.exe (release),
    and fluxa.exe (release with custom-protocol) for the selected architecture(s), stages
    a clean portable directory containing portable.flag, install-firefox-host.ps1, and
    README-PORTABLE.txt, and writes dist/Fluxa-<version>-win64-portable.zip and/or
    dist/Fluxa-<version>-win32-portable.zip with sizes and SHA-256 checksums.
#>
[CmdletBinding()]
param(
    [string]$Version = "1.1.0",
    [ValidateSet("x64", "x86", "all")]
    [string]$Arch = "x64",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir
Set-Location -LiteralPath $repoRoot

# Ensure VITE_PREVIEW is never set for production portable builds
Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue

$arches = if ($Arch -eq "all") { @("x64", "x86") } else { @($Arch) }

if (-not $SkipBuild) {
    Write-Host "==> Building production UI bundle..."
    npm --prefix ui run build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$distDir = Join-Path $repoRoot "dist"
if (-not (Test-Path -LiteralPath $distDir)) {
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null
}

$installMultiScript = Join-Path $repoRoot "scripts\install-browser-hosts.ps1"
$installFirefoxScript = Join-Path $repoRoot "scripts\install-firefox-host.ps1"
foreach ($s in @($installMultiScript, $installFirefoxScript)) {
    if (-not (Test-Path -LiteralPath $s -PathType Leaf)) {
        throw "Required script missing: $s"
    }
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

foreach ($targetArch in $arches) {
    $triple = if ($targetArch -eq "x86") { "i686-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
    $winTag = if ($targetArch -eq "x86") { "win32" } else { "win64" }
    $archLabel = if ($targetArch -eq "x86") { "Windows x86 (32-bit)" } else { "Windows x64 (64-bit)" }

    if (-not $SkipBuild) {
        Write-Host "==> Building fluxa-host.exe ($triple, release)..."
        cargo build --release --target $triple -p fluxa-host
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

        Write-Host "==> Building fluxa.exe ($triple, release, custom-protocol)..."
        cargo build --release --target $triple -p fluxa-desktop --features custom-protocol
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    $fluxaExe = Join-Path $repoRoot "target\$triple\release\fluxa.exe"
    $hostExe = Join-Path $repoRoot "target\$triple\release\fluxa-host.exe"

    # Backward-compatible fallback when -SkipBuild is used after a host-default x64 build
    if ($SkipBuild -and $targetArch -eq "x64") {
        if (-not (Test-Path -LiteralPath $fluxaExe -PathType Leaf)) {
            $fluxaExe = Join-Path $repoRoot "target\release\fluxa.exe"
        }
        if (-not (Test-Path -LiteralPath $hostExe -PathType Leaf)) {
            $hostExe = Join-Path $repoRoot "target\release\fluxa-host.exe"
        }
    }

    foreach ($f in @($fluxaExe, $hostExe)) {
        if (-not (Test-Path -LiteralPath $f -PathType Leaf)) {
            throw "Required build artifact missing for $targetArch ($triple): $f"
        }
    }

    $stageDir = Join-Path $distDir "Fluxa-$Version-$winTag-portable"
    if (Test-Path -LiteralPath $stageDir) {
        Remove-Item -LiteralPath $stageDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

    Copy-Item -LiteralPath $fluxaExe -Destination (Join-Path $stageDir "fluxa.exe") -Force
    Copy-Item -LiteralPath $hostExe -Destination (Join-Path $stageDir "fluxa-host.exe") -Force
    Copy-Item -LiteralPath $installMultiScript -Destination (Join-Path $stageDir "install-browser-hosts.ps1") -Force
    Copy-Item -LiteralPath $installFirefoxScript -Destination (Join-Path $stageDir "install-firefox-host.ps1") -Force

    # Marker file enabling portable mode (all runtime data stored in .\data\)
    [System.IO.File]::WriteAllText((Join-Path $stageDir "portable.flag"), "", $utf8NoBom)

    $readmePortable = @"
Fluxa Download Manager v$Version — Portable Edition ($archLabel)
Supported OS: Windows 7 SP1, Windows 8/8.1, Windows 10, Windows 11
=======================================================================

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

2. Windows 7 SP1 / Windows 8.1 Requirement
   Windows 7 SP1 and Windows 8/8.1 require Microsoft Edge WebView2 Runtime
   v109.0.1518.140 ($targetArch). No Visual C++ Redistributable or KB2999226
   update is required (Fluxa links the C runtime statically).
   Official Microsoft Update Catalog search:
     https://www.catalog.update.microsoft.com/Search.aspx?q=109.0.1518.140

3. Optional Browser Extension Integration (All Windows Browsers)
   Run the included PowerShell script once from this folder (compatible with
   PowerShell 2.0 on Windows 7 SP1 through PowerShell 7+) to register the
   portable fluxa-host.exe bridge for Firefox, Firefox ESR, LibreWolf, Waterfox,
   Floorp, Zen, Google Chrome, Microsoft Edge, Brave, Opera / Opera GX, Vivaldi,
   Chromium, Arc, and Supermium (per-user HKCU, no admin needed):

     powershell -ExecutionPolicy Bypass -File .\install-browser-hosts.ps1

   To unregister later:

     powershell -ExecutionPolicy Bypass -File .\install-browser-hosts.ps1 -Uninstall

   Browser Extensions:
     - Firefox / LibreWolf (MV2): https://addons.mozilla.org/firefox/addon/fluxa-integration/
     - Chrome / Edge / Brave / Opera / Vivaldi (MV3): extract fluxa-chromium-ext-$Version.zip
       and load unpacked at chrome://extensions or edge://extensions (Developer mode).

4. Moving or Backing Up
   Close Fluxa completely ("Exit Fluxa" from the system tray), then copy this
   entire folder to a USB drive or another PC.
"@
    $readmePortable = $readmePortable -replace "`r`n", "`n"
    [System.IO.File]::WriteAllText((Join-Path $stageDir "README-PORTABLE.txt"), $readmePortable + "`n", $utf8NoBom)

    $zipPath = Join-Path $distDir "Fluxa-$Version-$winTag-portable.zip"
    if (Test-Path -LiteralPath $zipPath) {
        Remove-Item -LiteralPath $zipPath -Force
    }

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
    Write-Host "Portable ZIP ($targetArch) built successfully:"
    Write-Host "  Path:   $zipPath"
    Write-Host "  Size:   $($zipInfo.Length) bytes ($sizeMiB MiB)"
    Write-Host "  SHA256: $hash"
}
