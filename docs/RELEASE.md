# Fluxa Release Checklist & Packaging Guide

This document describes the reproducible end-to-end release build, Windows 7 SP1&ndash;Windows 11 (`x64` &amp; `x86`) verification, and distribution workflow for **Fluxa Download Manager**.

### Host Build Prerequisites
- Windows 10/11 x64 with Visual Studio / MSVC Build Tools
- Rust stable toolchain with both targets installed:
  - `rustup target add x86_64-pc-windows-msvc`
  - `rustup target add i686-pc-windows-msvc`
- **NASM** on `PATH` (`scoop install nasm` or `winget install NASM.NASM`) — required by `aws-lc-sys` for 32-bit `i686` release builds
- Node.js 20+, npm, and Tauri CLI (`cargo install tauri-cli --version "^2.0.0"`)

---

## 1. Pre-Release Verification Suite

Run every check from the repository root (`C:\dev\fluxa`) with a clean working tree:

```powershell
# 1. Frontend typecheck, unit tests & production bundle (Chromium 109 / Edge 109 target; required before Rust workspace tests)
Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue
npm --prefix ui run typecheck
npm --prefix ui test
npm --prefix ui run build

# 2. Stage target-matched fluxa-host sidecars (required once per target before cargo clippy/test)
powershell -ExecutionPolicy Bypass -File scripts/stage-host.ps1 -Target x86_64-pc-windows-msvc
powershell -ExecutionPolicy Bypass -File scripts/stage-host.ps1 -Target i686-pc-windows-msvc

# 3. Rust static analysis (zero warnings) & full workspace tests on BOTH x64 and x86 (includes Win7 PE import & thunk tests)
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo clippy --workspace --target i686-pc-windows-msvc -- -D warnings
cargo test --workspace --target i686-pc-windows-msvc

# 4. TypeScript contract generation parity check
npm --prefix ui run generate-types
git diff --ignore-cr-at-eol -- ui/src/lib/types.gen.ts

# 5. Playwright E2E, axe-core accessibility, visual snapshots & 60 FPS scroll benchmark
$env:VITE_PREVIEW = "true"
npm --prefix ui run build
npm --prefix ui run test:e2e
Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue
npm --prefix ui run build

# 6. Multi-segment throughput benchmark (16 MiB @ 2 MiB/s per connection)
powershell -ExecutionPolicy Bypass -File scripts/benchmark-throughput.ps1
```

---

## 2. Building All Release Artifacts (`x64` &amp; `x86`)

Ensure `VITE_PREVIEW` is **unset** before building any production artifact so `window.__fluxaCoreClient` is completely absent from the production JS bundle.

### Recommended One-Command Release Pipeline
```powershell
powershell -ExecutionPolicy Bypass -File scripts/build-release.ps1 -Arch all
```

`scripts/build-release.ps1` automatically:
1. Builds the production UI bundle (`ui/dist`) with `VITE_PREVIEW` cleared.
2. For each target (`x86_64-pc-windows-msvc` and `i686-pc-windows-msvc`):
   - Runs `scripts/stage-host.ps1 -Target <triple>` to build `fluxa-host.exe` and stage it at `target/host-stage/fluxa-host-<triple>.exe` (consumed via Tauri `bundle.externalBin` so architectures never cross-contaminate).
   - Runs `cargo tauri build --target <triple>` and asserts the generated `installer.nsi` embeds exactly one target-matched `fluxa-host-<triple>.exe` entry.
   - Rebuilds unpatched `fluxa.exe` (without the NSIS bundle marker) and calls `scripts/build-portable.ps1 -Arch <x64|x86> -SkipBuild`.
   - Audits **every** `fluxa.exe` and `fluxa-host.exe` (including binaries extracted back out of each Portable ZIP) for exact PE machine type (`0x8664` / `0x014c`), subsystem (`2` GUI / `3` Console), PE subsystem version **`<= 6.01`** (Windows 7), zero `api-ms-win-*` / `ucrtbase` / `vcruntime` dynamic CRT imports, and zero Win8+ API imports (`WaitOnAddress`, `ProcessPrng`, `combase.dll`, etc.).
