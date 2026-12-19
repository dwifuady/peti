use std::collections::BTreeSet;
use std::path::PathBuf;

use peti_core::auth::SessionCredentialCache;
use peti_core::guardrails::check_mcp_mutation_allowed;
use peti_core::preview::{
    PreviewKind, detect_preview_kind, pretty_print_json, range_header_for_cap,
};
use peti_core::s3::{
    PresignTtl, build_s3_client, delete_object, get_object_tagging, head_object, list_buckets,
    list_objects_v2_page, map_s3_error, presign_get_url,
};
use peti_core::secrets::{SecretStore, space_secret_key};
use peti_core::storage::{Space, Storage};
use peti_core::transfers::{download_object_to_file, upload_local_file};
use serde_json::{Value, json};
use studio_mcp::{ERR_INVALID_PARAMS, tool_error, tool_success, tool_success_text};

use crate::redact::redact_sensitive_text_with_secrets;

pub const DEFAULT_READ_MAX_BYTES: u64 = 256 * 1024;
pub const HARD_READ_MAX_BYTES: u64 = 1024 * 1024;
pub const DEFAULT_PRESIGN_SECONDS: u64 = 3_600;

#[cfg(test)]
pub const TOOL_NAMES: &[&str] = &[
    "list_spaces",
    "list_buckets",
    "list_objects",
    "head_object",
    "read_object",
    "presign_url",
    "upload_file",
    "download_file",
    "delete_object",
];

pub fn list_tool_definitions() -> Value {
    json!({
        "tools": [
            {
                "name": "list_spaces",
                "description": "List all configured Peti S3 Spaces (non-secret metadata only).",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "list_buckets",
                "description": "List S3 buckets for a Space, merged with any configured manual_buckets. Falls back to manual_buckets with a warning if ListBuckets returns AccessDenied.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "space": {
                            "type": "string",
                            "description": "Space ID or case-insensitive Space name."
                        }
                    },
                    "required": ["space"],
                    "additionalProperties": false
                }
            },
            {
                "name": "list_objects",
                "description": "List folders (common prefixes) and objects under a bucket prefix.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "space": { "type": "string", "description": "Space ID or case-insensitive Space name." },
                        "bucket": { "type": "string", "description": "Bucket name." },
                        "prefix": { "type": "string", "description": "Optional object key prefix." },
                        "max_keys": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "Maximum number of keys to return (1-1000)." },
                        "continuation_token": { "type": "string", "description": "Pagination token from a previous list_objects response." }
                    },
                    "required": ["space", "bucket"],
                    "additionalProperties": false
                }
            },
            {
                "name": "head_object",
                "description": "Fetch metadata, headers, and best-effort tags for an S3 object without downloading its body.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "space": { "type": "string", "description": "Space ID or case-insensitive Space name." },
                        "bucket": { "type": "string", "description": "Bucket name." },
                        "key": { "type": "string", "description": "Object key." }
                    },
                    "required": ["space", "bucket", "key"],
                    "additionalProperties": false
                }
            },
            {
                "name": "read_object",
                "description": "Read a range-bounded preview of a text/structured object (default 256 KiB, max 1 MiB). Returns a structured binary_summary for binary, image, or PDF objects.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "space": { "type": "string", "description": "Space ID or case-insensitive Space name." },
                        "bucket": { "type": "string", "description": "Bucket name." },
                        "key": { "type": "string", "description": "Object key." },
                        "max_bytes": { "type": "integer", "minimum": 1, "maximum": 1048576, "description": "Maximum bytes to read (default 262144, hard max 1048576)." }
                    },
                    "required": ["space", "bucket", "key"],
                    "additionalProperties": false
                }
            },
            {
                "name": "presign_url",
                "description": "Generate a SigV4 presigned GET URL for an S3 object (1 to 604800 seconds, default 3600).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "space": { "type": "string", "description": "Space ID or case-insensitive Space name." },
                        "bucket": { "type": "string", "description": "Bucket name." },
                        "key": { "type": "string", "description": "Object key." },
                        "expires_in_seconds": { "type": "integer", "minimum": 1, "maximum": 604800, "description": "URL lifetime in seconds (default 3600)." }
                    },
                    "required": ["space", "bucket", "key"],
                    "additionalProperties": false
                }
            },
            {
                "name": "upload_file",
                "description": "Upload a local file to S3 (multipart >= 8 MiB). Blocked when --read-only is active or the Space is protected.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "space": { "type": "string", "description": "Space ID or case-insensitive Space name." },
                        "bucket": { "type": "string", "description": "Bucket name." },
                        "key": { "type": "string", "description": "Destination S3 object key." },
                        "local_path": { "type": "string", "description": "Absolute or relative path to the local file to upload." }
                    },
                    "required": ["space", "bucket", "key", "local_path"],
                    "additionalProperties": false
                }
            },
            {
                "name": "download_file",
                "description": "Stream an S3 object to a local file via a .part sibling file with atomic rename on completion.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "space": { "type": "string", "description": "Space ID or case-insensitive Space name." },
                        "bucket": { "type": "string", "description": "Bucket name." },
                        "key": { "type": "string", "description": "Object key." },
                        "local_path": { "type": "string", "description": "Destination local file path." },
                        "version_id": { "type": "string", "description": "Optional S3 object version ID." }
                    },
                    "required": ["space", "bucket", "key", "local_path"],
                    "additionalProperties": false
                }
            },
            {
                "name": "delete_object",
                "description": "Delete an S3 object. Blocked when --read-only is active or the Space is protected.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "space": { "type": "string", "description": "Space ID or case-insensitive Space name." },
                        "bucket": { "type": "string", "description": "Bucket name." },
                        "key": { "type": "string", "description": "Object key to delete." }
                    },
                    "required": ["space", "bucket", "key"],
                    "additionalProperties": false
                }
            }
        ]
    })
}

