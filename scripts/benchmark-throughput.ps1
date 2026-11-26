<#
.SYNOPSIS
    Runs the reproducible local multi-segment throughput benchmark (16 MiB @ 2 MiB/s per connection).
#>
[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir
Set-Location $repoRoot

cargo run --release -p fluxa-engine --example bench_throughput
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
