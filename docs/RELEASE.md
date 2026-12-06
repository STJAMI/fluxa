# Fluxa Release Checklist & Packaging Guide

This document describes the reproducible end-to-end release build, verification, and distribution workflow for **Fluxa Download Manager** on Windows x64.

---

## 1. Pre-Release Verification Suite

Run every check from the repository root (`C:\dev\fluxa`) with a clean working tree:

```powershell
# 1. Frontend typecheck, unit tests & production bundle (required before Rust workspace tests)
Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue
npm --prefix ui run typecheck
npm --prefix ui test
npm --prefix ui run build

# 2. Rust static analysis (zero warnings) & full workspace tests (offline, deterministic)
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 3. TypeScript contract generation parity check
npm --prefix ui run generate-types
git diff --ignore-cr-at-eol -- ui/src/lib/types.gen.ts

# 4. Playwright E2E, axe-core accessibility, visual snapshots & 60 FPS scroll benchmark
$env:VITE_PREVIEW = "true"
npm --prefix ui run build
npm --prefix ui run test:e2e
Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue
npm --prefix ui run build

# 5. Multi-segment throughput benchmark (16 MiB @ 2 MiB/s per connection)
powershell -ExecutionPolicy Bypass -File scripts/benchmark-throughput.ps1
```

---

## 2. Building Release Artifacts

Ensure `VITE_PREVIEW` is **unset** before building any production artifact so `window.__fluxaCoreClient` is completely absent from the production JS bundle.

### A. Windows x64 NSIS Installer (`Fluxa_<version>_x64-setup.exe`)
```powershell
cargo tauri build
```
- `tauri.conf.json` automatically builds `ui/dist` (`beforeBuildCommand`), builds `target/release/fluxa-host.exe` (`beforeBundleCommand`), bundles `fluxa-host.exe` beside `fluxa.exe`, and compiles `src-tauri/nsis/hooks.nsh` into the NSIS installer.
- Output: `target/release/bundle/nsis/Fluxa_1.0.0_x64-setup.exe`.

### B. Windows x64 Portable ZIP (`dist/Fluxa-<version>-win64-portable.zip`)
```powershell
powershell -ExecutionPolicy Bypass -File scripts/build-portable.ps1
```
- Stages `fluxa.exe`, `fluxa-host.exe`, `portable.flag`, `install-firefox-host.ps1`, and `README-PORTABLE.txt`.
- Output: `dist/Fluxa-1.0.0-win64-portable.zip` (printed with byte size and SHA-256).

### C. Firefox MV2 WebExtension (`dist/fluxa-firefox-ext-<version>.xpi`)
```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-firefox-ext.ps1
```
- Validates zero UTF-8 BOM in `extension/firefox/manifest.json`, zero `export`/`import` statements, and zero unsafe DOM HTML sinks across `extension/firefox/**/*.js`.
- Builds a forward-slash (`/`) ZIP archive with `manifest.json` at the root.
- Output: `dist/fluxa-firefox-ext-1.0.0.xpi` (printed with entry list and SHA-256).

---

## 3. Smoke Test & SHA-256 Checksums

Verify the release binary launches cleanly in background mode and stays alive for 10 seconds:

```powershell
$p = Start-Process -FilePath "target\release\fluxa.exe" -ArgumentList "--background" -PassThru
Start-Sleep -Seconds 10
if ($p.HasExited) { throw "fluxa.exe exited prematurely with code $($p.ExitCode)" }
Stop-Process -Id $p.Id -Force
```

Generate an LF-only UTF-8 (without BOM) `SHA256SUMS.txt` manifest for GitHub Releases:

```powershell
$lines = Get-FileHash -Algorithm SHA256 `
  "target\release\bundle\nsis\Fluxa_1.0.0_x64-setup.exe", `
  "dist\Fluxa-1.0.0-win64-portable.zip", `
  "dist\fluxa-firefox-ext-1.0.0.xpi" |
  ForEach-Object { "$($_.Hash.ToLowerInvariant())  $(Split-Path -Leaf $_.Path)" }
[System.IO.File]::WriteAllText(
  (Join-Path (Get-Location) "dist\SHA256SUMS.txt"),
  ($lines -join "`n") + "`n",
  (New-Object System.Text.UTF8Encoding($false))
)
```

---

## 4. Firefox Extension Signing (AMO)

Standard Firefox release builds require `.xpi` packages to be signed by Mozilla Add-ons (AMO):

1. Create or log into a developer account at <https://addons.mozilla.org/developers/>.
2. Choose **Submit a New Add-on**:
   - Select **On this site** for public listing, or **On your own** for self-distributed (unlisted) signed `.xpi` releases.
3. Upload `dist/fluxa-firefox-ext-1.0.0.xpi` (Gecko ID: `fluxa-extension@fluxa.app`, `strict_min_version: 109.0`).
4. Because `extension/firefox/` contains no minified or bundled JavaScript, no separate source-code archive is required for AMO review.
5. Download the signed `.xpi` from AMO and attach it alongside `Fluxa_1.0.0_x64-setup.exe`, `Fluxa-1.0.0-win64-portable.zip`, and `SHA256SUMS.txt` on the GitHub Release.
