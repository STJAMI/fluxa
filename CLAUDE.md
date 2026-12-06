# CLAUDE.md — Project Rules for Fluxa Download Manager

## Core Mandates (from Blueprint §16)

1. **Never add telemetry, accounts, licensing, or ads.** Network calls are strictly limited to user-initiated downloads and the optional weekly GitHub release check (which only displays a quiet notice and never auto-downloads or installs anything).
2. **UI talks to the core only through typed commands and events; no business logic in React.** All state mutations, download scheduling, file operations, and protocol handling live in the Rust crates.
3. **Every engine change needs a test using the local flaky-server harness (`fluxa-testserver`).**
4. **Keep progress events batched; never emit per-chunk.** Progress updates are coalesced at 4–10 Hz (`EventBatcher`) and sent as compact diffs.
5. **Use the design tokens in Blueprint §7; no hard-coded colors.** All surfaces, text, borders, and status colors reference CSS custom properties defined in `ui/src/styles/tokens.css`.
6. **Keep the app name in one constants file.** `crates/fluxa-common/src/brand.rs` is the single source of truth (`APP_NAME`, `APP_SLUG`, `URL_SCHEME`, `NAMED_PIPE_PATH`, `NATIVE_HOST_NAME`, `EXTENSION_ID`) and generates `ui/src/lib/brand.gen.ts`.
7. **Work phase by phase; do not start a phase before the previous acceptance criteria pass.**
8. **Commit small, write a short ADR (`docs/adr/`) for any architecture change.**
9. **No local network server.** Remote phone control was explicitly removed from scope; the browser bridge uses Native Messaging + an owner-only local Windows Named Pipe (`\\.\pipe\fluxa-core-ipc`) only.

## Workspace Commands

```powershell
# Frontend (ui/) — build production ui/dist before running Rust workspace tests
Remove-Item Env:VITE_PREVIEW -ErrorAction SilentlyContinue
npm --prefix ui run typecheck
npm --prefix ui test
npm --prefix ui run build

# Rust checks & full workspace tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Browser extension (extension/firefox/) packaging & static validation
powershell -ExecutionPolicy Bypass -File scripts\package-firefox-ext.ps1
```