pub struct ToolContext<'a> {
    pub storage: &'a Storage,
    pub secrets: &'a dyn SecretStore,
    pub sessions: &'a SessionCredentialCache,
    pub read_only: bool,
}

impl<'a> ToolContext<'a> {
    fn collect_secrets(&self, space: Option<&Space>) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(space) = space {
            if let Ok(Some(val)) = self.secrets.get_secret(&space_secret_key(&space.id)) {
                out.push(val);
            }
            if let Some(creds) = self.sessions.get(&space.id) {
                out.push(creds.secret_access_key);
                if let Some(tok) = creds.session_token {
                    out.push(tok);
                }
            }
        }
        out
    }

    fn err_redacted(&self, space: Option<&Space>, message: impl Into<String>) -> Value {
        let raw = message.into();
        let secrets = self.collect_secrets(space);
        tool_error(redact_sensitive_text_with_secrets(&raw, &secrets))
    }

    fn ok_redacted(&self, space: Option<&Space>, payload: &Value) -> Value {
        let raw = serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string());
        let secrets = self.collect_secrets(space);
        tool_success_text(redact_sensitive_text_with_secrets(&raw, &secrets))
    }
}

pub async fn dispatch_tool(ctx: &ToolContext<'_>, name: &str, args: Value) -> Result<Value, Value> {
    match name {
        "list_spaces" => Ok(tool_list_spaces(ctx)),
        "list_buckets" => Ok(tool_list_buckets(ctx, &args).await),
        "list_objects" => Ok(tool_list_objects(ctx, &args).await),
        "head_object" => Ok(tool_head_object(ctx, &args).await),
        "read_object" => Ok(tool_read_object(ctx, &args).await),
        "presign_url" => Ok(tool_presign_url(ctx, &args).await),
        "upload_file" => Ok(tool_upload_file(ctx, &args).await),
        "download_file" => Ok(tool_download_file(ctx, &args).await),
        "delete_object" => Ok(tool_delete_object(ctx, &args).await),
        other => Err(json!({
            "code": ERR_INVALID_PARAMS,
            "message": format!("Unknown tool: {other}"),
        })),
    }
}

fn require_str<'a>(args: &'a Value, field: &str) -> Result<&'a str, String> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing or empty required argument '{field}'"))
}

fn optional_str<'a>(args: &'a Value, field: &str) -> Option<&'a str> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn resolve_space(storage: &Storage, selector: &str) -> Result<Space, String> {
    let spaces = storage
        .list_spaces()
        .map_err(|e| format!("failed to list spaces: {e}"))?;
    if let Some(space) = spaces.iter().find(|s| s.id == selector) {
        return Ok(space.clone());
    }
    if let Some(space) = spaces
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(selector))
    {
        return Ok(space.clone());
    }
    Err(format!("space not found: '{selector}'"))
}

