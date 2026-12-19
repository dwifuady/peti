use aws_sdk_s3::Client;

use crate::s3::{S3Error, head_object, map_s3_error};

pub const IMAGE_PREVIEW_CAP_BYTES: u64 = 10 * 1024 * 1024;
pub const PDF_PREVIEW_CAP_BYTES: u64 = 20 * 1024 * 1024;
pub const TEXT_PREVIEW_CAP_BYTES: u64 = 256 * 1024;
pub const TABLE_PREVIEW_CAP_BYTES: u64 = 512 * 1024;
pub const TABLE_MAX_ROWS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableFormat {
    Csv,
    Tsv,
    Jsonl,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewKind {
    Image { mime: String },
    Pdf,
    Text { language: String },
    Table { format: TableFormat },
    Binary,
}

impl PreviewKind {
    pub fn max_bytes(&self) -> Option<u64> {
        match self {
            Self::Image { .. } => Some(IMAGE_PREVIEW_CAP_BYTES),
            Self::Pdf => Some(PDF_PREVIEW_CAP_BYTES),
            Self::Text { .. } => Some(TEXT_PREVIEW_CAP_BYTES),
            Self::Table { .. } => Some(TABLE_PREVIEW_CAP_BYTES),
            Self::Binary => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum PreviewData {
    Image {
        bytes: Vec<u8>,
        content_type: String,
        total_size: u64,
        truncated: bool,
    },
    Pdf {
        bytes: Vec<u8>,
        total_size: u64,
        truncated: bool,
    },
    Text {
        language: String,
        content: String,
        truncated: bool,
        total_size: u64,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
        truncated: bool,
        total_size: u64,
        raw_text: String,
    },
    BinarySummary {
        content_type: String,
        size: u64,
        etag: Option<String>,
        reason: String,
    },
}

pub fn detect_preview_kind(key: &str, content_type: Option<&str>) -> PreviewKind {
    let ext = key
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    let mime = content_type
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    match ext.as_str() {
        "png" => {
            return PreviewKind::Image {
                mime: "image/png".to_string(),
            };
        }
        "jpg" | "jpeg" => {
            return PreviewKind::Image {
                mime: "image/jpeg".to_string(),
            };
        }
        "gif" => {
            return PreviewKind::Image {
                mime: "image/gif".to_string(),
            };
        }
        "webp" => {
            return PreviewKind::Image {
                mime: "image/webp".to_string(),
            };
        }
        "bmp" => {
            return PreviewKind::Image {
                mime: "image/bmp".to_string(),
            };
        }
        "ico" => {
            return PreviewKind::Image {
                mime: "image/x-icon".to_string(),
            };
        }
        "svg" => {
            return PreviewKind::Image {
                mime: "image/svg+xml".to_string(),
            };
        }
        "pdf" => return PreviewKind::Pdf,
        "csv" => {
            return PreviewKind::Table {
                format: TableFormat::Csv,
            };
        }
        "tsv" => {
            return PreviewKind::Table {
                format: TableFormat::Tsv,
            };
        }
        "jsonl" | "ndjson" => {
            return PreviewKind::Table {
                format: TableFormat::Jsonl,
            };
        }
        "json" => {
            return PreviewKind::Text {
                language: "json".to_string(),
            };
        }
        "yaml" | "yml" => {
            return PreviewKind::Text {
                language: "yaml".to_string(),
            };
        }
        "xml" => {
            return PreviewKind::Text {
                language: "xml".to_string(),
            };
        }
        "sql" => {
            return PreviewKind::Text {
                language: "sql".to_string(),
            };
        }
        "md" | "markdown" => {
            return PreviewKind::Text {
                language: "markdown".to_string(),
            };
        }
        "txt" | "log" | "env" => {
            return PreviewKind::Text {
                language: "text".to_string(),
            };
        }
        "toml" => {
            return PreviewKind::Text {
                language: "toml".to_string(),
            };
        }
        "ini" | "cfg" | "conf" => {
            return PreviewKind::Text {
                language: "ini".to_string(),
            };
        }
        "sh" | "bash" => {
            return PreviewKind::Text {
                language: "bash".to_string(),
            };
        }
        "ps1" => {
            return PreviewKind::Text {
                language: "powershell".to_string(),
            };
        }
        "rs" => {
            return PreviewKind::Text {
                language: "rust".to_string(),
            };
        }
        "js" | "mjs" | "cjs" => {
            return PreviewKind::Text {
                language: "javascript".to_string(),
            };
        }
        "ts" | "tsx" => {
            return PreviewKind::Text {
                language: "typescript".to_string(),
            };
        }
        "py" => {
            return PreviewKind::Text {
                language: "python".to_string(),
            };
        }
        "html" | "htm" => {
            return PreviewKind::Text {
                language: "html".to_string(),
            };
        }
        "css" => {
            return PreviewKind::Text {
                language: "css".to_string(),
            };
        }
        _ => {}
    }

    if mime == "application/pdf" {
        PreviewKind::Pdf
    } else if mime.starts_with("image/") {
        PreviewKind::Image { mime }
    } else if mime == "text/csv" {
        PreviewKind::Table {
            format: TableFormat::Csv,
        }
    } else if mime == "text/tab-separated-values" {
        PreviewKind::Table {
            format: TableFormat::Tsv,
        }
    } else if mime == "application/x-ndjson" || mime == "application/jsonl" {
        PreviewKind::Table {
            format: TableFormat::Jsonl,
        }
    } else if mime == "application/json" {
        PreviewKind::Text {
            language: "json".to_string(),
        }
    } else if mime.starts_with("text/") || mime == "application/xml" {
        PreviewKind::Text {
            language: "text".to_string(),
        }
    } else {
        PreviewKind::Binary
    }
}

pub fn range_header_for_cap(cap: u64, total_size: u64) -> Option<String> {
    if cap == 0 || total_size == 0 {
        return None;
    }
    let end = total_size.min(cap).saturating_sub(1);
    Some(format!("bytes=0-{end}"))
}

pub async fn fetch_object_preview(
    client: &Client,
    bucket: &str,
    key: &str,
) -> Result<PreviewData, S3Error> {
    let head = head_object(client, bucket, key).await?;
    let content_type = head
        .content_type
        .clone()
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let kind = detect_preview_kind(key, head.content_type.as_deref());

    let Some(cap) = kind.max_bytes() else {
        return Ok(PreviewData::BinarySummary {
            content_type,
            size: head.content_length,
            etag: head.etag,
            reason: "Binary or unsupported format — download to inspect.".to_string(),
        });
    };

    // Images & PDFs cannot be decoded meaningfully if truncated; cap before fetching.
    if matches!(kind, PreviewKind::Image { .. } | PreviewKind::Pdf) && head.content_length > cap {
        return Ok(PreviewData::BinarySummary {
            content_type,
            size: head.content_length,
            etag: head.etag,
            reason: format!(
                "Object exceeds inline preview limit ({}). Download to inspect.",
                format_bytes(cap)
            ),
        });
    }

    if head.content_length == 0 {
        return Ok(build_preview_from_bytes(
            &kind,
            &[],
            0,
            &content_type,
            head.etag,
        ));
    }

    let mut req = client.get_object().bucket(bucket).key(key);
    if let Some(range) = range_header_for_cap(cap, head.content_length) {
        req = req.range(range);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| map_s3_error("preview get_object", format!("{e:?}")))?;
    let collected = resp
        .body
        .collect()
        .await
        .map_err(|e| S3Error::Operation(format!("failed to read preview body: {e}")))?;
    let bytes = collected.into_bytes();

    Ok(build_preview_from_bytes(
        &kind,
        &bytes,
        head.content_length,
        &content_type,
        head.etag,
    ))
}

pub fn build_preview_from_bytes(
    kind: &PreviewKind,
    bytes: &[u8],
    total_size: u64,
    content_type: &str,
    etag: Option<String>,
) -> PreviewData {
    let truncated = (bytes.len() as u64) < total_size;
    match kind {
        PreviewKind::Image { mime } => PreviewData::Image {
            bytes: bytes.to_vec(),
            content_type: mime.clone(),
            total_size,
            truncated,
        },
        PreviewKind::Pdf => PreviewData::Pdf {
            bytes: bytes.to_vec(),
            total_size,
            truncated,
        },
        PreviewKind::Text { language } => {
            let raw = String::from_utf8_lossy(bytes).into_owned();
            let content = if language == "json" && !truncated {
                pretty_print_json(&raw)
            } else {
                raw
            };
            PreviewData::Text {
                language: language.clone(),
                content,
                truncated,
                total_size,
            }
        }
        PreviewKind::Table { format } => {
            let raw_text = String::from_utf8_lossy(bytes).into_owned();
            let (headers, rows, rows_truncated) = match format {
                TableFormat::Csv => parse_delimited_table(&raw_text, b',', TABLE_MAX_ROWS),
                TableFormat::Tsv => parse_delimited_table(&raw_text, b'\t', TABLE_MAX_ROWS),
                TableFormat::Jsonl => parse_jsonl_table(&raw_text, TABLE_MAX_ROWS),
            };
            PreviewData::Table {
                headers,
                rows,
                truncated: truncated || rows_truncated,
                total_size,
                raw_text,
            }
        }
        PreviewKind::Binary => PreviewData::BinarySummary {
            content_type: content_type.to_string(),
            size: total_size,
            etag,
            reason: "Binary or unsupported format — download to inspect.".to_string(),
        },
    }
}

pub fn pretty_print_json(raw: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(val) => serde_json::to_string_pretty(&val).unwrap_or_else(|_| raw.to_string()),
        Err(_) => raw.to_string(),
    }
}

pub fn parse_delimited_table(
    text: &str,
    delimiter: u8,
    max_rows: usize,
) -> (Vec<String>, Vec<Vec<String>>, bool) {
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .has_headers(true)
        .from_reader(text.as_bytes());

    let headers: Vec<String> = rdr
        .headers()
        .map(|h| h.iter().map(str::to_string).collect())
        .unwrap_or_default();

    let mut rows = Vec::new();
    let mut truncated = false;
    for rec in rdr.records() {
        let Ok(record) = rec else { continue };
        if rows.len() >= max_rows {
            truncated = true;
            break;
        }
        rows.push(record.iter().map(str::to_string).collect());
    }
    (headers, rows, truncated)
}

pub fn parse_jsonl_table(text: &str, max_rows: usize) -> (Vec<String>, Vec<Vec<String>>, bool) {
    let mut headers: Vec<String> = Vec::new();
    let mut objects: Vec<serde_json::Map<String, serde_json::Value>> = Vec::new();
    let mut truncated = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str(trimmed) else {
            continue;
        };
        if objects.len() >= max_rows {
            truncated = true;
            break;
        }
        for key in map.keys() {
            if !headers.contains(key) {
                headers.push(key.clone());
            }
        }
        objects.push(map);
    }

    let rows = objects
        .into_iter()
        .map(|obj| {
            headers
                .iter()
                .map(|h| match obj.get(h) {
                    None | Some(serde_json::Value::Null) => String::new(),
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                })
                .collect()
        })
        .collect();

    (headers, rows, truncated)
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else if b < TB {
        format!("{:.2} GB", b / GB)
    } else {
        format!("{:.2} TB", b / TB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_preview_kinds_and_range_caps() {
        assert_eq!(
            detect_preview_kind("images/logo.PNG", None),
            PreviewKind::Image {
                mime: "image/png".to_string()
            }
        );
        assert_eq!(detect_preview_kind("docs/spec.pdf", None), PreviewKind::Pdf);
        assert_eq!(
            detect_preview_kind("data/report.csv", None),
            PreviewKind::Table {
                format: TableFormat::Csv
            }
        );
        assert_eq!(
            detect_preview_kind("data/events.jsonl", None),
            PreviewKind::Table {
                format: TableFormat::Jsonl
            }
        );
        assert_eq!(
            detect_preview_kind("cfg/app.json", None),
            PreviewKind::Text {
                language: "json".to_string()
            }
        );
        assert_eq!(
            detect_preview_kind("archive.tar.gz", Some("application/gzip")),
            PreviewKind::Binary
        );

        assert_eq!(
            range_header_for_cap(256 * 1024, 1024),
            Some("bytes=0-1023".to_string())
        );
        assert_eq!(
            range_header_for_cap(256 * 1024, 1_000_000),
            Some("bytes=0-262143".to_string())
        );
        assert_eq!(range_header_for_cap(100, 0), None);
    }

    #[test]
    fn pretty_prints_json_and_parses_tables() {
        let pretty = pretty_print_json(r#"{"b":2,"a":1}"#);
        assert!(pretty.contains('\n'));
        assert!(pretty.contains("\"a\": 1"));

        let csv_text = "id,name,role\n1,Alice,Admin\n2,Bob,Viewer\n";
        let (headers, rows, truncated) = parse_delimited_table(csv_text, b',', 10);
        assert_eq!(headers, vec!["id", "name", "role"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], vec!["1", "Alice", "Admin"]);
        assert!(!truncated);

        let tsv_text = "k\tv\nenv\tprod\n";
        let (h, r, t) = parse_delimited_table(tsv_text, b'\t', 10);
        assert_eq!(h, vec!["k", "v"]);
        assert_eq!(r, vec![vec!["env", "prod"]]);
        assert!(!t);

        let jsonl = r#"{"id":1,"name":"alpha"}
{"id":2,"name":"beta","extra":true}"#;
        let (jh, jr, jt) = parse_jsonl_table(jsonl, 10);
        assert_eq!(jh, vec!["id", "name", "extra"]);
        assert_eq!(jr.len(), 2);
        assert_eq!(jr[0], vec!["1", "alpha", ""]);
        assert_eq!(jr[1], vec!["2", "beta", "true"]);
        assert!(!jt);
    }
}
