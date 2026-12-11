# Changelog

All notable changes to **xshared** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.6.0] - 2026-12-11

### Added
- **Resumable Chunked Uploads (`src/server.rs`, `assets/index.html`, `PR #57`)**:
  - `POST /api/upload/init`, `PUT /api/upload/chunk` and `POST /api/upload/complete` stream multi-GB files in 64 MB chunks with an optional per-chunk SHA-256 checksum, and the same upload id resumes from the last committed byte offset after a dropped connection.
  - Pause and resume controls in the web transfer tray, partial `.part` cleanup on expiry or server stop, and byte counts that feed the existing bandwidth graph.
- **LAN Clipboard History (`src/server.rs`, `assets/index.html`, `PR #58`)**:
  - The single-slot Scratchpad becomes a newest-first feed of the last 100 entries with sender device label, timestamp, one-click copy, pin and unpin, and clear history, pushed to every client over SSE.
  - Host-side entries are labeled `Host`; pinned entries survive eviction and stay at the top of the feed.
- **Safe Trash and Upload Conflict Policy (`src/server.rs`, `src/app/`, `assets/index.html`, `PR #59`)**:
  - Optional per-host trash moves deleted files and folders into `.xshared-trash` instead of unlinking them, with `GET /api/trash`, `POST /api/trash/restore` and `POST /api/trash/empty` behind both the web Trash dialog and a restore list in desktop Settings.
  - Restore recreates the original folders and falls back to a unique name when the path is occupied; the trash folder stays hidden from listings and cannot be deleted from the board.
  - Uploads honor a host conflict policy (auto-rename, overwrite, skip) for chunked and multipart transfers, with a per-upload override in the web Upload modal.
- **Host Filesystem Watcher and Thumbnail Cache (`src/server.rs`, `assets/index.html`, `Cargo.toml`, `PR #60`)**:
  - Every mount is watched with `notify` and host-side changes are republished as `fs_change` SSE events, coalesced per folder, with `.xshared-trash`, partial uploads and `.DS_Store` filtered out.
  - `GET /api/thumb` caches output in a 48 MB LRU keyed by path, mtime and size, and raster images are decoded off the async runtime into 480 px JPEGs. Web grid tiles now load thumbnails instead of full-size originals.

## [0.5.0] - 2026-12-11

### Added
- **Multi-Folder Virtual Mounts (`src/server.rs`, `src/main.rs`, `assets/index.html`, `PR #49`)**:
  - `--dir` becomes the primary folder and every `--mount <PATH>` a top-level virtual folder on the board, each resolved through its own canonical root with the existing symlink and traversal guards.
  - Persisted mount list, per-folder disk usage and breadcrumbs, and virtual folders in WebDAV, DLNA and search.
- **Background Tray Mode (`src/tray.rs`, `PR #50`)**:
  - Closing or minimizing keeps the HTTPS server running from the macOS menu bar, Windows notification area, or the Linux StatusNotifierItem backend (`ksni`, no GTK needed).
  - Tray actions for Copy LAN URL, Copy Public Tunnel URL, Start/Stop and Open Window, with localized labels.
- **Native WebDAV Mounts (`/dav/*`, `src/server.rs`, `PR #51`)**:
  - `PROPFIND`, `GET`, `HEAD`, `PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`, `LOCK` and `UNLOCK` behind HTTP Basic so Finder, Explorer, Nautilus and the iOS Files app can mount the share.
  - Read-Only blocks writes, `allow_delete` gates destructive methods, Drop-Box disables WebDAV.
- **DLNA / UPnP Media Server (`src/dlna.rs`, `PR #52`)**:
  - Plain-HTTP media server on port `8200` with SSDP discovery, `ContentDirectory:1` Browse/BrowseMetadata, `ConnectionManager:1` and range-enabled streaming with `transferMode.dlna.org` and `contentFeatures.dlna.org`.
  - Sidecar `.srt` and `.vtt` subtitle discovery, active speed limit and telemetry reuse, block list enforcement, and automatic disable in Drop-Box mode.
- **Interactive Terminal Dashboard (`src/tui.rs`, `PR #53`)**:
  - `--tui` renders a Cukup Kopi terminal UI with a LAN / `.local` / Public URL switcher, Unicode QR code, throughput sparkline, session inspector with revoke and block, scrollable logs, and the LAN scratchpad.
- **Zero-GUI Server Build (`Cargo.toml`, `.github/workflows/release-portable.yml`, `PR #53`)**:
  - `gui` and `tui` Cargo features (`default = ["gui", "tui"]`); `--no-default-features --features tui` drops egui, rfd, window-vibrancy, cpal, the tray and every GTK/X11/Wayland dependency.
  - `xshared-cli-linux-x86_64` and `xshared-cli-linux-arm64` release artifacts start the headless server by default.
