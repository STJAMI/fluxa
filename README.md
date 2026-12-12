<div align="center">

<img src="docs/assets/logo.png" alt="Fluxa Logo" width="96" />

<h1>Fluxa</h1>

<p><strong>Fast, offline-first Windows 7 SP1 &ndash; Windows 11 download manager built with Rust, Tauri 2 &amp; React &mdash; strictly GPL-free.</strong></p>

<p>
  <a href="https://github.com/STJAMI/fluxa/releases/latest">
    <img src="https://img.shields.io/badge/Release-v1.0.0-2563EB?style=for-the-badge&logo=github" alt="Release v1.0.0" />
  </a>
  <a href="https://github.com/STJAMI/fluxa">
    <img src="https://img.shields.io/badge/Platform-Windows%207%20SP1%20%E2%80%93%2011%20(x64%20%7C%20x86)-0078D6?style=for-the-badge&logo=windows11&logoColor=white" alt="Platform Windows 7 SP1 to Windows 11 (x64 and x86)" />
  </a>
  <a href="https://github.com/STJAMI/fluxa">
    <img src="https://img.shields.io/badge/Stack-Rust%20%2B%20Tauri%202%20%2B%20React-EA580C?style=for-the-badge&logo=rust&logoColor=white" alt="Stack Rust + Tauri 2 + React" />
  </a>
  <a href="https://github.com/STJAMI/fluxa/blob/master/LICENSE">
    <img src="https://img.shields.io/badge/License-MIT%20%E2%80%94%20GPL--Free-16A34A?style=for-the-badge" alt="License MIT — GPL-Free" />
  </a>
  <a href="https://github.com/STJAMI/fluxa">
    <img src="https://img.shields.io/badge/Verified%20Tests-371%20Passing-10B981?style=for-the-badge&logo=checkmarx&logoColor=white" alt="Verified Tests 371 Passing" />
  </a>
  <a href="https://addons.mozilla.org/firefox/addon/fluxa-integration/">
    <img src="https://img.shields.io/badge/Browser%20Extension-Firefox%20MV2-FF7139?style=for-the-badge&logo=firefox&logoColor=white" alt="Browser Extension Firefox MV2 on Mozilla Add-ons" />
  </a>
</p>

<p>
  <a href="https://stjami.github.io/fluxa/">Website</a> &middot;
  <a href="#download">Download</a> &middot;
  <a href="#why-fluxa">Features</a> &middot;
  <a href="#verified-benchmarks--footprint">Benchmarks</a> &middot;
  <a href="#firefox-extension--portable-setup">Firefox Extension</a> &middot;
  <a href="#architecture">Architecture</a> &middot;
  <a href="#build-from-source--run-tests">Build from Source</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.png">
  <img alt="Fluxa Download Manager" src="docs/assets/hero-dark.png" width="100%">
</picture>

</div>

---

## Download

