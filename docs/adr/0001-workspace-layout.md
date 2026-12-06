# ADR-0001: Root Cargo Workspace Layout and Removal of LAN Remote Server

- **Status:** Accepted
- **Date:** 2026-11-11

## Context

1. Blueprint §13 illustrates `crates/` nested under `src-tauri/crates/`, while also requiring standalone binaries (`fluxa-host`), a deterministic local flaky-server harness (`fluxa-testserver`), and shared brand/DTO definitions (`fluxa-common`).
2. Blueprint §5 and §8 mention an optional LAN remote-control server for phones. During planning, the user explicitly decided to remove the phone remote-control server from scope because Fluxa is a PC-only download manager.
3. The project directory lives inside a OneDrive-synced folder (`Desktop\antigravity\fluxa`), where multi-gigabyte Rust `target/` outputs cause file-locking and sync stalls.

## Decision

1. Place Cargo workspace crates under `fluxa/crates/` (`fluxa-common`, `fluxa-engine`, `fluxa-media`, `fluxa-torrent`, `fluxa-core`, `fluxa-host`, `fluxa-testserver`) with `src-tauri` as a workspace member at the root `Cargo.toml`.
2. Omit the LAN remote server completely. Fluxa opens zero listening TCP ports; browser communication uses Firefox Native Messaging (`stdio`) and an owner-only local Windows Named Pipe (`\\.\pipe\fluxa-core-ipc`).
3. Configure `.cargo/config.toml` to place `target-dir` in `%LOCALAPPDATA%\Temp\fluxa-target` outside OneDrive.

## Consequences

- `cargo test --workspace` compiles and tests all engine, media, torrent, core, host, and desktop shell crates in one pass without OneDrive file locks.
- Attack surface is strictly reduced (no HTTP listener on the user's LAN).