fn tool_list_spaces(ctx: &ToolContext<'_>) -> Value {
    let spaces = match ctx.storage.list_spaces() {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, format!("failed to list spaces: {e}")),
    };
    let items: Vec<Value> = spaces
        .into_iter()
        .map(|s| {
            let bookmark_count = ctx
                .storage
                .list_bookmarks(&s.id)
                .map(|b| b.len())
                .unwrap_or(0);
            json!({
                "id": s.id,
                "name": s.name,
                "auth_mode": s.auth_mode.as_str(),
                "region": s.auth_config.region(),
                "endpoint_url": s.auth_config.endpoint_url(),
                "is_protected": s.is_protected,
                "manual_buckets": s.manual_buckets,
                "bookmark_count": bookmark_count,
            })
        })
        .collect();
    ctx.ok_redacted(None, &json!({ "spaces": items }))
}

async fn tool_list_buckets(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space_sel = match require_str(args, "space") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let space = match resolve_space(ctx.storage, space_sel) {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let client = match build_s3_client(&space, ctx.secrets, ctx.sessions).await {
        Ok(c) => c,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };

    let mut merged = BTreeSet::new();
    for b in &space.manual_buckets {
        let trimmed = b.trim();
        if !trimmed.is_empty() {
            merged.insert(trimmed.to_string());
        }
    }

    match list_buckets(&client).await {
        Ok(buckets) => {
            for b in buckets {
                merged.insert(b.name);
            }
            ctx.ok_redacted(
                Some(&space),
                &json!({
                    "space": space.name,
                    "buckets": merged.into_iter().collect::<Vec<_>>(),
                }),
            )
        }
        Err(err) if err.is_access_denied() && !merged.is_empty() => ctx.ok_redacted(
            Some(&space),
            &json!({
                "space": space.name,
                "buckets": merged.into_iter().collect::<Vec<_>>(),
                "warning": "ListBuckets returned AccessDenied; returning configured manual_buckets only.",
            }),
        ),
        Err(err) => ctx.err_redacted(Some(&space), err.to_string()),
    }
}

async fn tool_list_objects(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space_sel = match require_str(args, "space") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let bucket = match require_str(args, "bucket") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let prefix = optional_str(args, "prefix").unwrap_or("");
    let max_keys = match args.get("max_keys") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_i64() {
            Some(n) if (1..=1000).contains(&n) => Some(n as i32),
            _ => return ctx.err_redacted(None, "max_keys must be an integer between 1 and 1000"),
        },
    };
    let continuation_token = optional_str(args, "continuation_token");

    let space = match resolve_space(ctx.storage, space_sel) {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let client = match build_s3_client(&space, ctx.secrets, ctx.sessions).await {
        Ok(c) => c,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };

    let page =
        match list_objects_v2_page(&client, bucket, prefix, max_keys, continuation_token).await {
            Ok(p) => p,
            Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
        };

    let mut folders = Vec::new();
    let mut objects = Vec::new();
    for entry in page.entries {
        if entry.is_folder {
            folders.push(json!({
                "key": entry.key,
                "name": entry.display_name,
            }));
        } else {
            objects.push(json!({
                "key": entry.key,
                "name": entry.display_name,
                "size_bytes": entry.size_bytes,
                "last_modified": entry.last_modified.map(|d| d.to_rfc3339()),
                "storage_class": entry.storage_class,
                "etag": entry.etag,
            }));
        }
    }

    ctx.ok_redacted(
        Some(&space),
        &json!({
            "folders": folders,
            "objects": objects,
            "is_truncated": page.is_truncated,
            "next_continuation_token": page.next_continuation_token,
        }),
    )
}

async fn tool_head_object(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space_sel = match require_str(args, "space") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let bucket = match require_str(args, "bucket") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let key = match require_str(args, "key") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };

    let space = match resolve_space(ctx.storage, space_sel) {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let client = match build_s3_client(&space, ctx.secrets, ctx.sessions).await {
        Ok(c) => c,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };

    let head = match head_object(&client, bucket, key).await {
        Ok(h) => h,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };

    let tags: Vec<Value> = match get_object_tagging(&client, bucket, key).await {
        Ok(list) => list
            .into_iter()
            .map(|t| json!({ "key": t.key, "value": t.value }))
            .collect(),
        Err(_) => Vec::new(),
    };

    ctx.ok_redacted(
        Some(&space),
        &json!({
            "key": head.key,
            "content_type": head.content_type,
            "content_length": head.content_length,
            "last_modified": head.last_modified.map(|d| d.to_rfc3339()),
            "etag": head.etag,
            "storage_class": head.storage_class,
            "metadata": head.metadata,
            "tags": tags,
        }),
    )
}

async fn tool_read_object(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space_sel = match require_str(args, "space") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let bucket = match require_str(args, "bucket") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let key = match require_str(args, "key") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let max_bytes = match args.get("max_bytes") {
        None | Some(Value::Null) => DEFAULT_READ_MAX_BYTES,
        Some(v) => match v.as_u64() {
            Some(n) if n >= 1 => n.min(HARD_READ_MAX_BYTES),
            _ => {
                return ctx.err_redacted(
                    None,
                    format!("max_bytes must be a positive integer (max {HARD_READ_MAX_BYTES})"),
                );
            }
        },
    };

    let space = match resolve_space(ctx.storage, space_sel) {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let client = match build_s3_client(&space, ctx.secrets, ctx.sessions).await {
        Ok(c) => c,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };

    let head = match head_object(&client, bucket, key).await {
        Ok(h) => h,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };
    let content_type = head
        .content_type
        .clone()
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let kind = detect_preview_kind(key, head.content_type.as_deref());

    let is_readable_text = matches!(kind, PreviewKind::Text { .. } | PreviewKind::Table { .. });
    if !is_readable_text {
        let reason = match kind {
            PreviewKind::Image { .. } => {
                "Image object — raw bytes are not returned by read_object. Use download_file to inspect."
            }
            PreviewKind::Pdf => {
                "PDF document — raw bytes are not returned by read_object. Use download_file to inspect."
            }
            _ => {
                "Binary or unsupported format — raw bytes are not returned by read_object. Use download_file to inspect."
            }
        };
        return ctx.ok_redacted(
            Some(&space),
            &json!({
                "kind": "binary_summary",
                "content_type": content_type,
                "size_bytes": head.content_length,
                "etag": head.etag,
                "reason": reason,
            }),
        );
    }

    if head.content_length == 0 {
        return ctx.ok_redacted(
            Some(&space),
            &json!({
                "kind": "text",
                "content": "",
                "truncated": false,
                "total_size": 0,
                "content_type": content_type,
            }),
        );
    }

    let mut req = client.get_object().bucket(bucket).key(key);
    if let Some(range) = range_header_for_cap(max_bytes, head.content_length) {
        req = req.range(range);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return ctx.err_redacted(
                Some(&space),
                map_s3_error("read_object", format!("{e:?}")).to_string(),
            );
        }
    };
    let bytes = match resp.body.collect().await {
        Ok(c) => c.into_bytes(),
        Err(e) => return ctx.err_redacted(Some(&space), format!("failed to read body: {e}")),
    };

    if bytes.contains(&0) {
        return ctx.ok_redacted(
            Some(&space),
            &json!({
                "kind": "binary_summary",
                "content_type": content_type,
                "size_bytes": head.content_length,
                "etag": head.etag,
                "reason": "Object contains binary NUL bytes — raw bytes are not returned. Use download_file to inspect.",
            }),
        );
    }

    let truncated = (bytes.len() as u64) < head.content_length;
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    let is_json = matches!(&kind, PreviewKind::Text { language } if language == "json");
    let content = if is_json && !truncated {
        pretty_print_json(&raw)
    } else {
        raw
    };

    ctx.ok_redacted(
        Some(&space),
        &json!({
            "kind": "text",
            "content": content,
            "truncated": truncated,
            "total_size": head.content_length,
            "content_type": content_type,
        }),
    )
}

async fn tool_presign_url(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space_sel = match require_str(args, "space") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let bucket = match require_str(args, "bucket") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let key = match require_str(args, "key") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let expires_in_seconds = match args.get("expires_in_seconds") {
        None | Some(Value::Null) => DEFAULT_PRESIGN_SECONDS,
        Some(v) => match v.as_u64() {
            Some(s) => s,
            None => {
                return ctx.err_redacted(
                    None,
                    "expires_in_seconds must be an integer between 1 and 604800",
                );
            }
        },
    };
    let ttl = PresignTtl::Seconds(expires_in_seconds);
    if let Err(e) = ttl.try_duration() {
        return ctx.err_redacted(None, e.to_string());
    }

    let space = match resolve_space(ctx.storage, space_sel) {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let client = match build_s3_client(&space, ctx.secrets, ctx.sessions).await {
        Ok(c) => c,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };

    match presign_get_url(&client, bucket, key, ttl).await {
        // Intentionally do NOT redact query token from an explicitly requested presigned URL.
        Ok(url) => tool_success(&json!({
            "url": url,
            "expires_in_seconds": expires_in_seconds,
        })),
        Err(e) => ctx.err_redacted(Some(&space), e.to_string()),
    }
}

async fn tool_upload_file(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space_sel = match require_str(args, "space") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let bucket = match require_str(args, "bucket") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let key = match require_str(args, "key") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let local_path_str = match require_str(args, "local_path") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };

    let space = match resolve_space(ctx.storage, space_sel) {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };

    // Enforce read-only and Protected Space guardrails BEFORE touching S3.
    if let Err(err) = check_mcp_mutation_allowed(&space, ctx.read_only) {
        return ctx.err_redacted(Some(&space), err.to_string());
    }

    let local_path = PathBuf::from(local_path_str);
    if !local_path.is_file() {
        return ctx.err_redacted(
            Some(&space),
            format!("local_path does not exist or is not a file: {local_path_str}"),
        );
    }

    let client = match build_s3_client(&space, ctx.secrets, ctx.sessions).await {
        Ok(c) => c,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };

    match upload_local_file(&client, bucket, key, &local_path, None, |_, _| {}).await {
        Ok(bytes_uploaded) => ctx.ok_redacted(
            Some(&space),
            &json!({
                "space": space.name,
                "bucket": bucket,
                "key": key,
                "local_path": local_path.display().to_string(),
                "bytes_uploaded": bytes_uploaded,
            }),
        ),
        Err(e) => ctx.err_redacted(Some(&space), e.to_string()),
    }
}

async fn tool_download_file(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space_sel = match require_str(args, "space") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let bucket = match require_str(args, "bucket") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let key = match require_str(args, "key") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let local_path_str = match require_str(args, "local_path") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let version_id = optional_str(args, "version_id");

    let space = match resolve_space(ctx.storage, space_sel) {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };

    let client = match build_s3_client(&space, ctx.secrets, ctx.sessions).await {
        Ok(c) => c,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };

    let local_path = PathBuf::from(local_path_str);
    match download_object_to_file(
        &client,
        bucket,
        key,
        &local_path,
        version_id,
        None,
        |_, _| {},
    )
    .await
    {
        Ok(bytes_written) => ctx.ok_redacted(
            Some(&space),
            &json!({
                "local_path": local_path.display().to_string(),
                "bytes_written": bytes_written,
            }),
        ),
        Err(e) => ctx.err_redacted(Some(&space), e.to_string()),
    }
}

async fn tool_delete_object(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space_sel = match require_str(args, "space") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let bucket = match require_str(args, "bucket") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };
    let key = match require_str(args, "key") {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };

    let space = match resolve_space(ctx.storage, space_sel) {
        Ok(s) => s,
        Err(e) => return ctx.err_redacted(None, e),
    };

    // Enforce read-only and Protected Space guardrails BEFORE touching S3.
    if let Err(err) = check_mcp_mutation_allowed(&space, ctx.read_only) {
        return ctx.err_redacted(Some(&space), err.to_string());
    }

    let client = match build_s3_client(&space, ctx.secrets, ctx.sessions).await {
        Ok(c) => c,
        Err(e) => return ctx.err_redacted(Some(&space), e.to_string()),
    };

    match delete_object(&client, bucket, key).await {
        Ok(()) => ctx.ok_redacted(
            Some(&space),
            &json!({
                "deleted": true,
                "space": space.name,
                "bucket": bucket,
                "key": key,
            }),
        ),
        Err(e) => ctx.err_redacted(Some(&space), e.to_string()),
    }
}
