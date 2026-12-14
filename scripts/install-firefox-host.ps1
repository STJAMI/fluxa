<#
.SYNOPSIS
    Backward-compatible entry point that registers/unregisters Fluxa Native Messaging hosts
    for Firefox/LibreWolf and all Chromium browsers (Chrome, Edge, Brave, Opera, Vivaldi).
.DESCRIPTION
    Delegates to install-browser-hosts.ps1 in the same directory. Compatible with
    Windows PowerShell 2.0 (Windows 7 SP1) through PowerShell 7+.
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
$multiScript = Join-Path $scriptDir "install-browser-hosts.ps1"
if (-not (Test-Path -LiteralPath $multiScript -PathType Leaf)) {
    throw "Required script missing: $multiScript"
}

$forwardArgs = @{}
if ($HostExePath) { $forwardArgs["HostExePath"] = $HostExePath }
if ($ManifestPath) { $forwardArgs["ManifestPath"] = $ManifestPath }
if ($ExtraChromiumExtensionIds -and $ExtraChromiumExtensionIds.Count -gt 0) {
    $forwardArgs["ExtraChromiumExtensionIds"] = $ExtraChromiumExtensionIds
}
if ($Uninstall) { $forwardArgs["Uninstall"] = $true }

& $multiScript @forwardArgs
exit $LASTEXITCODE
