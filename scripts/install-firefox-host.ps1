<#
.SYNOPSIS
    Installs, updates, or uninstalls the Fluxa Firefox Native Messaging host manifest for the current user.
.DESCRIPTION
    Writes the com.fluxa.host.json manifest file (without UTF-8 BOM) and registers its absolute path under
    HKCU:\Software\Mozilla\NativeMessagingHosts\com.fluxa.host. Pass -Uninstall to remove the registration.
    Compatible with Windows PowerShell 2.0 (Windows 7 SP1) through PowerShell 7+.
.PARAMETER HostExePath
    Optional path to fluxa-host.exe. Defaults to .\fluxa-host.exe, target\release\fluxa-host.exe, or target\debug\fluxa-host.exe.
.PARAMETER ManifestPath
    Optional destination path for the JSON manifest. Defaults to <host-dir>\data\native-messaging\com.fluxa.host.json
    when portable.flag exists beside fluxa-host.exe, or %APPDATA%\Fluxa\native-messaging\com.fluxa.host.json otherwise.
.PARAMETER Uninstall
    Removes HKCU:\Software\Mozilla\NativeMessagingHosts\com.fluxa.host and deletes the manifest JSON file.
#>
[CmdletBinding()]
param (
    [string]$HostExePath,
    [string]$ManifestPath,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$regKey = "HKCU:\Software\Mozilla\NativeMessagingHosts\com.fluxa.host"

function Resolve-NormalizedPath([string]$RawPath) {
    return $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($RawPath)
}

function Format-JsonEscapedString([string]$Value) {
    if ($null -eq $Value) { return "" }
    $escaped = $Value.Replace("\", "\\").Replace('"', '\"').Replace("`r", "\r").Replace("`n", "\n").Replace("`t", "\t")
    return $escaped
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

if ($Uninstall) {
    if (Test-Path -LiteralPath $regKey) {
        Remove-Item -LiteralPath $regKey -Force
        Write-Host "Removed registry key: $regKey"
    }
    if (Test-Path -LiteralPath $ManifestPath -PathType Leaf) {
        Remove-Item -LiteralPath $ManifestPath -Force
        Write-Host "Removed manifest file: $ManifestPath"
    }
    Write-Host "Fluxa Firefox Native Messaging host unregistered."
    exit 0
}

if (-not (Test-Path -LiteralPath $HostExePath -PathType Leaf)) {
    throw "fluxa-host.exe not found at '$HostExePath'. Build fluxa-host first or pass -HostExePath."
}

$manifestDir = [System.IO.Path]::GetDirectoryName($ManifestPath)
if (-not (Test-Path -LiteralPath $manifestDir)) {
    [System.IO.Directory]::CreateDirectory($manifestDir) | Out-Null
}

# Build RFC 8259 JSON manually for 100% PowerShell 2.0 (Windows 7 SP1) compatibility
$escapedHostPath = Format-JsonEscapedString $HostExePath
$jsonLines = @(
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
$json = ($jsonLines -join "`n") + "`n"

# CRITICAL: Write explicitly without UTF-8 BOM using .NET 2.0-compatible constructor
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($ManifestPath, $json, $utf8NoBom)

try {
    if (-not (Test-Path -LiteralPath $regKey)) {
        New-Item -Path $regKey -Force | Out-Null
    }
    Set-Item -LiteralPath $regKey -Value $ManifestPath | Out-Null
} catch {
    [Console]::Error.WriteLine("ERROR: Could not update registry key $($regKey): $_")
    exit 1
}

Write-Host "Successfully registered Fluxa Firefox Native Messaging host:"
Write-Host "  Host binary:   $HostExePath"
Write-Host "  Manifest JSON: $ManifestPath"
Write-Host "  Registry key:  $regKey -> (default) = $ManifestPath"
