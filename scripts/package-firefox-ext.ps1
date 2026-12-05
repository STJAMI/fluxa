<#
.SYNOPSIS
    Packages the Fluxa Firefox MV2 WebExtension into a standards-compliant .xpi archive.
.DESCRIPTION
    Validates zero UTF-8 BOM in extension/firefox/manifest.json and zero ES module
    export/import statements in extension/firefox/**/*.js, then builds
    dist/fluxa-firefox-ext-<version>.xpi using forward-slash (/) ZIP entry paths
    required by Firefox and AMO.
#>
[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir
$extDir = Join-Path $repoRoot "extension\firefox"
$manifestPath = Join-Path $extDir "manifest.json"

if (-not (Test-Path $manifestPath)) {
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

# 2. Validate zero ES module export/import statements across extension/firefox/**/*.js
$jsFiles = @(Get-ChildItem -LiteralPath $extDir -Recurse -Filter "*.js" -File)
foreach ($js in $jsFiles) {
    $lines = @(Get-Content -LiteralPath $js.FullName)
    for ($i = 0; $i -lt $lines.Count; $i++) {
        if ($lines[$i] -match '^\s*(export|import)\b') {
            throw "Disallowed ES module statement in $($js.FullName):$($i + 1): $($lines[$i])"
        }
    }
}

# 3. Package .xpi with strict forward-slash (/) entry paths
$distDir = Join-Path $repoRoot "dist"
if (-not (Test-Path $distDir)) {
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null
}

$xpiPath = Join-Path $distDir "fluxa-firefox-ext-$version.xpi"
if (Test-Path $xpiPath) {
    Remove-Item -Force $xpiPath
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$extRootFull = [System.IO.Path]::GetFullPath($extDir).TrimEnd('\', '/')
$files = Get-ChildItem -Path $extDir -Recurse -File | Sort-Object FullName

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

# 4. Verify archive structure (manifest.json at root, zero backslash paths)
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

$xpiInfo = Get-Item $xpiPath
$hash = (Get-FileHash -Path $xpiPath -Algorithm SHA256).Hash.ToLowerInvariant()

Write-Host "Firefox MV2 .xpi packaged and verified successfully:"
Write-Host "  Path:    $xpiPath"
Write-Host "  Size:    $($xpiInfo.Length) bytes"
Write-Host "  SHA256:  $hash"
Write-Host "  Entries ($($entryNames.Count)):"
foreach ($name in $entryNames) {
    Write-Host "    - $name"
}
