# Peti — Agent Guide

Native Windows Object Storage Explorer for AWS S3 and S3-compatible services, built in
pure Rust with GPUI (`gpui-kit`) on top of `studio-shell` (`v0.1.0`), matching Larik SQL
Studio (`C:\dev\larik-sql-studio`) and KangPos (`C:\dev\kangpos`).

Read `docs/DESIGN.md` first. Core rules:

1. **`peti-core` and `peti-mcp` must have ZERO GPUI dependencies** (`gpui-kit`,
   `studio-shell`, `studio-preview`).
2. **Never store static secret keys or temporary session tokens in SQLite.** Static
   secret keys go exclusively into `SecretStore` (`WindowsCredentialStore` keyed by
   `space:<space_id>:secret_key`). Temporary credentials stay in memory only.
3. **Custom `Debug` on credential structs** must never leak secret keys or session tokens.
4. **Bounded range previews only.** Never download full bodies of large/binary objects
   just to inspect them.
5. **Downloads write to `.part` then rename** atomically on completion.

## Layout

- `crates/peti-core/src/storage.rs` — SQLite schema & CRUD (`spaces`, `bookmarks`,
  `tabs`, `transfer_history`, `app_state`).
- `crates/peti-core/src/secrets.rs` — `SecretStore`, `WindowsCredentialStore`,
  `MemorySecretStore`.
- `crates/peti-core/src/auth/` — `AuthConfig`, `sso.rs` (native OIDC device flow +
  `~/.aws/sso/cache/`), `profile.rs` (CLI profile discovery + refresh command runner),
  `paste.rs` (quick-paste parser), `presets.rs` (S3-compatible provider presets).
- `crates/peti-core/src/guardrails.rs` — `MutationAction`, `ProtectedConfirmation`,
  `check_mcp_mutation_allowed`.
- `crates/peti-core/src/s3.rs` — S3 client factory, core bucket/object ops, `S3Uri`,
  presigned URLs, tags, versions, copy/move.
- `crates/peti-core/src/transfers.rs` — Concurrent `TransferManager` plus reusable
  `upload_local_file` (multipart >= 8 MiB) and `download_object_to_file` (`.part` atomic rename).
- `crates/peti-core/src/preview.rs` — Range-bounded preview fetcher & tabular parser.
- `crates/peti-ui/src/` — GPUI app (`peti`) using `studio-shell`, `studio-preview`,
  and `studio-update` (`settings_page.rs`, `update_banner.rs`, `studio.rs`, etc.).
- `crates/peti-mcp/src/` — Full standalone stdio MCP server (`peti-mcp`, zero GPUI deps):
  `main.rs` (CLI `--read-only`, `--db`/`--state`), `server.rs` (`PetiMcpHandler`),
  `tools.rs` (9 S3 tools with read-only & Protected Space guardrails), `redact.rs`.
- `installer/peti.iss` — Inno Setup installer bundling `peti.exe`, `peti-mcp.exe`, `LICENSE`.
- `.github/workflows/` — `ci.yml` (fmt, clippy `-D warnings`, test) and `release.yml`
  (portable ZIP, Inno installer, `SHA256SUMS.txt`, draft GitHub Release).

## Verification Commands

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
