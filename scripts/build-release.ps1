<#
.SYNOPSIS
    Builds and verifies all Fluxa Download Manager release artifacts (x64 & x86 NSIS installers,
    x64 & x86 Portable ZIPs, Firefox MV2 .xpi, and SHA256SUMS.txt).
.DESCRIPTION
    Guarantees target-matched bundling so 32-bit (i686-pc-windows-msvc) NSIS installers never
    accidentally embed a 64-bit fluxa-host.exe, verifies every produced fluxa.exe and
    fluxa-host.exe against PE machine type, subsystem 6.01, zero Win8+ APIs, and zero dynamic
    CRT imports, and generates LF-only UTF-8-without-BOM dist\SHA256SUMS.txt.
#>
[CmdletBinding()]
param(
    [string]$Version = "1.1.0",
    [ValidateSet("x64", "x86", "all")]
    [string]$Arch = "all",
    [switch]$SkipUiBuild,
    [switch]$SkipXpi
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir
Set-Location -LiteralPath $repoRoot

Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue

function Read-U16([byte[]]$b, [int]$o) { return [BitConverter]::ToUInt16($b, $o) }
function Read-U32([byte[]]$b, [int]$o) { return [BitConverter]::ToUInt32($b, $o) }
function Read-U64([byte[]]$b, [int]$o) { return [BitConverter]::ToUInt64($b, $o) }

function Read-CString([byte[]]$b, [int]$o) {
    $end = $o
    while ($end -lt $b.Length -and $b[$end] -ne 0) { $end++ }
    return [System.Text.Encoding]::ASCII.GetString($b, $o, $end - $o)
}

function Convert-RvaToOffset($sections, [uint32]$rva) {
    foreach ($s in $sections) {
        $span = [Math]::Max($s.VSize, $s.RawSize)
        if ($rva -ge $s.VAddr -and $rva -lt ($s.VAddr + $span)) {
            $delta = $rva - $s.VAddr
            if ($delta -lt $s.RawSize) {
                return [int]($s.RawPtr + $delta)
            }
        }
    }
    return -1
}

function Assert-Win7CompatiblePe {
    param(
        [string]$ExePath,
        [uint16]$ExpectedMachine,
        [uint16]$ExpectedSubsystem
    )

    if (-not (Test-Path -LiteralPath $ExePath -PathType Leaf)) {
        throw "PE audit failed: file not found: $ExePath"
    }
    $bytes = [System.IO.File]::ReadAllBytes($ExePath)
    if ($bytes.Length -lt 0x40 -or $bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) {
        throw "PE audit failed: not an MZ executable: $ExePath"
    }
    $peOff = [int](Read-U32 $bytes 0x3C)
    $coffOff = $peOff + 4
    $machine = Read-U16 $bytes $coffOff
    $numSec = [int](Read-U16 $bytes ($coffOff + 2))
    $optSize = [int](Read-U16 $bytes ($coffOff + 16))
    $optOff = $coffOff + 20
    $magic = Read-U16 $bytes $optOff
    $isPe32Plus = ($magic -eq 0x020B)

    $majorSub = Read-U16 $bytes ($optOff + 48)
    $minorSub = Read-U16 $bytes ($optOff + 50)
    $subsystem = Read-U16 $bytes ($optOff + 68)

    if ($machine -ne $ExpectedMachine) {
        throw ("PE audit failed for {0}: machine 0x{1:x4} != expected 0x{2:x4}" -f $ExePath, $machine, $ExpectedMachine)
    }
    if ($subsystem -ne $ExpectedSubsystem) {
        throw ("PE audit failed for {0}: subsystem {1} != expected {2}" -f $ExePath, $subsystem, $ExpectedSubsystem)
    }
    if ($majorSub -gt 6 -or ($majorSub -eq 6 -and $minorSub -gt 1)) {
        throw ("PE audit failed for {0}: subsystem version {1}.{2:D2} exceeds Windows 7 (6.01)" -f $ExePath, $majorSub, $minorSub)
    }

    $dataDirOff = $optOff + $(if ($isPe32Plus) { 112 } else { 96 })
    $secOff = $optOff + $optSize
    $sections = @()
    for ($i = 0; $i -lt $numSec; $i++) {
        $s = $secOff + ($i * 40)
        $sections += [PSCustomObject]@{
            VSize   = Read-U32 $bytes ($s + 8)
            VAddr   = Read-U32 $bytes ($s + 12)
            RawSize = Read-U32 $bytes ($s + 16)
            RawPtr  = Read-U32 $bytes ($s + 20)
        }
    }

    $forbiddenFuncs = @(
        "WaitOnAddress", "WakeByAddressSingle", "WakeByAddressAll",
        "ProcessPrng", "GetSystemTimePreciseAsFileTime", "EventSetInformation",
        "RoOriginateErrorW", "RoOriginateError", "RoInitialize",
        "GetDpiForWindow", "SetProcessDpiAwarenessContext", "CreateFile2",
        "GetTempPath2W", "GetTempPath2A", "VirtualAlloc2",
        "DiscardVirtualMemory", "PrefetchVirtualMemory", "GetPackagesByPackageFamily"
    )

    $impRva = Read-U32 $bytes ($dataDirOff + 8)
    $impSize = Read-U32 $bytes ($dataDirOff + 12)
    $dlls = @()
    $violations = @()

    if ($impRva -ne 0 -and $impSize -ne 0) {
        $descOff = Convert-RvaToOffset $sections $impRva
        while ($descOff -ge 0) {
            $oft = Read-U32 $bytes $descOff
            $nameRva = Read-U32 $bytes ($descOff + 12)
            $ft = Read-U32 $bytes ($descOff + 16)
            if ($oft -eq 0 -and $nameRva -eq 0 -and $ft -eq 0) { break }
            $dllOff = Convert-RvaToOffset $sections $nameRva
            $dll = (Read-CString $bytes $dllOff).ToLowerInvariant()
            $dlls += $dll

            if ($dll -like "api-ms-win-*" -or $dll -like "ext-ms-win-*" -or
                $dll -eq "combase.dll" -or $dll -eq "bcryptprimitives.dll" -or
                $dll -eq "ucrtbase.dll" -or $dll -like "vcruntime*" -or $dll -like "msvcp*") {
                $violations += "Forbidden DLL: $dll"
            }

            $thunkRva = if ($oft -ne 0) { $oft } else { $ft }
            $tOff = Convert-RvaToOffset $sections $thunkRva
            while ($tOff -ge 0) {
                if ($isPe32Plus) {
                    $val = Read-U64 $bytes $tOff
                    if ($val -eq 0) { break }
                    if (($val -band ([uint64]1 -shl 63)) -eq 0) {
                        $hOff = Convert-RvaToOffset $sections ([uint32]$val)
                        if ($hOff -ge 0) {
                            $fn = Read-CString $bytes ($hOff + 2)
                            if ($forbiddenFuncs -contains $fn) { $violations += "Forbidden function: $dll!$fn" }
                        }
                    }
                    $tOff += 8
                } else {
                    $val = Read-U32 $bytes $tOff
                    if ($val -eq 0) { break }
                    if (($val -band ([uint32]1 -shl 31)) -eq 0) {
                        $hOff = Convert-RvaToOffset $sections $val
                        if ($hOff -ge 0) {
                            $fn = Read-CString $bytes ($hOff + 2)
                            if ($forbiddenFuncs -contains $fn) { $violations += "Forbidden function: $dll!$fn" }
                        }
                    }
                    $tOff += 4
                }
            }
            $descOff += 20
        }
    }

    if ($violations.Count -gt 0) {
        throw ("PE Win7 audit FAILED for {0}:`n  - {1}" -f $ExePath, ($violations -join "`n  - "))
    }

    $uniqueDlls = ($dlls | Sort-Object -Unique) -join ", "
    Write-Host ("  [PE OK] {0} | machine=0x{1:x4} subsystem={2} ({3}.{4:D2}) | DLLs: {5}" -f `
        (Split-Path -Leaf $ExePath), $machine, $subsystem, $majorSub, $minorSub, $uniqueDlls)
}

if (-not $SkipUiBuild) {
    Write-Host "==> Building production UI bundle (VITE_PREVIEW unset)..."
    npm --prefix ui run build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$distDir = Join-Path $repoRoot "dist"
if (-not (Test-Path -LiteralPath $distDir)) {
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null
}
$stageRoot = Join-Path $repoRoot "target\release-stage"
if (-not (Test-Path -LiteralPath $stageRoot)) {
    New-Item -ItemType Directory -Path $stageRoot -Force | Out-Null
}

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$arches = if ($Arch -eq "all") { @("x64", "x86") } else { @($Arch) }
if ($arches -contains "x86" -and -not (Get-Command nasm -ErrorAction SilentlyContinue)) {
    throw "NASM (nasm.exe) is required on PATH to build 32-bit x86 release binaries (aws-lc-sys). Install with: scoop install nasm (or winget install NASM.NASM)."
}
$producedFiles = @()

foreach ($targetArch in $arches) {
    $triple = if ($targetArch -eq "x86") { "i686-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
    $expectedMachine = if ($targetArch -eq "x86") { [uint16]0x014C } else { [uint16]0x8664 }
    $winTag = if ($targetArch -eq "x86") { "win32" } else { "win64" }

    Write-Host ""
    Write-Host "================================================================="
    Write-Host "==> Building Fluxa v$Version ($targetArch / $triple)"
    Write-Host "================================================================="

    # 1. Build target-matched fluxa-host.exe and stage it as target\host-stage\fluxa-host-<triple>.exe
    powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $scriptDir "stage-host.ps1") -Target $triple
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $hostExe = Join-Path $repoRoot "target\$triple\release\fluxa-host.exe"
    $stagedHostExe = Join-Path $repoRoot "target\host-stage\fluxa-host-$triple.exe"
    Assert-Win7CompatiblePe -ExePath $hostExe -ExpectedMachine $expectedMachine -ExpectedSubsystem 3
    Assert-Win7CompatiblePe -ExePath $stagedHostExe -ExpectedMachine $expectedMachine -ExpectedSubsystem 3

    # 2. Disable beforeBuildCommand / beforeBundleCommand (UI & sidecar already built & staged).
    #    tauri.conf.json uses bundle.externalBin ("../target/host-stage/fluxa-host") which
    #    automatically selects fluxa-host-<triple>.exe per target with zero cross-arch overlap.
    $overridePath = Join-Path $stageRoot "$targetArch-tauri-override.json"
    $overrideJson = @"
{
  "build": {
    "beforeBuildCommand": "",
    "beforeBundleCommand": ""
  }
}
"@
    [System.IO.File]::WriteAllText($overridePath, ($overrideJson -replace "`r`n", "`n") + "`n", $utf8NoBom)

    # 3. Build target-matched NSIS installer
    Write-Host "==> Running cargo tauri build --target $triple..."
    cargo tauri build --target $triple --config $overridePath
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    # 3b. Verify generated installer.nsi bundles EXACTLY ONE target-matched fluxa-host-<triple>.exe entry
    $nsiPath = Join-Path $repoRoot "target\$triple\release\nsis\$targetArch\installer.nsi"
    if (-not (Test-Path -LiteralPath $nsiPath -PathType Leaf)) {
        throw "Expected generated NSIS script not found at: $nsiPath"
    }
    $hostFileLines = @(Select-String -Path $nsiPath -Pattern 'File\s+.*oname=fluxa-host\.exe')
    if ($hostFileLines.Count -ne 1) {
        throw ("NSIS verification failed for {0}: expected exactly 1 fluxa-host.exe File entry in {1}, found {2}" -f `
            $targetArch, $nsiPath, $hostFileLines.Count)
    }
    $expectedToken = "host-stage\fluxa-host-$triple.exe"
    if ($hostFileLines[0].Line -notlike "*$expectedToken*") {
        throw ("NSIS verification failed for {0}: expected '{1}' in line: {2}" -f `
            $targetArch, $expectedToken, $hostFileLines[0].Line)
    }
    Write-Host ("  [NSIS OK] Single target-matched sidecar: {0}" -f $hostFileLines[0].Line.Trim())

    # 3c. Re-audit fluxa-host.exe in target\$triple\release after bundling to guarantee zero cross-arch overwrite
    Assert-Win7CompatiblePe -ExePath $hostExe -ExpectedMachine $expectedMachine -ExpectedSubsystem 3

    $nsisSrc = Join-Path $repoRoot "target\$triple\release\bundle\nsis\Fluxa_${Version}_${targetArch}-setup.exe"
    if (-not (Test-Path -LiteralPath $nsisSrc -PathType Leaf)) {
        throw "Expected NSIS installer not found at: $nsisSrc"
    }
    $nsisDest = Join-Path $distDir "Fluxa_${Version}_${targetArch}-setup.exe"
    Copy-Item -LiteralPath $nsisSrc -Destination $nsisDest -Force
    $producedFiles += $nsisDest

    # 4. Rebuild clean unpatched fluxa.exe (without NSIS bundle marker) for Portable ZIP & audit PE
    Write-Host "==> Rebuilding unpatched fluxa.exe ($triple) for Portable ZIP..."
    cargo build --release --target $triple -p fluxa-desktop --features custom-protocol
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $fluxaExe = Join-Path $repoRoot "target\$triple\release\fluxa.exe"
    Assert-Win7CompatiblePe -ExePath $fluxaExe -ExpectedMachine $expectedMachine -ExpectedSubsystem 2

    powershell -ExecutionPolicy Bypass -File (Join-Path $scriptDir "build-portable.ps1") -Version $Version -Arch $targetArch -SkipBuild
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $portableZip = Join-Path $distDir "Fluxa-$Version-$winTag-portable.zip"
    $producedFiles += $portableZip

    # 4b. Extract Portable ZIP into temp dir and verify both packaged executables match arch & Win7 PE rules
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $verifyDir = Join-Path $stageRoot "zip-verify-$targetArch"
    if (Test-Path -LiteralPath $verifyDir) {
        Remove-Item -LiteralPath $verifyDir -Recurse -Force
    }
    [System.IO.Compression.ZipFile]::ExtractToDirectory($portableZip, $verifyDir)
    $zipInnerDir = Join-Path $verifyDir "Fluxa-$Version-$winTag-portable"
    Assert-Win7CompatiblePe -ExePath (Join-Path $zipInnerDir "fluxa.exe") -ExpectedMachine $expectedMachine -ExpectedSubsystem 2
    Assert-Win7CompatiblePe -ExePath (Join-Path $zipInnerDir "fluxa-host.exe") -ExpectedMachine $expectedMachine -ExpectedSubsystem 3
    Remove-Item -LiteralPath $verifyDir -Recurse -Force
}

if (-not $SkipXpi) {
    Write-Host ""
    Write-Host "==> Packaging Firefox MV2 .xpi..."
    powershell -ExecutionPolicy Bypass -File (Join-Path $scriptDir "package-firefox-ext.ps1")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $producedFiles += (Join-Path $distDir "fluxa-firefox-ext-$Version.xpi")

    Write-Host ""
    Write-Host "==> Packaging Chromium MV3 extension ZIPs (Load-Unpacked & Store-Ready)..."
    powershell -ExecutionPolicy Bypass -File (Join-Path $scriptDir "package-chromium-ext.ps1")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $producedFiles += (Join-Path $distDir "fluxa-chromium-ext-$Version.zip")
    $producedFiles += (Join-Path $distDir "fluxa-chromium-store-$Version.zip")
}

# Generate LF-only UTF-8-without-BOM SHA256SUMS.txt
$hashLines = Get-FileHash -Algorithm SHA256 $producedFiles | ForEach-Object {
    "$($_.Hash.ToLowerInvariant())  $(Split-Path -Leaf $_.Path)"
}
$sumsPath = Join-Path $distDir "SHA256SUMS.txt"
[System.IO.File]::WriteAllText($sumsPath, ($hashLines -join "`n") + "`n", $utf8NoBom)

Write-Host ""
Write-Host "================================================================="
Write-Host "Release artifacts ready in dist/:"
Write-Host "================================================================="
foreach ($f in $producedFiles) {
    $item = Get-Item -LiteralPath $f
    $mib = [Math]::Round($item.Length / 1MB, 2)
    Write-Host ("  {0,-38} {1,10} bytes ({2} MiB)" -f $item.Name, $item.Length, $mib)
}
Write-Host ""
Write-Host "SHA256SUMS.txt:"
Get-Content -Raw $sumsPath
