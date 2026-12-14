<#
.SYNOPSIS
    Packages the Fluxa Chromium Manifest V3 WebExtension (Chrome, Edge, Brave, Opera, Vivaldi,
    Chromium, Arc & Supermium) into two verified ZIP archives.
.DESCRIPTION
    Validates zero UTF-8 BOM in extension/chromium/manifest.json, manifest_version == 3,
    deterministic RSA public key hash matching CHROMIUM_EXTENSION_ID, zero ES module
    export/import statements, and zero unsafe DOM sinks across extension/chromium/**/*.js.
    Produces:
      1. dist/fluxa-chromium-ext-<version>.zip   (includes deterministic public "key" for Load Unpacked)
      2. dist/fluxa-chromium-store-<version>.zip (strips "key" for Chrome Web Store / Edge Add-ons / Opera Add-ons)
#>
[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"

$expectedChromiumId = "elfekgpegmoilplfnlbhonoieollpbcc"
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir
$extDir = Join-Path $repoRoot "extension\chromium"
$manifestPath = Join-Path $extDir "manifest.json"

if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
    throw "Chromium extension manifest not found: $manifestPath"
}

# 1. Validate zero UTF-8 BOM in manifest.json
$manifestBytes = [System.IO.File]::ReadAllBytes($manifestPath)
if ($manifestBytes.Length -ge 3 -and $manifestBytes[0] -eq 0xEF -and $manifestBytes[1] -eq 0xBB -and $manifestBytes[2] -eq 0xBF) {
    throw "UTF-8 BOM detected in $manifestPath — Chromium rejects BOM-prefixed JSON manifests."
}

$manifestText = [System.Text.Encoding]::UTF8.GetString($manifestBytes)
$manifestJson = $manifestText | ConvertFrom-Json
if ($manifestJson.manifest_version -ne 3) {
    throw "Expected manifest_version 3, got $($manifestJson.manifest_version)"
}
$version = $manifestJson.version
if (-not $version) {
    throw "Missing version in Chromium manifest.json"
}
if (-not $manifestJson.key) {
    throw "Missing deterministic public 'key' in extension/chromium/manifest.json"
}

# Verify deterministic public key SHA-256 matches CHROMIUM_EXTENSION_ID
$derBytes = [System.Convert]::FromBase64String($manifestJson.key)
$sha = [System.Security.Cryptography.SHA256]::Create()
try {
    $digest = $sha.ComputeHash($derBytes)
} finally {
    $sha.Dispose()
}
$chars = New-Object char[] 32
for ($i = 0; $i -lt 16; $i++) {
    $chars[$i * 2] = [char](97 + (($digest[$i] -shr 4) -band 0x0F))
    $chars[$i * 2 + 1] = [char](97 + ($digest[$i] -band 0x0F))
}
$derivedId = -join $chars
if ($derivedId -ne $expectedChromiumId) {
    throw "Chromium public key ID mismatch: derived '$derivedId' != expected '$expectedChromiumId'"
}

# 2. Validate explicit extension file allowlist
$allowedRelPaths = @(
    "manifest.json",
    "background/sw.js",
    "background/auto-capture.js",
    "background/media-sniffer.js",
    "background/index.js",
    "content/alt-key-tracker.js",
    "content/video-button.js",
    "icons/icon-16.png",
    "icons/icon-32.png",
    "icons/icon-48.png",
    "icons/icon-128.png",
    "popup/popup.css",
    "popup/popup.html",
    "popup/popup.js"
)

