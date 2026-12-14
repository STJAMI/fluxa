<#
.SYNOPSIS
    Installs, updates, or uninstalls Fluxa Native Messaging host manifests for ALL supported
    Windows browsers (Firefox, LibreWolf, Waterfox, Floorp, Zen, Chrome, Edge, Brave, Opera,
    Opera GX, Vivaldi, Chromium, Arc, and Supermium).
.DESCRIPTION
    Writes BOTH UTF-8-without-BOM manifests:
      - com.fluxa.host.json          (Gecko / Firefox / LibreWolf using allowed_extensions)
      - com.fluxa.host.chromium.json (Chromium MV3 browsers using allowed_origins)
    and registers all 7 per-user HKCU NativeMessagingHosts keys (no admin privileges required).
    Compatible with Windows PowerShell 2.0 (Windows 7 SP1) through PowerShell 7+.
.PARAMETER HostExePath
    Optional path to fluxa-host.exe. Defaults to .\fluxa-host.exe or target\...\release\fluxa-host.exe.
.PARAMETER ManifestPath
    Optional destination path for the Gecko JSON manifest. The Chromium manifest is written beside
    it as com.fluxa.host.chromium.json.
.PARAMETER ExtraChromiumExtensionIds
    Optional list of additional 32-character Chromium extension IDs (a-p) such as Chrome Web Store
    or Microsoft Edge Add-ons store IDs to authorize alongside Fluxa's deterministic unpacked ID.
.PARAMETER Uninstall
    Removes all 7 HKCU NativeMessagingHosts registry keys and deletes both manifest JSON files.
