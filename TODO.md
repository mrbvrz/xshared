# Roadmap & TODO List (`xshared`)

This document tracks locked feature scopes, architectural upgrades, and packaging milestones for upcoming releases of **xshared**.

---

## Milestone 1: `v0.2.0` (Locked Scope: App-Shell Layout, View Modes, Spring Motion, Live Telemetry & Streaming Transfers)

### 1. Web App Architecture, View Modes & Spring-Physics Choreography
- [x] **Fixed App-Shell Layout (`100dvh`) with Dedicated Internal Scrollable Viewport**:
  - Structure the web app as a locked full-viewport shell (`height: 100dvh; overflow: hidden`) so the top header bar, breadcrumb/search toolbar, and bottom telemetry status bar stay permanently anchored while only the inner file and folder container scrolls independently.
- [x] **Switchable List View & Tile Grid View Toggle**:
  - Add a view-mode switcher (`List View` vs. `Tile View`) in the web app toolbar with `localStorage` persistence.
  - Render responsive tile cards for folders and files, including on-demand server thumbnail previews (`GET /api/thumb?path=<rel>`) for images and videos.
- [x] **Spring-Physics UI Choreography & Fluid Micro-Interactions (Framer Motion Style)**:
  - **Web App**: Spring-based easing curves (`linear(...)` / custom spring solver), seamless layout FLIP & View Transitions when switching between `List View` and `Tile View` or navigating folders, staggered row/tile entrance, and fluid modal and transfer-tray expansion.
  - **Desktop App (`egui`)**: Second-order spring damper interpolation for modal transitions, card state morphing, and interactive button feedback.
- [x] **Global Window Drag-and-Drop Overlay & Recursive Folder Upload**:
  - Allow dragging and dropping files or entire folders anywhere onto the browser window (with a full-screen dropzone overlay) without opening the Upload modal first.
  - Support recursive directory tree uploads (`webkitGetAsEntry` / `webkitRelativePath`) while preserving nested subdirectories.
  - Unify outbound file/folder uploads into the Google-Drive-style **Transfer Tray** with per-file progress bars and cancel controls.

### 2. Real-Time Telemetry, Connected Peers & Live Directory Sync
- [x] **Real-Time Connected Visitors Counter & Live Directory Auto-Sync (`GET /api/events`)**:
  - Maintain a lightweight Server-Sent Events (SSE) channel to count active browser sessions and open web tabs in real time.
  - Display a live connected-visitors badge (for example, `3 connected`) in both the desktop app status bar and web app header.
  - Broadcast filesystem events (`upload`, `mkdir`, `delete`) over the same SSE channel so all connected browsers automatically refresh the current directory view without manual reloads.
- [x] **Live Upload & Download Throughput Sparkline Chart**:
  - Render a real-time rolling 60-second bandwidth chart (upload vs. download throughput curves in `KB/s` and `MB/s`) in the desktop telemetry panel and web app status bar.

### 3. Streaming Transfers, LAN Clipboard & Configuration Persistence
- [x] **HTTP Byte-Range Support (`206 Partial Content`)**:
  - Parse `Range: bytes=<start>-<end>` headers in `/api/view` and `/api/download` (`src/server.rs`).
  - Enable instant timeline seeking on large in-app video (`.mp4`, `.mkv`, `.webm`) and audio files without waiting for the entire file to buffer, and support resumable downloads.
- [x] **Zero-Buffer Streaming ZIP Generation**:
  - Stream ZIP entries directly to the HTTP response body using an async pipe instead of buffering inside `Cursor<Vec<u8>>`, removing the `512 MB` in-memory ZIP limit (`MAX_ZIP_SOURCE_BYTES`).
- [x] **Instant LAN Clipboard & Bidirectional Text Scratchpad**:
  - Add a lightweight **Scratchpad** modal in both the desktop app and web app (`GET /api/clipboard`, `POST /api/clipboard`) for instant sharing of URLs, code snippets, or text notes between host and connected devices.
- [x] **Configuration Persistence & Available Disk Space Indicator**:
  - [x] Automatically save and restore user preferences (Shared Folder path, HTTPS Port, Appearance Mode, Language, Speed Limit, and Permissions) across restarts (`config.json`).
  - [x] Display available host disk space in the web app and reject uploads exceeding remaining capacity (`507 Insufficient Storage` guard).

---

## Milestone 2: `v0.3.0` (Public Tunneling, Granular Access Control, ZeroConf & Native Packaging)

### 1. Public Tunneling & Local Network Discovery
- [ ] **One-Click Public Tunneling Integration (Cloudflare Tunnel, ngrok, Pinggy / Bore)**:
  - Add an optional **Public Tunnel** toggle in the desktop app that spawns or connects to `cloudflared` (Cloudflare Quick Tunnels), `ngrok`, or a custom tunnel provider.
  - Automatically switch the main hero URL and QR code between LAN-only (`https://192.168.x.x:8787`) and the temporary public tunnel URL (`https://*.trycloudflare.com` / `https://*.ngrok-free.app`) for sharing files beyond the local Wi-Fi network.
- [ ] **mDNS / Bonjour Broadcast (`xshared.local`)**:
  - Broadcast `_https._tcp.local.` (`xshared.local`) on the local network so browser visitors can open `https://xshared.local:8787` even when DHCP assigns a new LAN IP.
- [ ] **Downloadable Local Root CA Certificate**:
  - Persist a local Root CA certificate and expose a one-click **Download Root CA (`.crt` / `.mobileconfig`)** option so iOS, Android, macOS, and Windows devices can trust `xshared` HTTPS connections permanently with zero browser warning.
- [ ] **Network Interface Selector**:
  - Allow choosing a specific network adapter (Wi-Fi, Ethernet, Tailscale/WireGuard VPN, or Hotspot) when multiple LAN interfaces are active.

### 2. Granular Permissions & Client Session Management
- [ ] **Permission Presets in Configuration Modal**:
  - **Read-Only Mode**: Allow visitors to browse, preview, and download files while disabling `/api/upload` and `/api/mkdir`.
  - **Drop-Box Mode (Upload Only)**: Allow visitors to upload files without listing existing directory contents.
  - **Full Read/Write Mode**: Allow listing, previewing, uploading, creating folders, renaming, and optional deletion.
- [ ] **Connected Devices & Session Inspector**:
  - Display active connected client IPs and User-Agents in the desktop app, with a one-click **Revoke / Disconnect** button per session.
- [ ] **One-Time / Expiring Share Links**:
  - Generate time-limited or single-download token URLs (`/s/<token>`) for sharing a specific file or subfolder.

### 3. Power-User Web Operations & Native OS Bundles
- [ ] **In-App File Rename, Move & Keyboard Shortcuts**:
  - Add `POST /api/rename` and `POST /api/move` endpoints (gated by host permission) plus keyboard shortcuts (`Ctrl/Cmd + A`, `Delete / Backspace`, `Space` for quick preview, and `/` to focus search).
- [ ] **In-App Markdown & Syntax-Highlighted Code Preview**:
  - Render `.md` files with formatted Markdown preview and add line numbers to source code previews inside `#preview-dialog`.
- [ ] **System Tray / macOS Menu Bar Mode & Virtual Mounts**:
  - Allow minimizing `xshared` to the macOS Menu Bar or Windows/Linux System Tray, and support sharing multiple local folders simultaneously as top-level virtual directories.
- [ ] **Native OS Bundles in GitHub Releases**:
  - Package `xshared.app` / `.dmg` for macOS (double-clickable from Finder without `chmod +x`), `.msi` installer for Windows, and `.AppImage` / `.deb` packages for Linux alongside the raw portable binaries.
