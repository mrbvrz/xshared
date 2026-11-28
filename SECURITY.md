# Security Policy

## Supported Versions

| Version | Supported |
|---|---|
| `0.1.x` | Yes |

## Security Architecture

**xshared** is designed for local network (LAN / Wi-Fi) file sharing and includes built-in defenses against common web and filesystem vulnerabilities:

1. **Transport Encryption (HTTPS by Default)**:
   - On server startup, `xshared` generates a fresh self-signed X.509 certificate and private key in memory (`rcgen` + `rustls`) bound to `localhost`, `127.0.0.1`, and the active LAN IPv4 address.
   - Plain HTTP connections on the same port are detected via first-byte TLS record inspection (`0x16`) and redirected to `https://` via `307 Temporary Redirect`.
2. **Filesystem Sandbox & Symlink Protection**:
   - Relative paths are sanitized component-by-component (`sanitize_subpath`), rejecting `..` (`ParentDir`) and drive prefixes.
   - Every resolved target path and parent path is canonicalized and verified to reside within the canonical shared root directory (`resolve_safe_path`).
   - Symbolic links are ignored during directory listing (`api_list`) and ZIP archiving (`add_path_to_zip`), and refused during deletion (`api_delete`) so symlinks cannot be used to read or delete files outside the shared folder.
3. **Stored XSS Prevention on Inline Previews (`/api/view`)**:
   - Uploaded HTML, XHTML, and XML files viewed inline are forced to `Content-Type: text/plain; charset=utf-8` with `X-Content-Type-Options: nosniff`.
   - Non-PDF inline responses carry `Content-Security-Policy: sandbox; default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'` so untrusted files cannot execute scripts in the application origin.
4. **Authentication & Session Hardening**:
   - Password verification uses constant-time byte comparison (`constant_time_eq`) and enforces a `600ms` delay on failed attempts.
   - Session tokens use 256 bits of UUIDv4 entropy, are capped at 128 concurrent sessions, and are cleared whenever server configuration changes.
   - Session cookies are issued with `HttpOnly; Secure; SameSite=Strict`.
5. **Resource & DoS Protections**:
   - In-memory ZIP archive generation enforces a `512 MB` total uncompressed size cap (`MAX_ZIP_SOURCE_BYTES`) and streams file contents via `std::io::copy`.
   - Interrupted multipart uploads automatically unlink partial destination files on error.

## Reporting a Vulnerability

If you discover a security vulnerability in **xshared**, please report it through [GitHub Security Advisories](https://github.com/mrbvrz/xshared/security/advisories) or open a private issue on the repository rather than disclosing exploit details publicly until a fix is released.