- **Native OS Packages (`scripts/package-macos.sh`, `wix/main.wxs`, `PR #55`)**:
  - Ad-hoc signed `xshared.app` and `.dmg` for macOS, a WiX MSI with Start Menu shortcut and an Explorer "Share with xshared" folder entry for Windows, and `.deb`, `.rpm` and AppImage packages with a desktop entry and icon for Linux.

### Changed
- **Desktop Frontend Modules (`src/app/`, `src/theme.rs`, `src/widgets.rs`, `src/format.rs`, `src/motion.rs`, `src/config.rs`, `PR #54`)**:
  - `src/main.rs` is now a thin bootstrap; the 2.7k-line `update` is split into one paint method per region with byte-identical bodies.
## [0.4.0] - 2026-12-08

### Added
- **Modern Sidebar Web App Architecture (`assets/index.html`, `PR #32`)**:
  - Collapsible two column sidebar shell (`250px <-> 68px` with `localStorage` persistence) and an off-canvas drawer below `768px`.
  - Sidebar navigation with brand header, quick filters, LAN Scratchpad, active share links, disk space bar, access mode badge, and live connected count.
  - Streamlined workspace bar with breadcrumb trail, instant search, subfolder toggle, view switcher, and primary upload and new folder actions.
- **In-App File and Folder Organization (`src/server.rs`, `assets/index.html`, `PR #33`)**:
  - `POST /api/rename`, `POST /api/move`, and `POST /api/copy` guarded by `AccessMode::ReadWrite`, `resolve_safe_path`, and `symlink_metadata`, with `fs_change` SSE broadcast.
  - Inline rename, right click and long press context menu, and a folder tree picker for batch move.
- **Expiring and Single Download Share Links (`src/server.rs`, `assets/index.html`, `PR #41`)**:
  - Capability URLs at `/s/<token>` with `15m`, `1h`, `24h`, or until server stop expiry, optional download limits, and optional password bypass for the single scoped item.
  - QR code and copy link popover per link plus an active links list with one click revoke.
- **Tactile UI Sound Effects (`src/audio.rs`, `src/main.rs`, `assets/index.html`, `PR #40`)**:
  - Synthesized PCM effects for click, server start and stop, copy link, and errors on desktop, plus Web Audio API tones for click, transfer complete, new folder, and errors on web. Both behind a persisted toggle.
- **Monochrome OS, Browser and Device Icons (`src/server.rs`, `assets/tabler/*.svg`, `PR #39`)**:
  - Structured `os_kind` and `browser_kind` on connected clients and `kind` on network interfaces, rendered as paired Tabler mono icons across the connected devices modal, settings adapter pills, and the web sidebar.
- **Modern Preview Experience (`assets/index.html`, `PR #43`, `PR #44`)**:
  - Image lightbox with drag pan, cursor anchored zoom, Fit, 100 percent and 200 percent, rotate, resolution badges, and gallery navigation.
  - Hand written video player with buffered scrub, speed, volume, Picture in Picture, fullscreen, and Space, J, L, M, F shortcuts.
  - Web Audio visualizer audio player with speed, loop, volume, and previous and next track across the folder.
  - Sanitizing Markdown renderer with Rendered and Raw toggle, line numbered code viewer with wrap and copy, and CSV and TSV table inspector.
  - Category specific fallback card for unsupported and binary files with size, modified time, and a download action.
- **Keyboard Navigation and Recursive Search (`src/server.rs`, `assets/index.html`, `PR #45`)**:
  - Command palette on `Cmd/Ctrl + K`, search focus on `/`, select all, arrow focus navigation, Space preview, Enter open and download, and confirmed delete.
  - `GET /api/search?q=<query>&path=<rel>` recursive search with depth and entry caps, symlink skipping, and a subfolders toggle in the search bar.
- **Motion Choreography (`assets/index.html`, `PR #46`)**:
  - Spring modal and context menu transitions, View Transition lightbox crossfade, shimmer skeletons, and press micro-interactions, all disabled under `prefers-reduced-motion`.

### Security
- **Web App Security Hardening (`src/server.rs`, `PR #42`)**:
  - Strict `Content-Security-Policy`, `X-Frame-Options: SAMEORIGIN`, and `Referrer-Policy: no-referrer` on the index page and every API response.
  - Same origin guard on all mutating endpoints, per-IP login brute force lockout with `429`, and 11 new access matrix integration tests.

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