#>
[CmdletBinding()]
param (
    [string]$HostExePath,
    [string]$ManifestPath,
    [string[]]$ExtraChromiumExtensionIds = @(),
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$defaultChromiumId = "elfekgpegmoilplfnlbhonoieollpbcc"

$geckoRegKeys = @(
    "HKCU:\Software\Mozilla\NativeMessagingHosts\com.fluxa.host",
    "HKCU:\Software\LibreWolf\NativeMessagingHosts\com.fluxa.host"
)

$chromiumRegKeys = @(
    "HKCU:\Software\Google\Chrome\NativeMessagingHosts\com.fluxa.host",
    "HKCU:\Software\Microsoft\Edge\NativeMessagingHosts\com.fluxa.host",
    "HKCU:\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.fluxa.host",
    "HKCU:\Software\Vivaldi\NativeMessagingHosts\com.fluxa.host",
    "HKCU:\Software\Chromium\NativeMessagingHosts\com.fluxa.host"
)

function Resolve-NormalizedPath([string]$RawPath) {
    return $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($RawPath)
}

function Format-JsonEscapedString([string]$Value) {
    if ($null -eq $Value) { return "" }
    $escaped = $Value.Replace("\", "\\").Replace('"', '\"').Replace("`r", "\r").Replace("`n", "\n").Replace("`t", "\t")
    return $escaped
}

function Test-ValidChromiumExtensionId([string]$Id) {
    if ($null -eq $Id) { return $false }
    return ($Id -match '^[a-p]{32}$')
}

if (-not $HostExePath) {
    $localExe = Join-Path $scriptDir "fluxa-host.exe"
    $repoRoot = Split-Path -Parent $scriptDir
    $x64ReleaseExe = Join-Path $repoRoot "target\x86_64-pc-windows-msvc\release\fluxa-host.exe"
    $x86ReleaseExe = Join-Path $repoRoot "target\i686-pc-windows-msvc\release\fluxa-host.exe"
    $releaseExe = Join-Path $repoRoot "target\release\fluxa-host.exe"
    $debugExe = Join-Path $repoRoot "target\debug\fluxa-host.exe"

    if (Test-Path -LiteralPath $localExe -PathType Leaf) {
        $HostExePath = (Resolve-Path -LiteralPath $localExe).ProviderPath
    } elseif (Test-Path -LiteralPath $releaseExe -PathType Leaf) {
        $HostExePath = (Resolve-Path -LiteralPath $releaseExe).ProviderPath
    } elseif (Test-Path -LiteralPath $x64ReleaseExe -PathType Leaf) {
        $HostExePath = (Resolve-Path -LiteralPath $x64ReleaseExe).ProviderPath
    } elseif (Test-Path -LiteralPath $x86ReleaseExe -PathType Leaf) {
        $HostExePath = (Resolve-Path -LiteralPath $x86ReleaseExe).ProviderPath
    } elseif (Test-Path -LiteralPath $debugExe -PathType Leaf) {
        $HostExePath = (Resolve-Path -LiteralPath $debugExe).ProviderPath
    } else {
        $HostExePath = Resolve-NormalizedPath $releaseExe
    }
} else {
    $HostExePath = Resolve-NormalizedPath $HostExePath
}

$hostDir = Split-Path -Parent $HostExePath

if (-not $ManifestPath) {
    $portableFlag = Join-Path $hostDir "portable.flag"
    if (Test-Path -LiteralPath $portableFlag) {
        $ManifestPath = Join-Path $hostDir "data\native-messaging\com.fluxa.host.json"
    } else {
        $appData = [System.Environment]::GetFolderPath([System.Environment+SpecialFolder]::ApplicationData)
        $ManifestPath = Join-Path $appData "Fluxa\native-messaging\com.fluxa.host.json"
    }
} else {
    $ManifestPath = Resolve-NormalizedPath $ManifestPath
}

$manifestDir = [System.IO.Path]::GetDirectoryName($ManifestPath)
$chromiumManifestPath = Join-Path $manifestDir "com.fluxa.host.chromium.json"

if ($Uninstall) {
    foreach ($rk in ($geckoRegKeys + $chromiumRegKeys)) {
        if (Test-Path -LiteralPath $rk) {
            Remove-Item -LiteralPath $rk -Force
            Write-Host "Removed registry key: $rk"
        }
    }
    foreach ($mf in @($ManifestPath, $chromiumManifestPath)) {
        if (Test-Path -LiteralPath $mf -PathType Leaf) {
            Remove-Item -LiteralPath $mf -Force
            Write-Host "Removed manifest file: $mf"
        }
    }
    Write-Host "Fluxa Native Messaging hosts unregistered for all browsers."
    exit 0
}

if (-not (Test-Path -LiteralPath $HostExePath -PathType Leaf)) {
    throw "fluxa-host.exe not found at '$HostExePath'. Build fluxa-host first or pass -HostExePath."
}

$origins = New-Object System.Collections.Generic.List[string]
$origins.Add("chrome-extension://" + $defaultChromiumId + "/")
foreach ($rawId in $ExtraChromiumExtensionIds) {
    if ($null -eq $rawId) { continue }
    $cleanId = $rawId.Trim().ToLowerInvariant()
    if ($cleanId -eq "") { continue }
    if (-not (Test-ValidChromiumExtensionId $cleanId)) {
        throw "Invalid Chromium extension ID '$rawId': must be 32 lowercase characters (a-p)."
    }
    $origin = "chrome-extension://" + $cleanId + "/"
    if (-not $origins.Contains($origin)) {
        $origins.Add($origin)
    }
}

if (-not (Test-Path -LiteralPath $manifestDir)) {
    [System.IO.Directory]::CreateDirectory($manifestDir) | Out-Null
}

# Build RFC 8259 JSON manually for 100% PowerShell 2.0 (Windows 7 SP1) compatibility
$escapedHostPath = Format-JsonEscapedString $HostExePath
$geckoJsonLines = @(
    "{",
    '  "name": "com.fluxa.host",',
    '  "description": "Fluxa Download Manager Native Messaging Bridge",',
    ('  "path": "' + $escapedHostPath + '",'),
    '  "type": "stdio",',
    '  "allowed_extensions": [',
    '    "fluxa-extension@fluxa.app"',
    '  ]',
    "}"
)
$geckoJson = ($geckoJsonLines -join "`n") + "`n"

$originEntries = @()
for ($i = 0; $i -lt $origins.Count; $i++) {
    $comma = if ($i -lt ($origins.Count - 1)) { "," } else { "" }
    $originEntries += ('    "' + $origins[$i] + '"' + $comma)
}
$chromiumJsonLines = @(
    "{",
    '  "name": "com.fluxa.host",',
    '  "description": "Fluxa Download Manager Native Messaging Bridge",',
    ('  "path": "' + $escapedHostPath + '",'),
    '  "type": "stdio",',
    '  "allowed_origins": ['
) + $originEntries + @(
    '  ]',
    "}"
)
$chromiumJson = ($chromiumJsonLines -join "`n") + "`n"

# CRITICAL: Write explicitly without UTF-8 BOM using .NET 2.0-compatible constructor
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($ManifestPath, $geckoJson, $utf8NoBom)
[System.IO.File]::WriteAllText($chromiumManifestPath, $chromiumJson, $utf8NoBom)

foreach ($rk in $geckoRegKeys) {
    try {
        if (-not (Test-Path -LiteralPath $rk)) {
            New-Item -Path $rk -Force | Out-Null
        }
        Set-Item -LiteralPath $rk -Value $ManifestPath | Out-Null
    } catch {
        [Console]::Error.WriteLine("ERROR: Could not update registry key $($rk): $_")
        exit 1
    }
}

foreach ($rk in $chromiumRegKeys) {
    try {
        if (-not (Test-Path -LiteralPath $rk)) {
            New-Item -Path $rk -Force | Out-Null
        }
        Set-Item -LiteralPath $rk -Value $chromiumManifestPath | Out-Null
    } catch {
        [Console]::Error.WriteLine("ERROR: Could not update registry key $($rk): $_")
        exit 1
    }
}

Write-Host "Successfully registered Fluxa Native Messaging hosts for all browsers:"
Write-Host "  Host binary:       $HostExePath"
Write-Host "  Gecko manifest:    $ManifestPath (Firefox, Firefox ESR, LibreWolf, Waterfox, Floorp, Zen)"
Write-Host "  Chromium manifest: $chromiumManifestPath (Chrome, Edge, Brave, Opera/GX, Vivaldi, Chromium, Arc, Supermium)"
Write-Host "  Chromium ID:       $defaultChromiumId"
