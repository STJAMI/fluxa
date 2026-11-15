# Fluxa Download Manager

Modern, high-performance desktop download manager with segmented acceleration, media grabber, torrent engine, and browser integration. Built with Tauri 2, Rust, React, and Tailwind CSS.

## Development & Build Commands

### Prerequisites
- Node.js (v20+) & npm
- Rust (stable toolchain)
- Tauri CLI: `cargo install tauri-cli --version "^2.0.0"`

### Running the Desktop Application in Development

To start the Vite dev server and launch the Tauri desktop application with hot reload:

```powershell
cargo tauri dev
```

`tauri.conf.json` automatically runs `npm run dev` in `ui/` (`beforeDevCommand: "npm run dev"`) and connects to `http://localhost:5173`.

### Building the Desktop Application for Production

To compile the frontend bundles and build the release binary / Windows installer (.msi / .exe):

```powershell
cargo tauri build
```

`tauri.conf.json` automatically runs `npm run build` in `ui/` (`beforeBuildCommand: "npm run build"`) and packages the `ui/dist` bundle with the `custom-protocol` feature enabled.

### Testing

```powershell
# Frontend tests
cd ui
npm test
npm run build

# Rust workspace tests
cd ..
cargo test --workspace --exclude fluxa-desktop
```
