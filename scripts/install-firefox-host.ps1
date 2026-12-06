<#
.SYNOPSIS
    Installs, updates, or uninstalls the Fluxa Firefox Native Messaging host manifest for the current user.
.DESCRIPTION
    Writes the com.fluxa.host.json manifest file (without UTF-8 BOM) and registers its absolute path under
    HKCU:\Software\Mozilla\NativeMessagingHosts\com.fluxa.host. Pass -Uninstall to remove the registration.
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

if (-not $HostExePath) {
    $localExe = Join-Path $scriptDir "fluxa-host.exe"
    $repoRoot = Split-Path -Parent $scriptDir
    $releaseExe = Join-Path $repoRoot "target\release\fluxa-host.exe"
    $debugExe = Join-Path $repoRoot "target\debug\fluxa-host.exe"

    if (Test-Path -LiteralPath $localExe -PathType Leaf) {
        $HostExePath = (Resolve-Path -LiteralPath $localExe).ProviderPath
    } elseif (Test-Path -LiteralPath $releaseExe -PathType Leaf) {
        $HostExePath = (Resolve-Path -LiteralPath $releaseExe).ProviderPath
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

$manifestObj = [ordered]@{
    name = "com.fluxa.host"
    description = "Fluxa Download Manager Native Messaging Bridge"
    path = $HostExePath
    type = "stdio"
    allowed_extensions = @(
        "fluxa-extension@fluxa.app"
    )
}

$json = ConvertTo-Json $manifestObj -Depth 5

# CRITICAL: Write explicitly without UTF-8 BOM using System.IO.File
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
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
