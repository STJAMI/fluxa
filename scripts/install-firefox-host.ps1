<#
.SYNOPSIS
    Installs and registers the Fluxa Firefox Native Messaging host manifest into the current user's registry.
.DESCRIPTION
    Writes the com.fluxa.host.json manifest file (without UTF-8 BOM) and registers its absolute path under
    HKCU:\Software\Mozilla\NativeMessagingHosts\com.fluxa.host.
.PARAMETER HostExePath
    Optional path to fluxa-host.exe. Defaults to target\release\fluxa-host.exe or target\debug\fluxa-host.exe.
.PARAMETER ManifestPath
    Optional destination path for the JSON manifest. Defaults to %APPDATA%\Fluxa\native-messaging\com.fluxa.host.json.
#>
[CmdletBinding()]
param (
    [string]$HostExePath,
    [string]$ManifestPath
)

$ErrorActionPreference = "Stop"

if (-not $HostExePath) {
    $scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
    $localExe = Join-Path $scriptDir "fluxa-host.exe"
    $repoRoot = Split-Path -Parent $scriptDir
    $releaseExe = Join-Path $repoRoot "target\release\fluxa-host.exe"
    $debugExe = Join-Path $repoRoot "target\debug\fluxa-host.exe"

    if (Test-Path $localExe) {
        $HostExePath = (Resolve-Path $localExe).Path
    } elseif (Test-Path $releaseExe) {
        $HostExePath = (Resolve-Path $releaseExe).Path
    } elseif (Test-Path $debugExe) {
        $HostExePath = (Resolve-Path $debugExe).Path
    } else {
        $HostExePath = [System.IO.Path]::GetFullPath($releaseExe)
    }
} else {
    $HostExePath = [System.IO.Path]::GetFullPath($HostExePath)
}

if (-not $ManifestPath) {
    $appData = [System.Environment]::GetFolderPath([System.Environment+SpecialFolder]::ApplicationData)
    $ManifestPath = Join-Path $appData "Fluxa\native-messaging\com.fluxa.host.json"
} else {
    $ManifestPath = [System.IO.Path]::GetFullPath($ManifestPath)
}

$manifestDir = [System.IO.Path]::GetDirectoryName($ManifestPath)
if (-not (Test-Path $manifestDir)) {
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

$regKey = "HKCU:\Software\Mozilla\NativeMessagingHosts\com.fluxa.host"
try {
    if (-not (Test-Path $regKey)) {
        New-Item -Path $regKey -Force | Out-Null
    }
    Set-Item -Path $regKey -Value $ManifestPath | Out-Null
    Write-Host "  Registry key:  $regKey -> (default) = $ManifestPath"
} catch {
    Write-Warning "Could not update registry key $($regKey): $_"
}

Write-Host "Successfully registered Fluxa Firefox Native Messaging host:"
Write-Host "  Host binary:   $HostExePath"
Write-Host "  Manifest JSON: $ManifestPath"
Write-Host "  Registry key:  $regKey -> (default) = $ManifestPath"
