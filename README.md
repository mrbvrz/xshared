<p align="center">
  <img src="assets/icons/app-icon.svg" width="96" height="96" alt="xshared app icon">
</p>

<h1 align="center">xshared</h1>

<p align="center">
  <strong>Portable Cross-Platform HTTPS LAN File &amp; Folder Sharing Board</strong><br>
  Built with Rust (<code>eframe</code> / <code>egui</code> + <code>axum</code> + <code>rustls</code>) and styled with <strong>Cukup Themes</strong>.
</p>

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#cli--headless-mode">CLI &amp; Headless Mode</a> ·
  <a href="#building-from-source">Build from Source</a> ·
  <a href="#api-endpoints">API Reference</a> ·
  <a href="SECURITY.md">Security</a> ·
  <a href="TODO.md">Roadmap &amp; TODO</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

---

## Overview

**xshared** turns any local folder on your computer (defaulting to `Downloads`) into an encrypted **HTTPS** file board accessible from any browser on the same Wi-Fi or LAN. It ships as a **single self-contained portable binary** with zero external asset files required at runtime: the variable font (**Uncut Sans**), **Tabler Icons**, application icons, and the web application are embedded directly inside the executable.

---

## Screenshots

### Desktop Application
<p align="center">
  <img src="assets/screenshots/desktop-app.png" width="520" alt="xshared Desktop Application">
</p>

### Web Application
<p align="center">
  <img src="assets/screenshots/web-app.png" width="100%" alt="xshared Full-Width Web Application">
</p>

---

## Features

### Desktop Application (`eframe` / `egui`)
- **Single-File Portable Executable**: Runs directly on macOS, Windows, and Linux without an installer or external runtime assets.
- **Default HTTPS with Automatic HTTP Redirect**: Generates an on-the-fly self-signed TLS certificate (`rcgen` + `rustls`) for localhost and your active LAN IP. Plain HTTP requests on the same port are automatically detected via first-byte TLS handshake inspection (`0x16`) and redirected (`307 Temporary Redirect`) to `https://`.
- **Instant QR Code & Copy Link**: Displays a scannable QR code on the main card so phones and tablets can open the LAN board immediately, paired with an inline copy button that morphs into a green checkmark on click.
- **Live Server Uptime & Quit Protection**: Shows a live `HH:MM:SS` uptime counter while running and displays a blurred confirmation modal if you attempt to close the app while the server is active.
- **Separate Native OS Activity Log Window**: View and clear real-time network events (`UPLOAD`, `DOWNLOAD`, `DOWNLOAD-ZIP`, `VIEW`, `MKDIR`, `DELETE`, `AUTH`, `AUTH-FAIL`) in a dedicated resizable OS viewport.
- **Bandwidth Speed Limiter**: Throttle upload and download transfer speeds to a custom `KB/s` or `MB/s` cap in real time, with a live status bar gauge indicator.
- **Global Blurred Modal Backdrop**: Custom box-blurred viewport background behind Configuration, About, and Quit Confirmation modals.

### Web Application (Full-Width, Mobile-First)
- **Full-Width Mobile-First Layout**: Adapts from touch-friendly stacked cards on mobile screens to a full-width multi-column data table on tablets and desktops.
- **In-App File Preview Viewer**: Preview files directly inside the web app without leaving the page:
  - **PDF Documents**: Embedded in-app PDF viewer.
  - **Images** (`png`, `jpg`, `jpeg`, `gif`, `webp`, `svg`, `avif`, `bmp`, `ico`): High-resolution viewer with click-to-zoom toggle.
  - **Audio Player** (`mp3`, `flac`, `wav`, `ogg`, `m4a`, `aac`): Custom in-app audio player with play/pause, interactive seek bar, and `MM:SS` timer.
  - **Video Player** (`mp4`, `webm`, `mov`, `mkv`): Native HTML5 in-app video playback.
  - **Code & Text** (`txt`, `md`, `rs`, `js`, `ts`, `py`, `go`, `json`, `toml`, `yaml`, `html`, `css`, `sh`, `log`, `csv`): In-app formatted text/code reader.
- **Google-Drive-Style In-App Download & Zipping Transfer Tray**:
  - Tracks single-file downloads and folder/multi-item ZIP archives inside an in-app floating transfer tray.
  - Displays **"Compressing ZIP archive..."** while the server builds the ZIP, then transitions to real-time **`0% -> 100%` byte progress (`X MB / Y MB`)** and triggers the browser's native file save dialog only when the transfer completes.
