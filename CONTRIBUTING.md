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

- `src/main.rs`: Desktop GUI application (`eframe` / `egui`), custom titlebar, modals, global backdrop blur, and CLI flag parser.
- `src/server.rs`: Embedded HTTPS/TLS server (`axum` + `hyper` + `rustls`), HTTP-to-HTTPS redirector, bandwidth throttler (`ByteCountingReader`), and REST API endpoints.
- `src/tabler.rs`: Embedded SVG icon loader for official Tabler Icons (`assets/tabler/*.svg`).
- `src/icon.rs`: Vector and raster generator for the `xshared` squircle application icon (`.svg`, `.png`, `.icns`, `.ico`).
- `assets/index.html`: Self-contained full-width mobile-first web application (HTML, CSS, and vanilla JavaScript).
- `DESIGN.md`: Visual identity, **Cukup Themes** (`Cukup Kopi` & `Cukup Terang`) color tokens, and typography specifications.

## Design & Code Guidelines

- **Zero External Runtime Dependencies**: All fonts, icons, and web assets must remain embedded at compile time so the release binary stays a single portable file.
- **Design System**: Follow the tone-stepped surface tokens defined in [DESIGN.md](DESIGN.md) (`Cukup Kopi` for Dark mode, `Cukup Terang` for Light mode), **Uncut Sans** typography, and **Tabler Icons**.
- **Bilingual Support**: Any new user-facing text in the desktop or web UI should include both English (`en`, default) and Bahasa Indonesia (`id`) translations.
- **Formatting & Checks**: Run `cargo fmt` and `cargo check` (or `cargo build --release`) before submitting a pull request.
