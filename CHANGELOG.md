# Changelog

All notable changes to **xshared** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-11-28

### Added
- **Portable Desktop App (`eframe` / `egui`)**:
  - Locked, compact macOS-style desktop control window (`450x482`) with custom app-colored title bar, original squircle application icon, and global blurred modal backdrops.
  - Primary hero card displaying active `https://<LAN_IP>:<PORT>` address, inline copy button (morphing from `copy` to green `check` icon for 2 seconds), scannable QR code, live `HH:MM:SS` server uptime badge, and elevated crimson `Stop Server` button.
  - Quit Confirmation Modal when attempting to close the application while the HTTPS server is running.
  - Separate native OS window for inspecting and clearing real-time network activity logs.
  - Configuration modal with Appearance Mode (`System`, `Dark`, `Light`), Language (`English`, `Indonesia`), Shared Folder picker, HTTPS port, optional password protection (with inline `eye` / `eye-off` toggle), visitor delete permission, and transfer speed limiter (`KB/s` or `MB/s`).
  - Minimalist bottom telemetry status bar showing auto-scaled upload speed, download speed (`KB/s`, `MB/s`, `GB/s`), active speed limit gauge, and security state.
  - Headless CLI mode (`--headless`, `--dir`, `--port`, `--password`, `--allow-delete`) and cross-platform icon generator (`--generate-icons`).
- **Full-Width Mobile-First Web App**:
  - Edge-to-edge responsive layout (`width: 100%`) with mobile-first card reflow and safe-area inset support.
  - **In-App Preview Modal**: Direct in-app preview for PDF documents, images (with click-to-zoom), audio files (custom audio player with seek bar and timer), video files, and text/source code files, complete with previous/next file navigation.
  - **Google-Drive-Style In-App Transfer Tray**: Live in-app progress tracking for single-file downloads, folder ZIP downloads, and multi-select ZIP downloads (showing compression phase and `0% -> 100%` byte progress before triggering the browser's file save dialog).
  - **Multiple Select**: Custom rounded-square checkboxes on every row with `Shift + Click` range selection, master Select All checkbox with `:indeterminate` support, and a contextual action bar for batch ZIP download (`POST /api/zip-multi`) and batch delete.
  - Drag-and-drop multi-file upload modal with live progress bar, folder creation modal, on-demand QR code modal, and segmented Settings modal.
- **CI/CD**:
  - GitHub Actions workflow (`.github/workflows/release-portable.yml`) building standalone portable binaries for `macOS-arm64`, `macOS-x86_64`, `Windows-x86_64`, `Windows-arm64`, and `Linux-x86_64`.

### Security
- Enforced default HTTPS with on-the-fly self-signed TLS certificates (`rcgen` + `rustls`) and automatic HTTP-to-HTTPS redirect (`307 Temporary Redirect`) on the same port.
- Hardened `/api/view` against stored XSS by forcing active markup (`text/html`, `application/xhtml+xml`, `text/xml`) to `text/plain; charset=utf-8`, adding `X-Content-Type-Options: nosniff`, and attaching a restrictive `Content-Security-Policy: sandbox` header on non-PDF inline responses.
- Protected directory listing, ZIP archiving, path resolution, and deletion against path traversal and symbolic link escapes using `std::fs::symlink_metadata` and canonical path prefix verification.
- Added constant-time password comparison (`constant_time_eq`), failed-login delay (`600ms`), 256-bit session tokens, session table size cap (128 active sessions), and `HttpOnly; Secure; SameSite=Strict` cookie attributes.
- Added a `512 MB` uncompressed source budget cap (`MAX_ZIP_SOURCE_BYTES`) and streaming file reads (`std::io::copy`) for in-memory ZIP generation to prevent Out-Of-Memory (OOM) denial of service.
- Automatic cleanup of incomplete destination files if a multipart upload stream is interrupted.