Grab the latest verified release binaries and `SHA256SUMS.txt` from **[GitHub Releases (v1.0.0)](https://github.com/STJAMI/fluxa/releases/latest)**:

| Package | File | Size | Notes |
|---|---|---|---|
| **Windows 7&ndash;11 x64 Installer** *(recommended)* | [`Fluxa_1.0.0_x64-setup.exe`](https://github.com/STJAMI/fluxa/releases/latest/download/Fluxa_1.0.0_x64-setup.exe) | **9.69 MiB** | Per-user NSIS installer for 64-bit Windows 7 SP1&ndash;11 (no admin required); auto-registers `fluxa-host.exe` for Firefox native messaging |
| **Windows 7&ndash;11 x86 Installer (32-bit)** | [`Fluxa_1.0.0_x86-setup.exe`](https://github.com/STJAMI/fluxa/releases/latest/download/Fluxa_1.0.0_x86-setup.exe) | **8.20 MiB** | Per-user NSIS installer for 32-bit Windows 7 SP1&ndash;10; statically linked CRT with target-matched 32-bit `fluxa-host.exe` |
| **Portable ZIP (x64)** | [`Fluxa-1.0.0-win64-portable.zip`](https://github.com/STJAMI/fluxa/releases/latest/download/Fluxa-1.0.0-win64-portable.zip) | **13.65 MiB** | Ships with `portable.flag` &amp; PS 2.0-compatible `install-firefox-host.ps1` — keeps SQLite DB, temp files, WebView2 data &amp; native host inside `.\data\` |
| **Portable ZIP (x86 / 32-bit)** | [`Fluxa-1.0.0-win32-portable.zip`](https://github.com/STJAMI/fluxa/releases/latest/download/Fluxa-1.0.0-win32-portable.zip) | **11.66 MiB** | 32-bit portable edition with `portable.flag` for Windows 7 SP1&ndash;10 x86 |
| **Firefox Extension** | [**Firefox Add-ons (AMO)**](https://addons.mozilla.org/firefox/addon/fluxa-integration/) &middot; [`fluxa-firefox-ext-1.0.0.xpi`](https://github.com/STJAMI/fluxa/releases/latest/download/fluxa-firefox-ext-1.0.0.xpi) | **42 KiB** | Official signed MV2 WebExtension on Mozilla Add-ons (Firefox 115 ESR on Win7/8.1 &amp; current Firefox on Win10/11) with auto-capture, Alt-key bypass &amp; media sniffer |

> [!NOTE]
> **Windows 7 SP1 &amp; Windows 8.1 Requirements**
> - **WebView2 Runtime**: Install **Microsoft Edge WebView2 Runtime `v109.0.1518.140`** matching your architecture (`x64` or `x86` &mdash; [Microsoft Update Catalog](https://www.catalog.update.microsoft.com/Search.aspx?q=109.0.1518.140)). On Windows 10/11, the NSIS installer automatically downloads WebView2 over HTTPS if missing.
> - **Zero VC++ Redistributable / UCRT needed**: Both `fluxa.exe` and `fluxa-host.exe` link the C runtime statically (`+crt-static`), target PE subsystem `6.01`, and include a lightweight MIT Win7 compatibility thunk — zero `api-ms-win-crt-*`, `combase.dll`, or Win8+ API imports.
> - **Browser Integration**: Compatible with **Firefox 115 ESR** (Windows 7/8.1) and current Firefox releases; the portable `install-firefox-host.ps1` helper runs on **PowerShell 2.0+**.

---

## Why Fluxa?

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>High-Speed Segmented Engine</h3>
      <p>Dynamic multi-connection HTTP/HTTPS range splitting with work stealing, ETag-validated pause/resume crash recovery, per-item &amp; global token-bucket speed limiters, system/HTTP/HTTPS/SOCKS5 proxy support, automatic exponential-backoff retries, and Windows Mark-of-the-Web (MOTW) tagging.</p>
    </td>
    <td width="50%" valign="top">
      <h3>Media, Streams &amp; Torrents</h3>
      <p>Native <strong>HLS (<code>.m3u8</code>)</strong> and <strong>DASH (<code>.mpd</code>)</strong> stream downloaders, <code>yt-dlp</code> + <code>ffmpeg</code> sidecar integration with interactive format/quality selection, native RFC 959 FTP downloads, and Apache-2.0 <code>librqbit</code> BitTorrent &amp; magnet support.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>Power-User Automation</h3>
      <p>Multi-queue parallel limits with drag-and-drop ordering, local-time scheduling windows with cancellable finish countdowns, rename templates, non-blocking MD5/SHA-1/SHA-256/SHA-512 checksum verifier, Site Grabber (with <code>robots.txt</code> &amp; SSRF protection), batch URL patterns (<code>[01-50]</code>, <code>[a-z]</code>), and SQLite-backed download statistics.</p>
    </td>
    <td width="50%" valign="top">
      <h3>Security &amp; Privacy First</h3>
      <p>Windows DPAPI (<code>CryptProtectData</code>) credential &amp; cookie encryption, owner-only Named Pipe DACL for <code>fluxa-host.exe</code>, public-suffix-aware SameSite cookie isolation, zero telemetry, zero ads, and 100% GPL/LGPL/AGPL-free dependencies.</p>
    </td>
  </tr>
</table>

---

## Screenshots

<table>
  <tr>
    <td width="58%" valign="top" align="center">
      <img src="docs/assets/hero-light.png" alt="Fluxa Light Theme Main Window" width="100%" />
      <br />
      <sub><strong>Adaptive Light &amp; Dark Themes</strong> — Virtualized 60 FPS download list, live segment progress bars, queues, and category sidebar</sub>
    </td>
    <td width="42%" valign="top" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/detail-drawer-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/assets/detail-drawer-light.png">
        <img src="docs/assets/detail-drawer-dark.png" alt="Fluxa 5-Tab Detail Drawer" width="100%" />
      </picture>
      <br />
      <sub><strong>5-Tab Detail Drawer</strong> — Overview, live per-segment map, HTTP headers, cryptographic checksum verifier, and notes/tags</sub>
    </td>
  </tr>
</table>

---

## Verified Benchmarks & Footprint

All measurements below are reproducible offline on Windows 11 x64 using the scripts and test suites in this repository.

### Multi-Segment Throughput
Measured via `scripts/benchmark-throughput.ps1` against the local deterministic test server (`16 MiB` payload, `2 MiB/s` per-connection throttle):

| Mode | Elapsed | Effective Throughput | Speedup | Integrity |
|---|---:|---:|---:|---|
| Single-stream | `7.99 s` | `2.00 MiB/s` | `1.00x` | SHA-256 verified |
| **Fluxa (8 segments)** | **`1.09 s`** | **`14.74 MiB/s`** | **`7.36x`** | **SHA-256 verified** |

### 60 FPS Virtualized UI & Release Footprint

| Metric | Verified Result | Budget / Notes |
|---|---|---|
| Virtualized Scroll Frame Time (median-of-p95) | **`16.8 ms`** | Budget `<= 20 ms` (5-pass Playwright benchmark, 20 active downloads, 4-segment canvases + 8 Hz live diffs) |
| Worst-Pass p95 / Dropped Frames | **`16.8 ms` / `0` dropped** | Zero dropped frames across all 5 passes |
| NSIS Installer Size | **`9.69 MiB` (`x64`) / `8.20 MiB` (`x86`)** | Native Tauri 2 + system WebView2, statically linked CRT, no bundled Chromium |
| Production UI Main Bundle | **`211.84 kB`** (`53.02 kB` gzip) | Chromium 109 / Edge 109 compatible build with split vendor chunks (`vendor-react`, `vendor-motion`, `vendor-icons`) |
| Automated Test Suite | **`371` passing** | `192` Rust (verified on both `x64` &amp; `x86`) + `164` Vitest + `15` Playwright, `0` Clippy warnings (`-D warnings`) |

---

## How Fluxa Compares

| Capability | Fluxa | Typical Electron / Web-Wrapper DMs | Typical Legacy / GPL Desktop DMs |
|---|---|---|---|
| **Engine & UI Stack** | Rust + Tauri 2 + React (native WebView2, Windows 7 SP1&ndash;11 `x64`/`x86`) | Node.js / Electron + bundled Chromium (often Win10+ only) | Closed-source Win32 or Java/Qt |
| **Installer Footprint** | **`9.69 MiB` (`x64`) / `8.20 MiB` (`x86`)** | 70–150+ MiB | 10–60 MiB |
| **Offline & Zero Telemetry** | 100% offline-first, zero telemetry, zero ads | Often ships analytics or auto-updaters | Varies; many require paid licenses or show nag screens |
| **License / GPL-Free** | MIT License — strictly GPL/LGPL/AGPL-free (permissive MIT/Apache-2.0 deps) | Often GPLv3 / AGPLv3 | Often proprietary or GPLv2/v3 |
| **HLS/DASH + `yt-dlp` + Torrents** | Native HLS/DASH, `yt-dlp`/`ffmpeg` sidecars &amp; Apache-2.0 `librqbit` | Usually relies on `aria2` (GPLv2) or partial support | Often HTTP-only or missing BitTorrent / adaptive streams |
| **True Portable Mode** | `portable.flag` isolates SQLite, temp, WebView2 &amp; native host in `.\data\` | Often leaks AppData/Electron cache | Often writes to Registry / `%APPDATA%` |
| **Firefox Native Messaging** | Built-in `fluxa-host.exe` over owner-only Named Pipe DACL + PSL SameSite cookies | Often uses localhost HTTP ports exposed to all local processes | Varies; often requires separate paid/proprietary extensions |

---

## Architecture

```mermaid
flowchart LR
    EXT["Firefox MV2 Extension<br/>(Auto-Capture &amp; Media Sniffer)"] -->|"Native Messaging (stdio)"| HOST["fluxa-host.exe<br/>(Owner-only Named Pipe)"]
    HOST -->|"\\.\pipe\fluxa-core-ipc"| CORE["fluxa-core<br/>(SQLite WAL + DPAPI + Queues)"]
    UI["Tauri 2 + React UI<br/>(Virtualized 60 FPS List)"] <-->|"CoreCommand / CoreEvent"| CORE
    CORE --> ENG["fluxa-engine<br/>(Segmented HTTP/HTTPS &amp; FTP)"]
    CORE --> MED["fluxa-media<br/>(HLS/DASH + yt-dlp / ffmpeg)"]
    CORE --> TOR["fluxa-torrent<br/>(librqbit BitTorrent &amp; Magnet)"]
```

---

## Guides & Reference

<details id="firefox-extension--portable-setup">
<summary><strong>Firefox Extension &amp; Portable Setup</strong></summary>

<br />

### Windows Installer (NSIS)
Run `Fluxa_1.0.0_x64-setup.exe` (64-bit) or `Fluxa_1.0.0_x86-setup.exe` (32-bit). It installs `fluxa.exe` and the matching `fluxa-host.exe` per-user (no admin prompt), writes the UTF-8-without-BOM native messaging manifest to `%APPDATA%\Fluxa\native-messaging\com.fluxa.host.json`, registers `HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host`, checks for WebView2 Runtime (auto-downloading via built-in `curl.exe` on Windows 10/11 or guiding Windows 7/8.1 users to WebView2 `v109.0.1518.140`), and on interactive fresh installs offers a 1-click prompt to install the official add-on from Mozilla Add-ons when Firefox is detected. Uninstalling removes host and protocol registrations cleanly.

### Portable Mode (`portable.flag`)
Extract `Fluxa-1.0.0-win64-portable.zip` (or `win32` for 32-bit Windows) anywhere (including a USB drive) and launch `fluxa.exe`. Because `portable.flag` sits beside `fluxa.exe`, Fluxa stores `fluxa.db`, `logs/`, `temp/`, `torrents/`, `cookies-tmp/`, and WebView2 data under `.\data\`.

To register the Firefox native messaging host for a portable copy (compatible with **PowerShell 2.0+** on Windows 7 SP1 through Windows 11; writes `.\data\native-messaging\com.fluxa.host.json` when `portable.flag` is present):

```powershell
powershell -ExecutionPolicy Bypass -File .\install-firefox-host.ps1
```

### Loading the Firefox MV2 Extension
- **Recommended (Mozilla Add-ons / AMO):** Install the official signed extension in one click from [**Firefox Add-ons (`fluxa-integration`)**](https://addons.mozilla.org/firefox/addon/fluxa-integration/), via the interactive Windows installer prompt, or from **Settings &rarr; Browser Integration &rarr; Install Firefox Extension (AMO)**. Supports **Firefox 115 ESR** on Windows 7/8.1 as well as current Firefox releases.
- **Direct Release Archive / Temporary Testing:** Download [`fluxa-firefox-ext-1.0.0.xpi`](https://github.com/STJAMI/fluxa/releases/latest/download/fluxa-firefox-ext-1.0.0.xpi) or open `about:debugging#/runtime/this-firefox` &rarr; **Load Temporary Add-on…** &rarr; select `extension/firefox/manifest.json`.

</details>

<details id="build-from-source--run-tests">
<summary><strong>Build from Source &amp; Run Tests</strong></summary>

<br />

### Prerequisites
- Build host: Windows 10/11 (x64) with MSVC Build Tools
- Rust (stable MSVC toolchain) &amp; Cargo (`rustup target add i686-pc-windows-msvc` for 32-bit `x86` builds)
- NASM (`scoop install nasm` or `winget install NASM.NASM` — required by `aws-lc-sys` for 32-bit `x86` release builds)
- Node.js 20+ &amp; npm
- Tauri CLI: `cargo install tauri-cli --version "^2.0.0"`

### Commands

```powershell
# Run desktop app in development mode
cargo tauri dev

# Frontend typecheck, unit tests & production build (required before Rust workspace tests)
Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue
npm --prefix ui run typecheck
npm --prefix ui test
npm --prefix ui run build

# Stage target-matched fluxa-host sidecar (required once per target before cargo test/build)
powershell -ExecutionPolicy Bypass -File scripts/stage-host.ps1
powershell -ExecutionPolicy Bypass -File scripts/stage-host.ps1 -Target i686-pc-windows-msvc

# Rust lint & full workspace test suite (both x64 and x86)
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo clippy --workspace --target i686-pc-windows-msvc -- -D warnings
cargo test --workspace --target i686-pc-windows-msvc

# Playwright E2E, axe-core accessibility & 60 FPS scroll benchmark
$env:VITE_PREVIEW = "true"
npm --prefix ui run build
npm --prefix ui run test:e2e
Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue
npm --prefix ui run build

# Local 16 MiB multi-segment throughput benchmark
powershell -ExecutionPolicy Bypass -File scripts/benchmark-throughput.ps1

# Build & PE-verify all release artifacts (x64 & x86 NSIS installers, Portable ZIPs, Firefox .xpi & SHA256SUMS.txt)
powershell -ExecutionPolicy Bypass -File scripts/build-release.ps1 -Arch all
```

</details>

<details id="workspace-structure">
<summary><strong>Workspace Structure</strong></summary>

<br />

| Component | Path | Responsibility |
|---|---|---|
| Shared Types &amp; Protocol | `crates/fluxa-common` | IPC `CoreCommand` / `CoreEvent` schema, models, brand constants, MIT Win7 linker thunk &amp; PE import verifier |
| Transfer Engine | `crates/fluxa-engine` | Segmented HTTP/HTTPS downloader, FTP, token-bucket limiter, checksums, MOTW |
| Media Sidecars &amp; Streams | `crates/fluxa-media` | `yt-dlp` / `ffmpeg` probing &amp; Job-Object supervision, native HLS &amp; DASH downloaders |
| BitTorrent Engine | `crates/fluxa-torrent` | Apache-2.0 `librqbit` session management, magnet &amp; `.torrent` ingestion |
| Core Orchestrator | `crates/fluxa-core` | SQLite WAL DB, DPAPI encryption, queues, scheduler, Site Grabber, Named Pipe server |
| Native Messaging Host | `crates/fluxa-host` | Firefox stdio &harr; owner-only Windows Named Pipe bridge (`fluxa-host.exe`) |
| Local Test Harness | `crates/fluxa-testserver` | Deterministic offline HTTP/range/HLS/flaky/throttled test server |
| Tauri 2 Desktop Shell | `src-tauri` | Native Windows shell, Mica vibrancy, system tray, native folder picker, NSIS hooks |
| React / TypeScript UI | `ui/` | Virtualized 60 FPS list (`@tanstack/react-virtual`), Zustand store, Tailwind themes |
| Firefox Extension | `extension/firefox` | Manifest V2 WebExtension (zero bundler, zero ES module syntax, zero BOM) |

</details>

---

## License

Fluxa is released under the **MIT License**. All workspace crates and bundled dependencies are strictly GPL/LGPL/AGPL-free (MIT / Apache-2.0 / BSD / ISC / MPL-2.0).