3. Packages `dist/fluxa-firefox-ext-<version>.xpi` via `scripts/package-firefox-ext.ps1` AND both Chromium MV3 ZIPs (`dist/fluxa-chromium-ext-<version>.zip` for Load Unpacked + `dist/fluxa-chromium-store-<version>.zip` for Chrome Web Store / Edge Add-ons / Opera Add-ons) via `scripts/package-chromium-ext.ps1`.
4. Generates LF-only UTF-8-without-BOM `dist/SHA256SUMS.txt` covering all 7 release artifacts:
   - `dist/Fluxa_<version>_x64-setup.exe`
   - `dist/Fluxa-<version>-win64-portable.zip`
   - `dist/Fluxa_<version>_x86-setup.exe`
   - `dist/Fluxa-<version>-win32-portable.zip`
   - `dist/fluxa-firefox-ext-<version>.xpi`
   - `dist/fluxa-chromium-ext-<version>.zip`
   - `dist/fluxa-chromium-store-<version>.zip`

### Individual Artifact Commands
- Single architecture release: `powershell -ExecutionPolicy Bypass -File scripts/build-release.ps1 -Arch x64` (or `-Arch x86`)
- Portable ZIP only: `powershell -ExecutionPolicy Bypass -File scripts/build-portable.ps1 -Arch all`
- Firefox MV2 `.xpi` only: `powershell -ExecutionPolicy Bypass -File scripts/package-firefox-ext.ps1`
- Chromium MV3 `.zip`s only: `powershell -ExecutionPolicy Bypass -File scripts/package-chromium-ext.ps1`

---

## 3. Smoke Test &amp; Windows 7 Verification

Verify the release binary launches cleanly in background mode and stays alive for 10 seconds:

```powershell
$p = Start-Process -FilePath "target\x86_64-pc-windows-msvc\release\fluxa.exe" -ArgumentList "--background" -PassThru
Start-Sleep -Seconds 10
if ($p.HasExited) { throw "fluxa.exe exited prematurely with code $($p.ExitCode)" }
Stop-Process -Id $p.Id -Force
```

For manual Windows 7 SP1 (`x64` / `x86`) VM verification:
1. Test on a clean Windows 7 SP1 VM **without** VC++ Redistributable or KB2999226 UCRT installed.
2. Verify running the NSIS installer or `fluxa.exe` without WebView2 displays the OS/arch-aware WebView2 `v109.0.1518.140` guidance dialog without crashing.
3. Install Microsoft Edge WebView2 Runtime `v109.0.1518.140` (`x64` or `x86`) and verify full UI rendering (no missing CSS colors), segmented HTTPS download, pause/resume, DPAPI credential persistence, and Firefox 115 ESR native messaging via `install-firefox-host.ps1` (PowerShell 2.0).

---

## 4. Browser Extension Store Submissions (AMO, Chrome Web Store, Edge Add-ons &amp; Opera Add-ons)

1. **Firefox / Mozilla Add-ons (AMO)**: Upload `dist/fluxa-firefox-ext-1.2.0.xpi` (Gecko ID: `fluxa-extension@fluxa.app`, `strict_min_version: 109.0`, raw unminified source — select **No** for source-code submission).
2. **Chrome Web Store / Microsoft Edge Add-ons / Opera Add-ons**: Upload `dist/fluxa-chromium-store-1.2.0.zip` (Manifest V3, `minimum_chrome_version: 109`, unpacked `"key"` stripped, raw unminified source). Once assigned a store Extension ID, add it under **Settings &rarr; Browser Integration &rarr; Additional Store / Custom Chromium Extension IDs** (or pass `--chromium-id <id>` to `fluxa-host.exe --register-native-host`).
3. Attach all 7 verified artifacts and `SHA256SUMS.txt` to the GitHub Release.
