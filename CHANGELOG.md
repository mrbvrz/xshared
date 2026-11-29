# Changelog

All notable changes to **xshared** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.0] - 2026-11-29

### Added
- **One-Click Public Tunneling Integration (`src/tunnel.rs`, `src/main.rs`, `assets/index.html`)**:
  - Async child-process supervisor (`TunnelManager`) supporting **Cloudflare Quick Tunnels (`cloudflared`)**, **ngrok (`ngrok`)**, and **Pinggy (`ssh`)** without external account setup for Quick Tunnels and Pinggy.
  - Automatic stdout/stderr public HTTPS URL detection (`https://*.trycloudflare.com`, `https://*.ngrok-free.app`, `https://*.pinggy.link`) and clean child-process teardown on server stop or application exit.
  - Public Tunnel controls in the desktop Configuration modal and `--tunnel <cloudflare|ngrok|pinggy>` CLI flag.
  - Live address & QR code switcher pills (`LAN IP`, `xshared.local`, `Public`) in the desktop Hero Card and web QR modal (`#qr-dialog`).
- **Granular Permission Modes & Access Presets (`src/server.rs`, `src/main.rs`, `assets/index.html`)**:
  - Three explicit access presets (`AccessMode`): **Read / Write (`read_write`)**, **Read-Only (`read_only`)**, and **Drop-Box / Upload-Only (`drop_box`)**, plus the orthogonal `allow_delete` toggle.
  - Strict server-side `403 Forbidden` enforcement across `POST /api/upload`, `POST /api/mkdir`, `POST /api/delete`, `POST /api/clipboard`, `GET /api/view`, `GET /api/thumb`, `GET /api/download`, `GET /api/zip`, and `POST /api/zip-multi`.
  - 3-way segmented Access Mode selector in the desktop Configuration modal, `--access-mode <read-write|read-only|drop-box>` (`--read-only`, `--drop-box`) CLI flags, and automatic web UI adaptation via SSE (`access_mode` badge, dedicated Drop-Box empty state, and hidden upload/download actions when disallowed).
- **Connected Devices & Client Session Inspector (`src/server.rs`, `src/main.rs`)**:
  - Real-time client registry tracking active visitors by IP address, parsed `User-Agent` device/browser label (`iPhone · Safari`, `macOS · Chrome`, `Android · Chrome`, `Windows · Edge`), connection timestamps, and per-client uploaded/downloaded byte totals.
  - Per-client session revocation and IP blocklist (`GET /api/sessions`, `POST /api/sessions/revoke`) that invalidates the client's session cookie, closes active SSE streams, and displays a styled HTTP `403` **Access Blocked** notice on web clients.
  - Clickable connected-visitors pill in the desktop status bar opening the full-width **Connected Devices & Sessions** modal (`MODAL 5`) with one-click **Revoke** / **Unblock** controls.
- **Network Interface Selector, ZeroConf mDNS (`xshared.local`) & Persistent Local Root CA (`src/server.rs`, `src/main.rs`, `assets/index.html`)**:
  - Network Adapter Selector enumerating all active IPv4 interfaces (`if-addrs`: Wi-Fi, Ethernet, Tailscale / VPN, Personal Hotspot) with `Auto IP` prioritizing physical LAN adapters over VPNs, plus `--bind-ip <ip>` CLI flag.
  - ZeroConf mDNS / Bonjour responder (`/usr/bin/dns-sd -P` on macOS, `mdns-sd` filtered to the active LAN interface on Linux/Windows) advertising `_https._tcp.local.` for `xshared.local.` on the local network.
  - Persistent local Root CA (`root-ca.pem` and `root-ca-key.pem`) stored in the `xshared` configuration directory that signs the server leaf TLS certificate (with `localhost`, `127.0.0.1`, `xshared.local`, and all detected local adapter IPs in SANs).
  - One-click **Root CA (`.crt`)** (`GET /api/ca.crt`) and **iOS / iPadOS / macOS Configuration Profile (`.mobileconfig`)** (`GET /api/ca.mobileconfig`) download buttons in both the desktop Configuration window and web Settings dialog (`#settings-dialog`).
