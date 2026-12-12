<#
.SYNOPSIS
    Builds target-matched fluxa-host.exe and stages it as a Tauri externalBin
    at target/host-stage/fluxa-host-<triple>.exe.
.DESCRIPTION
    Resolves the Cargo target triple from -Target, Tauri CLI's TAURI_ENV_TARGET_TRIPLE
    environment variable, or `rustc -vV` host triple so every architecture (x64 & x86)
    maintains an isolated sidecar binary with zero cross-arch contamination.
#>
[CmdletBinding()]
param(
    [string]$Target = ""
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir
Set-Location -LiteralPath $repoRoot

if ([string]::IsNullOrWhiteSpace($Target) -and -not [string]::IsNullOrWhiteSpace($env:TAURI_ENV_TARGET_TRIPLE)) {
    $Target = $env:TAURI_ENV_TARGET_TRIPLE.Trim()
}

if ([string]::IsNullOrWhiteSpace($Target)) {
    $hostLine = (rustc -vV | Select-String '^host:\s+(.+)$').Matches
    if ($hostLine.Count -gt 0) {
        $Target = $hostLine[0].Groups[1].Value.Trim()
    } else {
        $Target = "x86_64-pc-windows-msvc"
    }
}

Write-Host "==> Staging fluxa-host.exe for target $Target..."
cargo build --release --target $Target -p fluxa-host
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$srcExe = Join-Path $repoRoot "target\$Target\release\fluxa-host.exe"
if (-not (Test-Path -LiteralPath $srcExe -PathType Leaf)) {
    throw "Expected fluxa-host.exe not found at: $srcExe"
}

$stageDir = Join-Path $repoRoot "target\host-stage"
if (-not (Test-Path -LiteralPath $stageDir)) {
    New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
}
$stageExe = Join-Path $stageDir "fluxa-host-$Target.exe"
Copy-Item -LiteralPath $srcExe -Destination $stageExe -Force
Write-Host "  Staged: $srcExe -> $stageExe"
