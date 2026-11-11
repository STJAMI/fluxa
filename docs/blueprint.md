# Fluxa Download Manager: Complete Blueprint

A modern, no-registration, fully offline download manager for Windows 11. Built to be faster to use and better looking than IDM, with every feature of IDM plus the best ideas from FDM, JDownloader, Motrix and AB Download Manager. Written to be handed to Claude Code phase by phase.

## 1. Vision and principles
- **No accounts, no nags, no ads, no telemetry.** Nothing in the app ever asks for a key, an email, or a payment. The only network traffic is downloads the user starts plus one optional weekly GitHub release check.
- **Speed is the product.** IDM-style dynamic segmentation, resume that actually works, and a UI that never stutters while 50 downloads run.
- **Beautiful by default.** Windows 11 Mica/acrylic glass, dark and light themes, smooth motion, zero clutter.
- **Browser integration that works.** The top complaint about existing tools on Firefox is that the video download button fails to show or that HLS/regular video is not captured. Making Firefox capture rock solid is the main differentiator.
- **Local-first and portable-friendly.** All data lives in one folder; the user owns it.
- **Working name:** Fluxa. Keep the name in a single constants file so renaming is trivial.

## 2. Tech stack (decisions)
| Layer | Choice | Why |
|---|---|---|
| App shell | Tauri 2 (WebView2 on Windows 11) | Small installer (~10 MB), low RAM, native Mica/acrylic via `window-vibrancy`, tray, single-instance, deep links |
| Engine | Rust (`tokio`, `hyper`/`reqwest`, `rustls`) | Fast, safe, true control over sockets, segments, and disk writes |
| UI | React + TypeScript + Tailwind + Framer Motion, Zustand for state, TanStack Virtual for long lists | Virtualized list handles thousands of rows |
| Database | SQLite (`rusqlite`) in WAL mode | Downloads, segments, history, settings, schedules |
| Torrents/magnets | `librqbit` / embedded Rust engine | In-process, no external client |
| Video sites | `yt-dlp` sidecar binary + `ffmpeg` sidecar | Covers YouTube and thousands of sites; user can update `yt-dlp` inside the app |
| HLS/DASH | Own segment downloader + `ffmpeg` mux | Needed for browser-sniffed streams |
| FTP/FTPS/SFTP | Rust crates (`suppaftp`, `russh-sftp`) | Native, no extra binaries |
| Browser bridge | Firefox WebExtension + Native Messaging | Secure, no open local port |
| Installer | Tauri bundler (NSIS) plus a portable zip | Per-user install, no admin needed |

## 3. Architecture
- The core runs as one process with the UI window as a view. Closing the window sends it to the tray; downloads continue.
- The UI never touches sockets or files. It sends commands (`add_download`, `pause`, `set_limit`) and subscribes to events (`progress`, `status_changed`).
- Progress events are batched at 4 to 10 Hz and sent as compact diffs, not per chunk, to keep the UI smooth.
- `fluxa-host` is built as a small separate binary so Firefox can launch it without starting the whole UI. It forwards messages to the core over a named pipe and starts the core if it is not running.

## 4. Download engine (the IDM-style part)
- **4.1 Probing a URL:** Send `HEAD`; if refused, send `GET` with `Range: bytes=0-0`. Read final URL after redirects, `Content-Length`, `Accept-Ranges`, `Content-Disposition` (RFC 6266 filename), `Content-Type`, `ETag`, `Last-Modified`. Decide mode: `Segmented`, `Single`, or `Chunked`.
- **4.2 Dynamic segmentation:** Start with `N` connections (default 8, up to 32). Preallocate output file (`set_len`) and write segments with positional writes. When a segment finishes, find the segment with the most bytes remaining and split it in half (minimum split size 256 KB). Slow-connection handling restarts segments falling far below median throughput. Coalesce into 1–4 MB buffers per segment before disk writes. Check disk space before starting.
- **4.3 Resume and integrity:** Persist segment table (`start`, `end`, `downloaded`) to SQLite ~every second and on pause/exit. Validate with `ETag`/`Last-Modified` (`If-Range`). Use `.fluxa-part` temp file and rename atomically on completion. Checksum verification (MD5, SHA-1, SHA-256, SHA-512) + `.sha256` side-file auto-detect. Expired-link (403/410) recovery via browser extension refresh.
- **4.4 Reliability:** Exponential backoff + jitter, redirects, cookies, referer, user agent, custom headers, Basic/Digest auth, proxy (HTTP, HTTPS, SOCKS5, system), TLS via `rustls` with Windows cert store, mirrors & Metalink (`.meta4`), token-bucket speed limiter (global, per-download, scheduled), filename sanitization, long paths, conflict policy (`ask`, `rename`, `overwrite`, `skip`), prevent Windows sleep, Mark-of-the-Web (`Zone.Identifier`).
- **4.5 Streams and media:** HLS (`.m3u8`) and DASH (`.mpd`) parsing, quality picker, parallel segment download, AES-128 decryption, `ffmpeg` muxing. `yt-dlp` bridge with format/subtitle listing, playlists, audio extraction, thumbnail/metadata embedding, one-click update.
- **4.6 Other protocols:** FTP/FTPS/SFTP with resume and segmented FTP; Torrents & magnet links with file selection, sequential option, seeding limits, tracker auto-refresh; Metalink import.