- **Native OS Translucent Window Vibrancy & Separate Settings/Logs Windows (`src/main.rs`)**:
  - Native macOS `NSVisualEffectView` (`HudWindow`) and Windows Acrylic / Mica window vibrancy (`window-vibrancy`) across the main window, frameless **Settings** window, and frameless **Activity Logs** window with translucent **Cukup Kopi** and **Cukup Terang** palettes.
  - Staged `PendingConfigDraft` in the Settings window so changes are only saved and applied when **Save & Apply** is clicked, plus spring transition animations when switching between `LAN IP`, `.local`, and `Public` modes in the Hero Card.

## [0.2.0] - 2026-11-28

### Added
- **Web App Architecture, View Modes & Spring-Physics Choreography**:
  - **Fixed App-Shell Layout (`100dvh`)**: Locked full-viewport shell (`height: 100dvh; overflow: hidden`) keeping the top header bar, breadcrumb/search toolbar, contextual selection bar, and bottom telemetry status bar permanently anchored while only the inner file/folder container (`.table-card`) scrolls independently.
  - **Switchable `List View` & `Tile Grid View` Toggle**: View-mode switcher in the toolbar with `localStorage` persistence, responsive `.tile-grid` cards, and on-demand server thumbnail previews (`GET /api/thumb?path=<rel>`).
  - **Spring-Physics UI Choreography (Framer Motion Style)**: CSS spring easing curves (`--spring-snappy`, `--spring-fluid`), View Transitions API integration when switching views or navigating folders, staggered row/tile entrance animations, and a second-order spring-damper solver in `egui` (`src/main.rs`) for desktop modal and status card transitions.
  - **Global Window Drag-and-Drop Overlay & Recursive Folder Upload**: Full-window dropzone overlay (`#global-drop-overlay`), recursive directory tree traversal (`webkitGetAsEntry` and `webkitdirectory`), validated multi-segment relative subdirectory uploads in `POST /api/upload`, and unified outbound upload progress queue inside the Google-Drive-style **Transfer Tray** (`#transfer-tray`) with per-file cancel controls.
- **Real-Time Telemetry, Connected Peers & Live Directory Sync**:
  - **Real-Time Connected Visitors Counter & Live Directory Auto-Sync (`GET /api/events`)**: Authenticated Server-Sent Events (SSE) endpoint with RAII drop guard tracking active connected browser sessions (`N connected` / `N terhubung` badge in desktop status bar and web header) and broadcasting `fs_change` events (`upload`, `mkdir`, `delete`) so open tabs automatically refresh in real time.
  - **Live 60-Second Upload & Download Throughput Sparkline Chart**: Rolling 60-second dual-curve bandwidth sparkline and expandable **Live Bandwidth Chart** popover card in both the desktop application (`src/main.rs`) and web application (`assets/index.html`).
- **Streaming Transfers, LAN Clipboard & Configuration Persistence**:
  - **HTTP Byte-Range Support (`206 Partial Content` & `416 Range Not Satisfiable`)**: Full RFC 9110 `Range: bytes=<start>-<end>` and `Accept-Ranges: bytes` support on `/api/view` and `/api/download` for instant timeline seeking on large video/audio streams and resumable downloads.
  - **Zero-RAM-Buffer Streaming ZIP Generation**: Temporary-file-backed streaming ZIP creation (`TempZipFileReader` with immediate unlink and drop cleanup guard), removing the `512 MB` in-memory buffer limit while preserving exact `Content-Length` progress reporting.
  - **Instant LAN Clipboard & Bidirectional Text Scratchpad (`GET/POST /api/clipboard`)**: Shared LAN text scratchpad modal (`#clipboard-dialog` in web app and `show_clipboard_modal` in desktop app) for instant sharing of links, code snippets, and notes across devices.
  - **Configuration Persistence (`config.json` / `xshared.json`) & Host Disk Space Guard**: Automatic persistence of user preferences across restarts (with `--portable-config` support), live available host disk space indicator (`free_disk_bytes`), and `507 Insufficient Storage` upload protection (`16 MB` safety margin).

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
