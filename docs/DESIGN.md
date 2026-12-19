# Peti — Design & Architecture

Peti is a native Windows Object Storage Explorer for AWS S3 and S3-compatible services
(Cloudflare R2, MinIO, LocalStack, Backblaze B2, DigitalOcean Spaces, Wasabi), built in
pure Rust with GPUI (`gpui-kit`) on top of `studio-shell` (`v0.1.0`).

It shares the Arc-style Mica shell, color-coded Spaces rail, rounded canvas, and visual
language of Larik SQL Studio and KangPos.

## Crate Boundaries

- **`crates/peti-core`** — Pure domain & I/O layer with **zero GPUI dependencies**
  (no `gpui-kit`, `studio-shell`, or `studio-preview`):
  - `storage.rs`: SQLite persistence via `rusqlite` (bundled) at
    `%APPDATA%\peti\Peti\data\peti.db`. Stores spaces, bookmarks, tabs, transfer
    history, and UI app state.
  - `secrets.rs`: `SecretStore` trait with `WindowsCredentialStore` (Windows
    Credential Manager via `keyring`) and `MemorySecretStore` for unit tests.
  - `auth/`: Four authentication modes:
    1. `AwsSso`: native IAM Identity Center OIDC device auth (`aws-sdk-ssooidc` +
       `aws-sdk-sso`) with AWS CLI-compatible cache under `~/.aws/sso/cache/`.
    2. `AwsProfile`: `~/.aws/config` & `~/.aws/credentials` discovery, resolution
       via `aws-config`, and optional per-Space refresh command runner.
    3. `TempCredentials`: quick-paste parser supporting bash `export`, PowerShell
       `$env:`, CMD `set`, and INI credentials. Stored strictly in memory.
    4. `StaticKey`: access key + provider preset metadata in SQLite, secret access
       key in Windows Credential Manager only.
  - `guardrails.rs`: `MutationAction`, `ProtectedConfirmation` (exact trimmed Space name
    confirmation for Protected Spaces), and `check_mcp_mutation_allowed(space, read_only)`
    shared with `peti-mcp`.
  - `s3.rs`: `aws-sdk-s3` client factory, bucket & prefix listing (including
    `list_objects_v2_page` with `max_keys` and `S3Error::is_access_denied`), metadata `HEAD`,
    folder creation, single & batch deletion, `S3Uri` helpers, expired-session detection,
    `PresignTtl` + `presign_get_url`, `object_https_url` (virtual-hosted vs path-style
    with RFC 3986 segment encoding), `copy_object`, `move_object`, `get_object_tagging`,
    `list_object_versions`, and `restore_object_version`.
  - `transfers.rs`: Reusable async `upload_local_file` (single `put_object` below 8 MiB,
    multipart upload at/above 8 MiB, abort on cancel/error) and `download_object_to_file`
    (version-aware streaming download to `.part` + atomic rename), used by both the
    concurrent `TransferManager` and `peti-mcp`; recursive upload target flattening
    (`collect_upload_targets`), progress snapshots, cancel/retry, and history recording.
  - `preview.rs`: Safe range-based preview fetcher (`HEAD` + bounded `Range` GET)
    returning typed `PreviewData` (`Image`, `Pdf`, `Text`, `Table`, `BinarySummary`).
- **`crates/peti-ui`** — Desktop GPUI app (`peti`) using `studio-shell` and
  `studio-preview`:
  - `studio.rs`: Arc Mica frame, Spaces rail, Session Expired banner, Buckets &
    Bookmarks drawer (with inline rename/delete/open-in-new-tab), breadcrumb + `s3://`
    path bar, drag-and-drop `ExternalPaths` upload target, multi-select virtualized
    sortable object table (`Shift`/`Ctrl` click, `Ctrl+A`, right-click context menu),
    and collapsible Bottom Transfer Queue.
  - `tabs.rs`: Independent per-tab state persisted per Space in SQLite `tabs`, Arc-styled
    tab bar with `Protected` shield pill, `Ctrl+T` / `Ctrl+W` / `Ctrl+Tab`.
  - `inspector.rs`: Collapsible Right Object Inspector with **Preview** (read-only
    monospaced text view, async `spawn_blocking` PDF rendering, `CopyToClipboard` &
    `OpenExternal`) and **Metadata & Properties** (core properties with copy buttons,
    presigned URL quick pills, `x-amz-meta-*`, async Object Tags, and Object Versions
    with Download & guarded Restore).
  - `confirm_modal.rs`: Strict typed Space-name confirmation for Protected Space
    mutations (Delete, Overwrite, Move, Restore Version) and lightweight delete confirm
    for non-protected Spaces.
  - `presign_modal.rs` & `move_modal.rs`: Dedicated dialogs for SigV4 presigned GET
    URLs (15m/1h/24h/7d) and rename/move with quick destinations from other open tabs.
  - `command_palette.rs`: `Ctrl+K` palette built on `studio_shell::palette` with
    Buckets, Bookmarks, Spaces, and Actions sections.
  - `settings_page.rs`: Full Settings shell (`studio_shell::settings::render_settings_shell`)
    with **Appearance** (`System`/`Dark`/`Light` persisted in `app_state`), **MCP Server**
    (auto-detected `peti-mcp.exe` path, `--read-only` toggle, Claude Code / Cursor / VS Code
    / Codex quick-setup commands, copyable JSON config, exposed tools & guardrail summary),
    **Updates** (version, install kind, auto-check toggle, Check/Download/Install/Cancel),
    and **About** (`render_about_card` with `peti.db` path & "Open folder").
  - `update_banner.rs`: `studio-update` + `studio_shell::update_banner` integration
    targeting `dwifuady/peti` GitHub Releases with SHA-256 verification and Inno Setup
    uninstall key matching `installer/peti.iss`
    (`Software\Microsoft\Windows\CurrentVersion\Uninstall\{C7A9E412-5B3F-48D1-A62E-9F10B8C3D5E2}_is1`).
