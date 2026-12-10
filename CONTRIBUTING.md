# Contributing to xshared

Thank you for your interest in contributing to **xshared**!

## Development Setup

1. Clone the repository:
   ```bash
   git clone https://github.com/mrbvrz/xshared.git
   cd xshared
   ```
2. Run in development mode:
   ```bash
   cargo run
   ```
3. Build the optimized single-file portable binary:
   ```bash
   cargo build --release
   ```

## Project Structure

- `src/main.rs`: Desktop GUI application (`eframe` / `egui`) with native OS window vibrancy (`window-vibrancy` + macOS `NSVisualEffectView`), custom frameless Main / Settings / Activity Logs windows, staged `PendingConfigDraft` configuration, Connected Devices inspector, spring-physics animations, persistent config (`config.json` / `xshared.json`), and CLI flag parser.
- `src/server.rs`: Embedded HTTPS/TLS server (`axum` + `hyper` + `rustls`), persistent local Root CA & `.mobileconfig` generator, ZeroConf mDNS (`xshared.local`), HTTP-to-HTTPS redirector, `AccessMode` (`read_write` / `read_only` / `drop_box`) enforcement, client session registry & IP blocking, HTTP `206 Partial Content` byte-range streamer, zero-RAM-buffer temp-file ZIP streamer (`TempZipFileReader`), SSE (`GET /api/events`), LAN scratchpad (`GET/POST /api/clipboard`), bandwidth throttler (`ByteCountingReader`), and REST API endpoints.
- `src/tunnel.rs`: Async public tunnel child-process supervisor (`TunnelManager`) supporting Cloudflare Quick Tunnels (`cloudflared`), `ngrok`, and Pinggy SSH.
- `src/tabler.rs`: Embedded SVG icon loader for official Tabler Icons (`assets/tabler/*.svg`).
- `src/icon.rs`: Vector and raster generator for the `xshared` squircle application icon (`.svg`, `.png`, `.icns`, `.ico`).
- `assets/index.html`: Self-contained full-width `100dvh` app-shell web application (List & Tile Grid views, spring motion, global drag-and-drop recursive folder upload, Transfer Tray, in-app media/document previewer, live 60s throughput sparkline, LAN scratchpad, Root CA trust downloads, and `403` blocked-client overlay).
- `DESIGN.md`: Visual identity, **Cukup Themes** (`Cukup Kopi` & `Cukup Terang`) color tokens, and typography specifications.

## Design & Code Guidelines

- **Zero External Runtime Dependencies**: All fonts, icons, and web assets must remain embedded at compile time so the release binary stays a single portable file.
- **Design System**: Follow the tone-stepped surface tokens defined in [DESIGN.md](DESIGN.md) (`Cukup Kopi` for Dark mode, `Cukup Terang` for Light mode), **Uncut Sans** typography, and **Tabler Icons**.
- **Bilingual Support**: Any new user-facing text in the desktop or web UI should include both English (`en`, default) and Bahasa Indonesia (`id`) translations.
- **Formatting & Checks**: Run `cargo fmt` and `cargo check` (or `cargo build --release`) before submitting a pull request.

## Branching & Pull Request Rules

We follow a strict **Milestone Integration Branch (`vX.Y.Z`) + Per-Feature PR** workflow (documented in [AGENTS.md](AGENTS.md)):

1. **Milestone Branch (`v0.4.0`)**: Active development for an upcoming version targets its milestone branch (`v0.4.0`), branched off `main`.
2. **Per-Feature Branches**: Each feature or fix in [TODO.md](TODO.md) is developed on its own topic branch created from the milestone branch (`feat/v0.4.0-<feature-slug>` or `fix/v0.4.0-<fix-slug>`).
3. **Pull Request to Milestone Branch**: When a feature is complete and verified, open a PR targeting `v0.4.0` (`--base v0.4.0`) and merge it before starting the next feature branch from the updated `v0.4.0`.
4. **Release Merge to `main`**: Once all locked milestone features in [TODO.md](TODO.md) are merged into `v0.4.0`, open the final release PR from `v0.4.0` into `main` and tag the release.

## Tag & Release Naming

Tags and GitHub Release titles are both exactly `v<major>.<minor>.<patch>`, for example `v0.4.0`. Do not prefix the Release title with `xshared`, do not use `v.0.4.0`, and never rename a published tag. See [AGENTS.md](AGENTS.md) for the full rule.