$files = New-Object System.Collections.Generic.List[System.IO.FileInfo]
foreach ($rel in $allowedRelPaths) {
    $full = Join-Path $extDir ($rel.Replace('/', '\'))
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
        throw "Required Chromium extension asset missing: $rel ($full)"
    }
    $files.Add((Get-Item -LiteralPath $full))
}

# 3. Validate zero ES module export/import statements and zero unsafe innerHTML across packaged JS files
foreach ($js in ($files | Where-Object { $_.Extension -eq ".js" })) {
    $lines = @(Get-Content -LiteralPath $js.FullName)
    for ($i = 0; $i -lt $lines.Count; $i++) {
        if ($lines[$i] -match '^\s*(export|import)\b') {
            throw "Disallowed ES module statement in $($js.FullName):$($i + 1): $($lines[$i])"
        }
        if ($lines[$i] -match '\b(innerHTML|outerHTML|insertAdjacentHTML)\b') {
            throw "Disallowed unsafe DOM sink in $($js.FullName):$($i + 1): $($lines[$i])"
        }
    }
}

$distDir = Join-Path $repoRoot "dist"
if (-not (Test-Path -LiteralPath $distDir)) {
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$extRootFull = [System.IO.Path]::GetFullPath($extDir).TrimEnd('\', '/')

# Build Store-ready manifest text with the "key" line cleanly removed (CWS / Edge Add-ons reject "key")
$storeManifestText = [System.Text.RegularExpressions.Regex]::Replace(
    ($manifestText -replace "`r`n", "`n"),
    '(?m)^\s*"key"\s*:\s*"[^"]+"\s*,\r?\n',
    ''
)
# Validate stripped store manifest parses as valid JSON without "key"
$storeParsed = $storeManifestText | ConvertFrom-Json
if ($storeParsed.PSObject.Properties.Name -contains "key") {
    throw "Failed to strip 'key' property from store manifest"
}
$storeManifestBytes = $utf8NoBom.GetBytes($storeManifestText)

function New-ChromiumZip {
    param(
        [string]$OutPath,
        [byte[]]$OverrideManifestBytes
    )

    if (Test-Path -LiteralPath $OutPath) {
        Remove-Item -LiteralPath $OutPath -Force
    }
    $zipStream = [System.IO.File]::Open($OutPath, [System.IO.FileMode]::Create)
    try {
        $archive = New-Object System.IO.Compression.ZipArchive(
            $zipStream,
            [System.IO.Compression.ZipArchiveMode]::Create,
            $false
        )
        try {
            foreach ($file in $files) {
                $rel = $file.FullName.Substring($extRootFull.Length + 1).Replace('\', '/')
                $entry = $archive.CreateEntry($rel, [System.IO.Compression.CompressionLevel]::Optimal)
                $entryStream = $entry.Open()
                try {
                    if ($rel -eq "manifest.json" -and $null -ne $OverrideManifestBytes) {
                        $entryStream.Write($OverrideManifestBytes, 0, $OverrideManifestBytes.Length)
                    } else {
                        $inStream = [System.IO.File]::OpenRead($file.FullName)
                        try {
                            $inStream.CopyTo($entryStream)
                        } finally {
                            $inStream.Dispose()
                        }
                    }
                } finally {
                    $entryStream.Dispose()
                }
            }
        } finally {
            $archive.Dispose()
        }
    } finally {
        $zipStream.Dispose()
    }

    # Verify archive structure (manifest.json at root, zero backslash paths)
    $verifyArchive = [System.IO.Compression.ZipFile]::OpenRead($OutPath)
    try {
        $entryNames = @($verifyArchive.Entries | ForEach-Object { $_.FullName })
        if (-not ($entryNames -contains "manifest.json")) {
            throw "Verification failed: manifest.json is not at the root of $OutPath"
        }
        foreach ($name in $entryNames) {
            if ($name.Contains('\')) {
                throw "Verification failed: backslash found in ZIP entry '$name'"
            }
        }
    } finally {
        $verifyArchive.Dispose()
    }

    $info = Get-Item -LiteralPath $OutPath
    $hash = (Get-FileHash -LiteralPath $OutPath -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "  Path:   $OutPath"
    Write-Host "  Size:   $($info.Length) bytes"
    Write-Host "  SHA256: $hash"
}

$unpackedZip = Join-Path $distDir "fluxa-chromium-ext-$version.zip"
$storeZip = Join-Path $distDir "fluxa-chromium-store-$version.zip"

Write-Host "Chromium MV3 Extension ID verified: $derivedId"
Write-Host "Packaging Chromium MV3 Load-Unpacked ZIP (includes deterministic public key):"
New-ChromiumZip -OutPath $unpackedZip -OverrideManifestBytes $null
Write-Host "Packaging Chromium MV3 Store-Ready ZIP (Chrome Web Store / Edge Add-ons / Opera Add-ons):"
New-ChromiumZip -OutPath $storeZip -OverrideManifestBytes $storeManifestBytes