- **`crates/peti-mcp`** — Full standalone stdio MCP server (`peti-mcp`, zero GPUI deps):
  - `main.rs`: CLI flags `--read-only`, `--db <path>` (alias `--state <path>`),
    `--version`/`-V`, `--help`/`-h`.
  - `server.rs`: `PetiMcpHandler` implementing `studio_mcp::McpHandler` (`name: "peti"`).
  - `tools.rs`: 9 S3 tools with JSON Schemas: `list_spaces`, `list_buckets` (merges
    `manual_buckets` and falls back with a warning on AccessDenied), `list_objects`,
    `head_object` (best-effort tags), `read_object` (range-bounded 256 KiB default /
    1 MiB hard cap, pretty-printed JSON, structured `binary_summary` for binary/image/PDF
    or NUL-containing objects), `presign_url` (`1..=604800`s via `PresignTtl::Seconds`),
    `upload_file` (reuses `upload_local_file`), `download_file` (reuses
    `download_object_to_file`), and `delete_object`. Mutating tools enforce
    `check_mcp_mutation_allowed(&space, read_only)` before touching S3.
  - `redact.rs`: `redact_sensitive_text` & `redact_sensitive_text_with_secrets` scrub
    `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`, `aws_secret_access_key`,
    `aws_session_token`, `secretAccessKey`, `sessionToken`, `X-Amz-Security-Token`, and
    raw secret values from `SecretStore`/session cache across errors and non-presign outputs.
- **Packaging & CI**:
  - `installer/peti.iss`: Inno Setup 6 installer (`AppId={{C7A9E412-5B3F-48D1-A62E-9F10B8C3D5E2}`)
    bundling `peti.exe`, `peti-mcp.exe`, and `LICENSE`, with `/RELAUNCH=1` silent update hook.
  - `.github/workflows/ci.yml`: Windows CI running `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`.
  - `.github/workflows/release.yml`: Tag-triggered (`v*`) release workflow validating
    `Cargo.toml` version, building release binaries, packaging portable ZIP + Inno Setup
    installer + `SHA256SUMS.txt`, and uploading to a draft GitHub Release.

## Security Invariants

1. **No plaintext secrets in SQLite.** Static secret keys are stored solely in Windows
   Credential Manager under `space:<space_id>:secret_key`. Temporary session credentials
   and session tokens live strictly in memory per `space_id`.
2. **Redacted diagnostics.** `TempCredentials` and `SecretValue` types implement custom
   `Debug` that never prints secret access keys or session tokens.
3. **Protected / Read-Only Spaces.** Spaces can be flagged `is_protected` to warn before
   destructive operations (delete, overwrite).
4. **Bounded previews.** Object previews use `HEAD` + `Range: bytes=0-{cap-1}` and never
   download full bodies of large or binary objects automatically.
5. **Safe downloads.** Downloads stream into a `.part` sibling file and atomically
   rename only after the full stream completes without error or cancellation.
6. **Exact session-expiry signaling.** Missing/expired SSO tokens and rejected AWS
   token errors map to `AuthError::SessionExpired` so the UI surfaces a 1-click
   re-authenticate banner.

## Roadmap

- **Phase 1 (MVP)**: Core auth/S3/transfers/preview, Arc Mica shell, Space modal,
  Buckets & Bookmarks drawer, virtualized object browser, Right Inspector, Transfer Queue.
- **Phase 2 (Complete)**: Multi-tab workspace with SQLite persistence, drag-and-drop &
  recursive folder uploads, multi-select (`Shift`/`Ctrl`/`Ctrl+A`) & right-click context
  menu, copy/move/rename, presigned GET & HTTPS URLs, Inspector Metadata/Tags/Versions
  with read-only text & async PDF rendering, Bookmark CRUD, Protected Space typed
  confirmation guardrails, and `Ctrl+K` Command Palette.
- **Phase 3 (Complete)**: Full `peti-mcp` server (9 tools, credential redaction,
  `--read-only` & Protected Space guardrails), Settings shell with MCP setup cards &
  auto-update UI (`studio-update`), Inno Setup installer (`installer/peti.iss`), and
  GitHub Actions CI/Release workflows producing signed SHA-256 checksummed assets.
