# Roadmap & TODO List (`xshared`)

This document tracks completed releases, locked milestone scopes, per-feature PR branch breakdowns, and long-term architectural plans for **xshared**.

---

## Completed Milestones

### Milestone 0: `v0.1.0` (Released)
- [x] Single-file portable Rust desktop GUI (`eframe` / `egui`) & embedded HTTPS/TLS server (`axum` + `hyper` + `rustls` + `rcgen`) with automatic HTTP-to-HTTPS redirect (`307`).
- [x] **Cukup Themes** (`Cukup Kopi` dark & `Cukup Terang` light), **Uncut Sans** variable font, and official **Tabler Icons** embedded at compile time.
- [x] Full-width mobile-first web app with In-App Media/Document Preview Modal (PDF, Image zoom, Audio player, Video, Text/Code), Google-Drive-style In-App Transfer Tray, and Multi-Select batch operations.
- [x] Full security hardening (`SEC-01` through `SEC-05`): stored-XSS sandbox, `symlink_metadata` traversal protection, constant-time auth, and partial upload cleanup.

### Milestone 1: `v0.2.0` (Released)
- [x] **Fixed App-Shell Layout (`100dvh`)** with anchored header/toolbar/status bar and dedicated internal scrollable file/folder viewport (`PR #2`).
- [x] **Switchable `List View` & `Tile Grid View` Toggle** with `localStorage` persistence and on-demand thumbnail endpoint `GET /api/thumb` (`PR #4`).
- [x] **Spring-Physics UI Choreography (Framer Motion Style)** in web app (CSS spring curves + View Transitions API) and desktop app (second-order spring-damper solver in `egui`) (`PR #3`, `PR #4`).
- [x] **Global Window Drag-and-Drop Overlay & Recursive Folder Upload** (`webkitGetAsEntry` / `webkitdirectory`) with unified outbound upload queue in the Transfer Tray (`PR #5`).
- [x] **Real-Time Connected Visitors Counter & Live Directory Auto-Sync (`GET /api/events`)** via Server-Sent Events (`PR #7`).
- [x] **Live 60-Second Upload & Download Throughput Sparkline Charts** & expandable traffic monitor popover card (`PR #6`).
- [x] **HTTP Byte-Range Support (`206 Partial Content` & `416`)** and **Zero-RAM-Buffer Streaming ZIP Generation** (`PR #1`).
- [x] **Instant LAN Clipboard & Bidirectional Text Scratchpad (`GET/POST /api/clipboard`)** (`PR #8`).
- [x] **Configuration Persistence (`config.json` / `xshared.json`) & Available Host Disk Space Indicator (`507 Insufficient Storage` guard)** (`PR #3`, `PR #8`).
- [x] **Desktop UX Refinements**: Initial `HTTPS Server Not Started` launch state, distinct `Stopped` state, clean inactive status bar, and decluttered 450px telemetry footer (`PR #9`, `PR #10`, `PR #11`, `PR #12`).

---

### Milestone 2: `v0.3.0` (Released)
- [x] **One-Click Public Tunneling Integration (`PR #14`, `PR #19`)**: Async `TunnelManager` supporting Cloudflare Quick Tunnels (`cloudflared --protocol http2`), `ngrok`, and Pinggy SSH, plus animated `LAN IP` / `.local` / `Public` URL & QR switcher in desktop Hero Card and web QR modal.
- [x] **Granular Permission Modes & Access Presets (`PR #15`)**: `Read / Write`, `Read-Only`, and `Drop-Box (Upload-Only)` modes with strict HTTP `403` enforcement, `--access-mode` / `--read-only` / `--drop-box` CLI flags, and real-time SSE web UI adaptation.
- [x] **Connected Devices & Client Session Inspector (`PR #16`, `PR #21`)**: Real-time client registry (`User-Agent` device/browser parsing, per-client upload/download telemetry), full-width Connected Devices modal, one-click `Revoke / Block`, and styled HTTP `403` **Access Blocked** web page + live SSE overlay.
- [x] **Network Interface Selector, ZeroConf mDNS (`xshared.local`) & Persistent Local Root CA (`PR #17`, `PR #19`, `PR #20`, `PR #21`)**: IPv4 adapter selector (`Auto IP` prioritizing physical LAN over VPN), native Bonjour `/usr/bin/dns-sd -P` on macOS (`mdns-sd` filtered on Linux/Windows), persisted `root-ca.pem` / `root-ca-key.pem`, and one-click `Root CA (.crt)` + iOS/macOS `.mobileconfig` downloads.
- [x] **Native OS Vibrancy & Separate Settings/Logs Windows (`PR #19`, `PR #20`, `PR #21`)**: Frameless, draggable, translucent `NSVisualEffectView` (macOS) / Acrylic (Windows) across Main, Settings, and Activity Logs windows, plus staged `PendingConfigDraft` in Settings until **Save & Apply** is clicked.

---

## Next Up: Milestone 3 (`v0.4.0`) - In-App File Operations, Rich Preview, Expiring Share Links & Keyboard UX

Target integration branch: `v0.4.0` (branched from `main` after `v0.3.0` release).
All new endpoints MUST respect `AccessMode` (`read_write`, `read_only`, `drop_box`), `is_ip_blocked`, `resolve_safe_path`, and `symlink_metadata` security invariants.

