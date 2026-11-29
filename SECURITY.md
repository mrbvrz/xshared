# Security Policy

## Supported Versions

| Version | Supported |
|---|---|
| `0.3.x` | Yes |
| `0.2.x` | Security fixes only |
| `0.1.x` | No |

## Security Architecture

**xshared** is designed for local network (LAN / Wi-Fi) and optional tunneled file sharing and includes built-in defenses against common web and filesystem vulnerabilities:

1. **Transport Encryption & Persistent Local Root CA (HTTPS by Default)**:
   - On startup, `xshared` loads or generates a persistent local Root CA (`root-ca.pem` and `root-ca-key.pem` in the config directory) and signs a fresh leaf TLS certificate (`rcgen` + `rustls`) with Subject Alternative Names for `localhost`, `127.0.0.1`, `xshared.local`, and all detected local IPv4 adapters.
   - Plain HTTP connections on the same port are detected via first-byte TLS record inspection (`0x16`) and redirected to `https://` via `307 Temporary Redirect`.
   - Clients can download the Root CA (`GET /api/ca.crt`) or Apple `.mobileconfig` profile (`GET /api/ca.mobileconfig`) to trust local HTTPS without self-signed warnings.
2. **Filesystem Sandbox & Symlink Protection**:
   - Relative paths and recursive folder upload paths (`sanitize_subpath` / `sanitize_relative_upload_path`) are validated component-by-component, rejecting `..` (`ParentDir`), root prefixes, and drive prefixes.
   - Every resolved target path and parent path is canonicalized and verified to reside within the canonical shared root directory (`resolve_safe_path`).
   - Symbolic links are ignored during directory listing (`api_list`) and ZIP archiving (`add_path_to_zip`), and refused during deletion (`api_delete`) so symlinks cannot be used to read or delete files outside the shared folder.
3. **Stored XSS Prevention on Inline Previews & Thumbnails (`/api/view`, `/api/thumb`)**:
   - Uploaded HTML, XHTML, and XML files viewed inline are forced to `Content-Type: text/plain; charset=utf-8` with `X-Content-Type-Options: nosniff`.
   - Non-PDF inline responses and thumbnail previews carry `Content-Security-Policy: sandbox; default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'` so untrusted files (including SVG files) cannot execute scripts in the application origin.
4. **Authentication, Access Presets & Session Revocation**:
   - Password verification uses constant-time byte comparison (`constant_time_eq`) and enforces a `600ms` delay on failed attempts.
   - Session tokens use 256 bits of UUIDv4 entropy, are capped at 128 concurrent sessions, and are cleared whenever server configuration changes.
   - Session cookies are issued with `HttpOnly; Secure; SameSite=Strict` and enforce authentication across all file, thumbnail, clipboard, and Server-Sent Events (`/api/events`) endpoints.
   - Granular host **Access Presets** (`read_write`, `read_only`, `drop_box`) and `allow_delete` are enforced at the HTTP layer (`403 Forbidden`), alongside per-client session revocation and IP blocking (`POST /api/sessions/revoke`) which blocks `GET /` and API/SSE access with HTTP `403`.
5. **Resource, Storage & DoS Protections**:
   - **Zero-RAM-Buffer Streaming ZIP Archives**: Directory (`/api/zip`) and multi-item (`/api/zip-multi`) ZIP downloads stream directly through an unlinked temporary file (`TempZipFileReader` with automatic drop cleanup) rather than buffering archives in RAM, preventing Out-Of-Memory (OOM) exhaustion on large multi-gigabyte folders.
   - **Host Disk Space Guard (`507 Insufficient Storage`)**: Upload streams verify available host disk space before and during multipart transfers, enforcing a `16 MB` safety reserve (`MIN_FREE_DISK_RESERVE_BYTES`) and automatically unlinking partial destination files on interruption or storage exhaustion.
   - **Bounded LAN Scratchpad**: The shared LAN clipboard (`POST /api/clipboard`) enforces a strict `256 KB` payload cap (`MAX_CLIPBOARD_BYTES`).

## Reporting a Vulnerability

If you discover a security vulnerability in **xshared**, please report it through [GitHub Security Advisories](https://github.com/mrbvrz/xshared/security/advisories) or open a private issue on the repository rather than disclosing exploit details publicly until a fix is released.
