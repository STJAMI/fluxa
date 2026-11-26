# Fluxa Download Manager

**Fluxa** is a fast, offline-first, zero-telemetry Windows 11 desktop download manager built with **Tauri 2**, **Rust**, **React + TypeScript + Zustand**, and **Tailwind CSS**. It is 100% **GPL-free** (MIT-licensed workspace and permissive dependencies).

---

## Features

- **Multi-Segment HTTP/HTTPS Engine:** Dynamic IDM-style segmentation with work stealing, `If-Range` ETag/Last-Modified validation, pause/resume crash recovery, exponential backoff retries, hierarchical speed limiting, proxy support (system/HTTP/HTTPS/SOCKS5), and Windows Mark-of-the-Web (MOTW) tagging.
- **Queues & Local-Time Scheduler:** Multiple download queues with configurable per-queue parallel limits, drag-and-drop queue assignment, local-time start/stop schedules, and post-queue actions with a cancellable countdown dialog.
- **Firefox MV2 WebExtension + Native Named Pipe Bridge:** Auto-capture downloadable links, Alt-key bypass, media sniffer, and `fluxa-host.exe` bridging over an owner-only Windows Named Pipe (`\\.\pipe\fluxa-core-ipc`).
- **Video & Adaptive Stream Support:** `yt-dlp` & `ffmpeg` sidecar integration with interactive format/quality picker, plus native **HLS (`.m3u8`)** and **DASH (`.mpd`)** downloaders with live speed & ETA.
- **BitTorrent & Magnet Links:** Built-in `librqbit` engine with `.torrent` drag-and-drop, magnet URI handling, isolated subfolder storage, and pause/resume progress preservation.
- **RFC 959 FTP / FTPS:** Native FTP download and resume support with live speed & ETA.
- **Site Grabber & Batch / Pattern Import:** Crawl web pages up to 3 levels deep (respecting `robots.txt` and extension presets), expand numeric (`[01-50]`) and letter (`[a-z]`) URL patterns, and import `.ef2`, `.json`, or `.txt` URL lists.
- **Cryptographic Checksum Verification:** Non-blocking MD5, SHA-1, SHA-256, and SHA-512 verification directly in the Detail Drawer with persisted match/mismatch status.
- **Download Statistics Dashboard:** Lifetime downloaded volume, completed file count, today's traffic, active/peak speed, 7-day bar chart, and category breakdown backed by SQLite.
- **Portable Mode & DPAPI Security:** Place an empty `portable.flag` beside `fluxa.exe` to keep all runtime data (`fluxa.db`, `logs/`, `temp/`, `torrents/`, `cookies-tmp/`) inside `.\data\`. Stored cookies and credentials are encrypted with Windows DPAPI (`CryptProtectData`).

---

## Architecture

| Component | Path | Responsibility |
|---|---|---|
| Shared Types & Protocol | `crates/fluxa-common` | IPC `CoreCommand` / `CoreEvent` schema, models, brand constants, validation |
| Transfer Engine | `crates/fluxa-engine` | Segmented HTTP/HTTPS downloader, FTP, token-bucket limiter, checksums, MOTW |
| Media Sidecars & Streams | `crates/fluxa-media` | `yt-dlp`/`ffmpeg` probing & supervision, HLS/DASH segment downloaders |
| BitTorrent Engine | `crates/fluxa-torrent` | `librqbit` session management, magnet & `.torrent` byte ingestion |
| Core Orchestrator | `crates/fluxa-core` | SQLite WAL DB, DPAPI encryption, queues, scheduler, site grabber, IPC pipe |
| Native Messaging Host | `crates/fluxa-host` | Firefox stdio <-> Windows Named Pipe bridge (`fluxa-host.exe`) |
| Local Test Harness | `crates/fluxa-testserver` | Deterministic offline HTTP/range/HLS/flaky/throttled test server |
| Tauri 2 Desktop Shell | `src-tauri` | Native Windows shell, Mica vibrancy, system tray, native folder picker, NSIS hooks |
| React / TypeScript UI | `ui/` | Virtualized 60 FPS list (`@tanstack/react-virtual`), Zustand store, Tailwind themes |
| Firefox Extension | `extension/firefox` | Manifest V2 WebExtension (zero bundler, zero ES module syntax, zero BOM) |

---

## Installation

### Option 1: Windows Installer (NSIS)
Run `Fluxa_1.0.0_x64-setup.exe` (per-user install, no administrator privileges required). The installer:
- Installs `fluxa.exe` and `fluxa-host.exe` side-by-side.
- Automatically writes the UTF-8-without-BOM Firefox native messaging manifest (`%APPDATA%\Fluxa\native-messaging\com.fluxa.host.json`) and registers `HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host`.
- Cleanly removes the registry key and manifest on uninstall.

### Option 2: Portable ZIP
Extract `Fluxa-1.0.0-win64-portable.zip` anywhere (including a USB drive) and run `fluxa.exe`. Because `portable.flag` sits next to `fluxa.exe`, all runtime files stay inside `.\data\`. To optionally enable Firefox integration for the portable copy, run:

```powershell
powershell -ExecutionPolicy Bypass -File .\install-firefox-host.ps1
```

### Loading the Firefox Extension
- **Temporary testing in Firefox:** Open `about:debugging#/runtime/this-firefox` → **Load Temporary Add-on…** → select `extension/firefox/manifest.json` (or the packaged `dist/fluxa-firefox-ext-1.0.0.xpi`).
- **Permanent installation:** Package with `scripts/package-firefox-ext.ps1` and sign via Mozilla Add-ons (AMO) as an unlisted or listed add-on (see `docs/RELEASE.md`).

---

## Development, Testing & Packaging

### Prerequisites
- Windows 10/11 (x64)
- Rust (stable MSVC toolchain) & Cargo
- Node.js 20+ & npm
- Tauri CLI: `cargo install tauri-cli --version "^2.0.0"`

### Common Commands

```powershell
# Run desktop app in development mode
cargo tauri dev

# Lint & test Rust workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --exclude fluxa-desktop

# Frontend unit tests & production build
npm --prefix ui test
npm --prefix ui run build

# Playwright E2E, axe-core accessibility & 60 FPS scroll benchmark
$env:VITE_PREVIEW = "true"
npm --prefix ui run test:e2e

# Local 16 MiB multi-segment throughput benchmark
powershell -ExecutionPolicy Bypass -File scripts/benchmark-throughput.ps1

# Release artifacts (NSIS installer, Portable ZIP, Firefox .xpi)
cargo tauri build
powershell -ExecutionPolicy Bypass -File scripts/build-portable.ps1
powershell -ExecutionPolicy Bypass -File scripts/package-firefox-ext.ps1
```

---

## License

Fluxa is released under the **MIT License**. All workspace crates and bundled dependencies are strictly GPL-free (MIT / Apache-2.0 / BSD / ISC / MPL-2.0).
