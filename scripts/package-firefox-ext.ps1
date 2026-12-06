<#
.SYNOPSIS
    Packages the Fluxa Firefox MV2 WebExtension into a standards-compliant .xpi archive.
.DESCRIPTION
    Validates zero UTF-8 BOM in extension/firefox/manifest.json and zero ES module
    export/import statements or innerHTML assignments in extension/firefox/**/*.js,
    then builds dist/fluxa-firefox-ext-<version>.xpi using an explicit allowlist and
    forward-slash (/) ZIP entry paths required by Firefox and AMO.
#>
[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir
$extDir = Join-Path $repoRoot "extension\firefox"
$manifestPath = Join-Path $extDir "manifest.json"

if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
    throw "Firefox extension manifest not found: $manifestPath"
}

# 1. Validate zero UTF-8 BOM in manifest.json
$manifestBytes = [System.IO.File]::ReadAllBytes($manifestPath)
if ($manifestBytes.Length -ge 3 -and $manifestBytes[0] -eq 0xEF -and $manifestBytes[1] -eq 0xBB -and $manifestBytes[2] -eq 0xBF) {
    throw "UTF-8 BOM detected in $manifestPath — Firefox rejects BOM-prefixed JSON manifests."
}

$manifestJson = [System.Text.Encoding]::UTF8.GetString($manifestBytes) | ConvertFrom-Json
if ($manifestJson.manifest_version -ne 2) {
    throw "Expected manifest_version 2, got $($manifestJson.manifest_version)"
}
$version = $manifestJson.version
if (-not $version) {
    throw "Missing version in manifest.json"
}

# 2. Validate explicit extension file allowlist
$allowedRelPaths = @(
    "manifest.json",
    "background/auto-capture.js",
    "background/index.js",
    "background/media-sniffer.js",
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
        throw "Required Firefox extension asset missing: $rel ($full)"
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

# 4. Package .xpi with strict forward-slash (/) entry paths
$distDir = Join-Path $repoRoot "dist"
if (-not (Test-Path -LiteralPath $distDir)) {
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null
}

$xpiPath = Join-Path $distDir "fluxa-firefox-ext-$version.xpi"
if (Test-Path -LiteralPath $xpiPath) {
    Remove-Item -LiteralPath $xpiPath -Force
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$extRootFull = [System.IO.Path]::GetFullPath($extDir).TrimEnd('\', '/')

$zipStream = [System.IO.File]::Open($xpiPath, [System.IO.FileMode]::Create)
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
                $inStream = [System.IO.File]::OpenRead($file.FullName)
                try {
                    $inStream.CopyTo($entryStream)
                } finally {
                    $inStream.Dispose()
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

# 5. Verify archive structure (manifest.json at root, zero backslash paths)
$verifyArchive = [System.IO.Compression.ZipFile]::OpenRead($xpiPath)
try {
    $entryNames = @($verifyArchive.Entries | ForEach-Object { $_.FullName })
    if (-not ($entryNames -contains "manifest.json")) {
        throw "Verification failed: manifest.json is not at the root of $xpiPath"
    }
    foreach ($name in $entryNames) {
        if ($name.Contains('\')) {
            throw "Verification failed: backslash found in XPI entry '$name'"
        }
    }
} finally {
    $verifyArchive.Dispose()
}

$xpiInfo = Get-Item -LiteralPath $xpiPath
$hash = (Get-FileHash -LiteralPath $xpiPath -Algorithm SHA256).Hash.ToLowerInvariant()

Write-Host "Firefox MV2 .xpi packaged and verified successfully:"
Write-Host "  Path:    $xpiPath"
Write-Host "  Size:    $($xpiInfo.Length) bytes"
Write-Host "  SHA256:  $hash"
Write-Host "  Entries ($($entryNames.Count)):"
foreach ($name in $entryNames) {
    Write-Host "    - $name"
}
