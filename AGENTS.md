# Agent & Project Rules (`xshared`)

This document defines mandatory repository rules, Git branching/PR workflows, architectural invariants, and UI/UX standards for **xshared**. Every AI coding agent and contributor operating in this repository MUST follow these rules.

---

## 1. Release-Branch & Feature-PR Workflow (Mandatory)

All feature development for a target milestone version (`v<major>.<minor>.<patch>`, for example `v0.2.0`) MUST follow this hierarchical branching workflow:

1. **Milestone Integration Branch (`vX.Y.Z`)**:
   - Create and maintain a dedicated release integration branch from `main` for the active milestone (for example, `v0.2.0`).
   - Do **not** commit individual feature work directly to `main`, and do **not** push untested multi-feature commits directly onto `v0.2.0`.
2. **Per-Feature / Per-Fix Topic Branches**:
   - For **every single feature or task** listed in `TODO.md`, branch off from the active milestone branch (`v0.2.0`), using the naming convention:
     - `feat/v0.2.0-<short-feature-slug>` (for example, `feat/v0.2.0-app-shell-layout`, `feat/v0.2.0-list-tile-view`, `feat/v0.2.0-spring-motion`, `feat/v0.2.0-live-visitors-sse`, `feat/v0.2.0-throughput-chart`)
     - `fix/v0.2.0-<short-fix-slug>` for bug fixes targeting the milestone.
   - Example command sequence before starting a feature:
     ```bash
     git checkout v0.2.0
     git pull origin v0.2.0
     git checkout -b feat/v0.2.0-<feature-slug>
     ```
3. **Verification Before PR**:
   - Every feature branch must pass:
     - `cargo check` and `cargo build --release` (zero compilation errors or warnings).
     - Web UI static & design verification (`node ~/.gemini/config/plugins/antislop/skills/antislop/scripts/lint.mjs assets/index.html` when available) with `0 FAIL, 0 WARN`.
   - Rebuild the portable binary (`cp target/release/xshared ./xshared-portable`) when verifying end-to-end behavior.
4. **Pull Request & Merge Back into Milestone Branch (`v0.2.0`)**:
   - Push the feature branch to `origin`:
     ```bash
     git push -u origin feat/v0.2.0-<feature-slug>
     ```
   - Open a Pull Request targeting the milestone branch (`--base v0.2.0`) via GitHub CLI (`gh pr create --base v0.2.0 --head feat/v0.2.0-<feature-slug> ...`).
   - Merge the PR into `v0.2.0` (`gh pr merge --squash` or `--merge` and delete the merged topic branch), then update local `v0.2.0` (`git checkout v0.2.0 && git pull origin v0.2.0`) and mark the item `[x]` in `TODO.md` before branching the next feature.
5. **Final Milestone Release to `main`**:
   - Only after **all** locked items for the milestone (`v0.2.0`) in `TODO.md` are completed, verified, and merged into `v0.2.0`:
     - Update `Cargo.toml` version and `CHANGELOG.md`.
     - Open and merge the final release PR from `v0.2.0` into `main` (`gh pr create --base main --head v0.2.0`).
     - Tag the release (`git tag -a v0.2.0 -m "Release v0.2.0"`) and publish the GitHub Release.

---

## 2. Architecture & Design Invariants

- **Single-File Portable Binary**:
  - All fonts (`assets/fonts/*.ttf`), icons (`assets/tabler/*.svg`), and web application assets (`assets/index.html`) MUST be embedded at compile time (`include_bytes!` / `include_str!`). Never introduce external runtime asset file lookups.
- **Cukup Themes & Visual Identity**:
  - Follow [DESIGN.md](DESIGN.md) strictly:
    - Dark mode: **Cukup Kopi** (`#141210` primary background, `#1E1B18` card surface, `#E06D3B` warm terracotta accent).
    - Light mode: **Cukup Terang** (`#F5F0E6` warm cream background, `#EBE4D6` card surface, `#C85A28` terracotta accent).
  - Typography: **Uncut Sans** (`UncutSans-Variable.ttf`).
  - Iconography: Official **Tabler Icons** (`2px` stroke, rounded caps/joins).
- **Bilingual UI (`en` & `id`)**:
  - Every user-facing string in both the desktop app (`src/main.rs`) and web app (`assets/index.html`) must provide English (`en`, default) and Bahasa Indonesia (`id`) translations.
- **Security Invariants (`src/server.rs`)**:
  - Preserve canonical path containment and `symlink_metadata` guards in `resolve_safe_path`, `api_list`, `add_path_to_zip`, and `api_delete`.
  - Never allow inline HTML/SVG execution in `/api/view` (`X-Content-Type-Options: nosniff` + `Content-Security-Policy: sandbox` on non-PDF inline responses).
  - Keep constant-time password comparison and `HttpOnly; Secure; SameSite=Strict` session cookies on `/api/login`.
- **Copywriting & Code Hygiene**:
  - Do not use em dashes in code comments, UI copy, commit messages, or markdown documentation.