- **Multiple Select & Batch Actions**:
  - Select individual items, use `Shift + Click` for range selection, or toggle **Select All** (with `:indeterminate` state support).
  - Download multiple selected files and folders together as a single `.zip` archive (`POST /api/zip-multi`) or batch-delete selected items when deletion is permitted.
- **Drag-and-Drop Multi-File Upload & Folder Creation**: Upload multiple files with a live progress bar or create new subdirectories inside the active path.
- **Cukup Themes & Bilingual UI**: Switch between **System**, **Dark (Cukup Kopi)**, and **Light (Cukup Terang)** appearance modes, and toggle between **English** (default) and **Bahasa Indonesia** in both desktop and web apps.

---

## Quick Start

Download the prebuilt portable executable for your operating system from the [GitHub Releases](https://github.com/mrbvrz/xshared/releases) page:

| Operating System | Architecture | Release Binary Name |
|---|---|---|
| **macOS** (Apple Silicon M1/M2/M3/M4) | `aarch64` (`arm64`) | `xshared-macos-arm64` |
| **macOS** (Intel) | `x86_64` | `xshared-macos-x86_64` |
| **Windows** (64-bit PC) | `x86_64` | `xshared-windows-x86_64.exe` |
| **Windows** (ARM64) | `aarch64` | `xshared-windows-arm64.exe` |
| **Linux** (64-bit) | `x86_64` | `xshared-linux-x86_64` |

### 1. macOS (`xshared-macos-arm64` / `xshared-macos-x86_64`)

When a raw binary is downloaded via a web browser, macOS removes the executable bit (`+x`) and attaches a Gatekeeper quarantine flag (`com.apple.quarantine`). Run the following commands once in **Terminal**:

```bash
cd ~/Downloads

# 1. Grant execute permission and clear macOS quarantine attribute
chmod +x xshared-macos-arm64
xattr -d com.apple.quarantine xshared-macos-arm64 2>/dev/null || true

# 2. Launch the desktop app
./xshared-macos-arm64
```

*(Optional)* Install globally so you can launch `xshared` from anywhere:
```bash
sudo mv xshared-macos-arm64 /usr/local/bin/xshared
xshared
```

### 2. Windows (`xshared-windows-x86_64.exe` / `xshared-windows-arm64.exe`)

- **GUI Mode (Double-Click)**:
  1. Download `xshared-windows-x86_64.exe` (or `xshared-windows-arm64.exe`).
  2. Double-click the `.exe` file to launch the desktop app directly (no installation required).
  3. If **Windows Defender SmartScreen** displays *"Windows protected your PC"*, click **More info** -> **Run anyway**.
  4. When **Windows Defender Firewall** prompts for network access, check **Private networks** and click **Allow access** so other devices on your Wi-Fi/LAN can connect.

- **PowerShell / Command Prompt**:
  ```powershell
  cd $HOME\Downloads

  # Launch desktop GUI
  .\xshared-windows-x86_64.exe

  # Or run in headless mode sharing a specific folder
  .\xshared-windows-x86_64.exe --headless --dir "C:\Users\Public\Downloads" --port 8787
  ```

### 3. Linux (`xshared-linux-x86_64`)

Open a terminal in the folder where you downloaded `xshared-linux-x86_64`, grant execute permission, and run it:

```bash
cd ~/Downloads

# 1. Grant execute permission
chmod +x xshared-linux-x86_64

# 2. Launch the desktop app (X11 / Wayland)
./xshared-linux-x86_64
```

*(Optional)* Install to `/usr/local/bin` or `~/.local/bin`:
```bash
sudo mv xshared-linux-x86_64 /usr/local/bin/xshared
xshared
```

> **Linux Firewall Note**: If `ufw` or `firewalld` is active on your Linux machine, allow incoming connections on your chosen port (default `8787/tcp`):
> ```bash
> sudo ufw allow 8787/tcp
> ```

---

### Default Behavior on Startup
By default, `xshared`:
1. Shares your system `Downloads` folder.
2. Binds to port `8787` (or the next available port in `8787..8887`).
3. Starts the HTTPS server immediately at `https://<YOUR_LAN_IP>:8787`.

> **Note on Self-Signed HTTPS Certificates**: Because `xshared` generates a local self-signed TLS certificate for your LAN IP on startup, your browser will show a standard local certificate warning on first visit. Choose **Advanced -> Proceed** to open the encrypted LAN board.

---

## CLI & Headless Mode

`xshared` can also run as a headless CLI server on machines or servers without a desktop display:

```bash
# Run in headless HTTPS mode sharing a specific directory on port 9000
./xshared --headless --dir /path/to/folder --port 9000

# Enable password protection and allow browser visitors to delete files
./xshared --headless --dir /path/to/folder --port 8787 --password "my-secret" --allow-delete

# Regenerate cross-platform application icon assets (.svg, .png, .icns, .ico)
./xshared --generate-icons
```

| Flag | Description | Default |
|---|---|---|
| `--headless` | Run the HTTPS server in terminal mode without launching the GUI | `false` |
| `--dir <PATH>` | Path to the local directory to share | System `Downloads` folder |
| `--port <PORT>` | TCP port for the HTTPS (and auto-redirected HTTP) listener | `8787` |
| `--password <STR>` | Require a password before browser visitors can view or transfer files | Disabled |
| `--allow-delete` | Allow authenticated browser visitors to delete files and folders | `false` |
| `--portable-config` | Store and load settings from `xshared.json` next to the executable instead of OS config dir | `false` |
| `--generate-icons` | Generate `.svg`, `.png`, `.icns`, and `.ico` icon assets in `assets/icons/` | `false` |

---

## Building from Source

### Prerequisites
- **Rust** `1.80+` (`rustup` stable toolchain)
- **Linux only** (system development headers for `eframe` / `rfd`):
  ```bash
  sudo apt-get update
  sudo apt-get install -y libgtk-3-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libssl-dev
  ```

### Compile Optimized Portable Binary
```bash
git clone https://github.com/mrbvrz/xshared.git
cd xshared
cargo build --release
```

The single-file portable binary will be generated at:
- **macOS / Linux**: `target/release/xshared`
- **Windows**: `target\release\xshared.exe`

The release profile in `Cargo.toml` is preconfigured with `opt-level = "z"`, full LTO (`lto = true`), `codegen-units = 1`, `panic = "abort"`, and symbol stripping (`strip = true`) for a compact standalone executable (~6.2 MB).

---

## API Endpoints

All endpoints are served over HTTPS on the active port:

| Method | Path | Description |
|---|---|---|
| `GET` | `/` | Serves the embedded full-width mobile-first web application |
| `POST` | `/api/login` | Authenticates password and sets `HttpOnly; Secure; SameSite=Strict` session cookie |
| `POST` | `/api/logout` | Invalidates the active session token and clears the session cookie |
| `GET` | `/api/list?path=<rel>` | Lists folders and files inside the relative directory path (plus `free_disk_bytes`) |
| `GET` | `/api/stats` | Returns live upload/download transfer rates (`KB/s`), speed limit, `connected_visitors`, and `free_disk_bytes` |
| `GET` | `/api/events` | Server-Sent Events (SSE) stream for real-time connected visitor counts and live `fs_change` directory auto-sync |
| `GET` | `/api/clipboard` | Retrieves the shared bidirectional LAN text scratchpad content and timestamp |
| `POST` | `/api/clipboard` | Updates the shared LAN text scratchpad (`{ "text": "..." }`, up to 256 KB) |
| `GET` | `/api/qr?url=<https_url>` | Renders a crisp SVG QR code for the given LAN URL |
| `POST` | `/api/upload?path=<rel>` | Streams multipart file and recursive folder uploads with `507 Insufficient Storage` guard and speed throttling |
| `POST` | `/api/mkdir` | Creates a new subdirectory inside the current relative path |
| `GET` | `/api/view?path=<rel>` | Streams a file inline for in-app preview with HTTP `206 Partial Content` byte-range seeking and CSP sandbox protection |
| `GET` | `/api/thumb?path=<rel>` | Serves on-demand image previews or lightweight SVG poster thumbnails for Tile View |
| `GET` | `/api/download?path=<rel>` | Streams a file as an attachment with HTTP `206 Partial Content` byte-range resume, `Content-Length`, and speed throttling |
| `GET` | `/api/zip?path=<rel>` | Compresses a directory into a `.zip` archive via zero-RAM-buffer temp-file streaming with exact `Content-Length` |
| `POST` | `/api/zip-multi` | Compresses multiple selected files/folders (`{ "paths": [...] }`) into a single streamed `.zip` |
| `DELETE` | `/api/delete?path=<rel>` | Deletes a file or folder (requires `allow_delete` enabled on the host) |

---

## License

Released under the [MIT License](LICENSE).