### 1. In-App File & Folder Organization (`feat/v0.4.0-file-rename-move-copy`)
- [ ] **Rename, Move & Duplicate Endpoints (`POST /api/rename`, `POST /api/move`, `POST /api/copy`)**:
  - Require `AccessMode::ReadWrite` (`403 Forbidden` in `read_only` and `drop_box` modes) and validate both source and destination paths with `resolve_safe_path` + `symlink_metadata` to prevent traversal or symlink escapes.
  - Broadcast `fs_change` over SSE (`GET /api/events`) after rename, move, or duplicate so all connected tabs refresh automatically.
- [ ] **Web UI Context Menu & Batch Move Modal (`assets/index.html`)**:
  - Add inline Rename action, right-click / long-press context menu on rows and tiles, and a **"Move Selected..."** folder-tree picker in the multi-select action bar (hidden when `access_mode !== 'read_write'`).

### 2. Expiring & Single-Download Direct Share Links (`feat/v0.4.0-expiring-share-links`)
- [ ] **Scoped Share Token Generator (`POST /api/share`, `GET /s/<token>`, `DELETE /api/share/<token>`)**:
  - Generate capability URLs (`/s/<token>`) for a specific file or subfolder with configurable expiration (`15m`, `1h`, `24h`, or `Until Server Stops`), optional download count limit (`1 download` / `Unlimited`), and optional bypass of the global board password for that single scoped item.
  - Enforce `AccessMode` (`403` in `drop_box` mode) and render a dedicated QR code + copy link popover for each generated `/s/<token>` URL.
  - Display active share links in a lightweight **Active Links** list (with one-click Revoke) in the web Share modal and/or desktop Inspector.

### 3. Rich Markdown, Syntax-Highlighted Code & Media Gallery (`feat/v0.4.0-rich-markdown-and-code-preview`)
- [ ] **Formatted Markdown & Line-Numbered Code Viewer in `#preview-dialog`**:
  - Render `.md` files with clean typography, tables, task lists, and code blocks (with a **Rendered / Raw** toggle), using strict HTML escaping/sanitization to preserve XSS safety.
  - Add line numbers, word-wrap toggle, and one-click **Copy Code** to source code previews.
- [ ] **CSV / TSV Table Inspector & Media Metadata Badges**:
  - Render `.csv` and `.tsv` previews as a scrollable structured table and display image resolution (`W x H`) / audio-video duration badges inside the preview header.

### 4. Full Keyboard Navigation, Command Palette & Subfolder Search (`feat/v0.4.0-keyboard-shortcuts-and-search`)
- [ ] **Desktop-Class Keyboard Shortcuts in Web App (`assets/index.html`)**:
  - `Cmd/Ctrl + K` or `/`: Focus instant search / open quick command palette.
  - `Cmd/Ctrl + A`: Select all visible items in current directory.
  - `Arrow Up / Down / Left / Right`: Navigate focus across table rows or grid tiles.
  - `Space`: Quick-preview currently focused file in `#preview-dialog`.
  - `Enter`: Open focused folder or download focused file.
  - `Delete / Backspace`: Trigger delete confirmation for selected items (when `allow_delete` and `read_write` are enabled).
- [ ] **Recursive Subdirectory Search (`GET /api/search?q=<query>&path=<rel>`)**:
  - Allow searching across all nested subdirectories (capped at safe traversal depth and entry count, `403` in `drop_box` mode) when the user toggles **"Search subfolders"** in the search bar.

---

## Milestone 4: `v0.5.0` (Multi-Folder Virtual Mounts, Background Tray Mode, WebDAV & Native Installers)

Target integration branch: `v0.5.0` (branched from `main` after `v0.4.0` release).

### 1. Multiple Shared Folders / Virtual Mounts (`feat/v0.5.0-virtual-folder-mounts`)
- [ ] **Multi-Root Virtual Filesystem (`src/server.rs`, `src/main.rs`)**:
  - Allow adding multiple local directories from different drives or paths (for example, `~/Downloads`, `~/Pictures`, `/Volumes/ExternalSSD/Media`) and presenting them as top-level virtual folders on the web board while preserving canonical path isolation per mount.

### 2. System Tray / macOS Menu Bar Mode (`feat/v0.5.0-system-tray-menubar`)
- [ ] **Background Tray Icon & Quick Menu**:
  - Allow closing or minimizing the main window into the macOS Menu Bar or Windows/Linux System Tray so the HTTPS server continues running silently in the background, with quick tray actions (`Copy LAN URL`, `Copy Public Tunnel URL`, `Start / Stop Server`, `Open Window`, `Quit`).

### 3. Native WebDAV Mount Support (`feat/v0.5.0-webdav-mount`)
- [ ] **OS File Manager Integration (`/dav/*`)**:
  - Expose an optional WebDAV endpoint (`PROPFIND`, `GET`, `PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`) on `/dav` so macOS Finder (`Cmd + K` -> `https://<LAN_IP>:8787/dav`), Windows Explorer (`Map Network Drive`), Linux Nautilus/Dolphin, and iOS Files app can mount `xshared` as a native network drive without opening a web browser.

### 4. Native OS Application Bundles & Signed Packages (`feat/v0.5.0-native-os-installers`)
- [ ] **First-Class OS Packages in GitHub Releases (`.github/workflows/release-portable.yml`)**:
  - **macOS**: Build `xshared.app` bundle and `.dmg` disk image (double-clickable from Finder without terminal commands) alongside the portable binary.
  - **Windows**: Build `.msi` / WiX installer with Start Menu shortcut and Windows Explorer *"Share with xshared"* context-menu integration alongside the portable `.exe`.
  - **Linux**: Build `.AppImage`, `.deb`, and `.rpm` packages with `.desktop` launcher entry and application icon integration.
