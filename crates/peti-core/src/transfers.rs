use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use aws_sdk_s3::Client;
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart};
use chrono::{DateTime, Utc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::storage::{Storage, TransferHistoryRecord};

pub const MULTIPART_THRESHOLD_BYTES: u64 = 8 * 1024 * 1024;
pub const MULTIPART_PART_SIZE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Upload,
    Download,
}

impl TransferDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferStatus {
    Queued,
    Running,
    Completed,
    Cancelled,
    Failed,
}

impl TransferStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Debug, Clone)]
pub struct TransferItem {
    pub id: String,
    pub space_id: String,
    pub direction: TransferDirection,
    pub bucket: String,
    pub object_key: String,
    pub version_id: Option<String>,
    pub local_path: PathBuf,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub speed_bps: f64,
    pub status: TransferStatus,
    pub error_message: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl TransferItem {
    pub fn percent(&self) -> f32 {
        if self.status == TransferStatus::Completed {
            return 100.0;
        }
        if self.total_bytes == 0 {
            return 0.0;
        }
        ((self.bytes_transferred as f64 / self.total_bytes as f64) * 100.0).clamp(0.0, 100.0) as f32
    }
}

struct TransferInner {
    storage: Storage,
    items: Mutex<Vec<TransferItem>>,
    cancellations: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

#[derive(Clone)]
pub struct TransferManager {
    inner: Arc<TransferInner>,
}

impl TransferManager {
    pub fn new(storage: Storage) -> Self {
        Self {
            inner: Arc::new(TransferInner {
                storage,
                items: Mutex::new(Vec::new()),
                cancellations: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn list_transfers(&self) -> Vec<TransferItem> {
        self.inner.items.lock().unwrap().clone()
    }

    pub fn active_count(&self) -> usize {
        self.inner
            .items
            .lock()
            .unwrap()
            .iter()
            .filter(|t| t.status.is_active())
            .count()
    }

    pub fn cancel(&self, id: &str) {
        if let Some(flag) = self.inner.cancellations.lock().unwrap().get(id) {
            flag.store(true, Ordering::Relaxed);
        }
        let mut items = self.inner.items.lock().unwrap();
        if let Some(item) = items
            .iter_mut()
            .find(|t| t.id == id && t.status.is_active())
        {
            item.status = TransferStatus::Cancelled;
            item.finished_at = Some(Utc::now());
        }
    }

    pub fn clear_completed(&self) {
        let mut items = self.inner.items.lock().unwrap();
        items.retain(|t| t.status.is_active());
    }

    pub fn enqueue_upload(
        &self,
        rt: &tokio::runtime::Handle,
        client: Client,
        space_id: String,
        bucket: String,
        object_key: String,
        local_path: PathBuf,
    ) -> String {
        let id = Uuid::new_v4().to_string();
        let total_bytes = std::fs::metadata(&local_path).map(|m| m.len()).unwrap_or(0);
        let item = TransferItem {
            id: id.clone(),
            space_id,
            direction: TransferDirection::Upload,
            bucket,
            object_key,
            version_id: None,
            local_path,
            bytes_transferred: 0,
            total_bytes,
            speed_bps: 0.0,
            status: TransferStatus::Queued,
            error_message: None,
            started_at: Utc::now(),
            finished_at: None,
        };
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.inner.items.lock().unwrap().insert(0, item.clone());
        self.inner
            .cancellations
            .lock()
            .unwrap()
            .insert(id.clone(), cancel_flag.clone());

        let inner = self.inner.clone();
        rt.spawn(async move {
            run_upload(inner, client, item, cancel_flag).await;
        });
        id
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_download(
        &self,
        rt: &tokio::runtime::Handle,
        client: Client,
        space_id: String,
        bucket: String,
        object_key: String,
        local_path: PathBuf,
        known_size: u64,
    ) -> String {
        self.enqueue_download_version(
            rt, client, space_id, bucket, object_key, local_path, known_size, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_download_version(
        &self,
        rt: &tokio::runtime::Handle,
        client: Client,
        space_id: String,
        bucket: String,
        object_key: String,
        local_path: PathBuf,
        known_size: u64,
        version_id: Option<String>,
    ) -> String {
        let id = Uuid::new_v4().to_string();
        let item = TransferItem {
            id: id.clone(),
            space_id,
            direction: TransferDirection::Download,
            bucket,
            object_key,
            version_id,
            local_path,
            bytes_transferred: 0,
            total_bytes: known_size,
            speed_bps: 0.0,
            status: TransferStatus::Queued,
            error_message: None,
            started_at: Utc::now(),
            finished_at: None,
        };
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.inner.items.lock().unwrap().insert(0, item.clone());
        self.inner
            .cancellations
            .lock()
            .unwrap()
            .insert(id.clone(), cancel_flag.clone());

        let inner = self.inner.clone();
        rt.spawn(async move {
            run_download(inner, client, item, cancel_flag).await;
        });
        id
    }

    pub fn retry(&self, rt: &tokio::runtime::Handle, client: Client, id: &str) -> Option<String> {
        let snapshot = {
            let items = self.inner.items.lock().unwrap();
            items.iter().find(|t| t.id == id).cloned()?
        };
        if snapshot.status.is_active() {
            return None;
        }
        Some(match snapshot.direction {
            TransferDirection::Upload => self.enqueue_upload(
                rt,
                client,
                snapshot.space_id,
                snapshot.bucket,
                snapshot.object_key,
                snapshot.local_path,
            ),
            TransferDirection::Download => self.enqueue_download_version(
                rt,
                client,
                snapshot.space_id,
                snapshot.bucket,
                snapshot.object_key,
                snapshot.local_path,
                snapshot.total_bytes,
                snapshot.version_id,
            ),
        })
    }
}

fn update_item(inner: &TransferInner, id: &str, f: impl FnOnce(&mut TransferItem)) {
    let mut items = inner.items.lock().unwrap();
    if let Some(item) = items.iter_mut().find(|t| t.id == id) {
        f(item);
    }
}

fn finalize_item(
    inner: &TransferInner,
    id: &str,
    status: TransferStatus,
    bytes: u64,
    error: Option<String>,
) {
    let finished_at = Utc::now();
    let record = {
        let mut items = inner.items.lock().unwrap();
        let item = items.iter_mut().find(|t| t.id == id);
        if let Some(it) = item {
            it.status = status;
            it.bytes_transferred = bytes;
            if status == TransferStatus::Completed && it.total_bytes == 0 {
                it.total_bytes = bytes;
            }
            it.speed_bps = 0.0;
            it.error_message = error.clone();
            it.finished_at = Some(finished_at);
            Some(TransferHistoryRecord {
                id: it.id.clone(),
                space_id: it.space_id.clone(),
                direction: it.direction.as_str().to_string(),
                bucket: it.bucket.clone(),
                object_key: it.object_key.clone(),
                local_path: it.local_path.display().to_string(),
                size_bytes: it.total_bytes.max(bytes),
                status: status.as_str().to_string(),
                error_message: error,
                started_at: it.started_at,
                finished_at: Some(finished_at),
            })
        } else {
            None
        }
    };
    inner.cancellations.lock().unwrap().remove(id);
    if let Some(rec) = record {
        let _ = inner.storage.record_transfer(&rec);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectTransferError {
    Cancelled {
        bytes_transferred: u64,
    },
    Failed {
        message: String,
        bytes_transferred: u64,
    },
}

impl std::fmt::Display for DirectTransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled { .. } => write!(f, "transfer cancelled"),
            Self::Failed { message, .. } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for DirectTransferError {}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

/// Upload a local file to S3 using single `put_object` below 8 MiB and multipart upload
/// at or above 8 MiB. Aborts multipart uploads on error or cancellation.
pub async fn upload_local_file(
    client: &Client,
    bucket: &str,
    object_key: &str,
    local_path: &Path,
    cancel: Option<&AtomicBool>,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<u64, DirectTransferError> {
    let meta = tokio::fs::metadata(local_path)
        .await
        .map_err(|e| DirectTransferError::Failed {
            message: e.to_string(),
            bytes_transferred: 0,
        })?;
    let total = meta.len();
    on_progress(0, total);

    if is_cancelled(cancel) {
        return Err(DirectTransferError::Cancelled {
            bytes_transferred: 0,
        });
    }

    if total < MULTIPART_THRESHOLD_BYTES {
        let body =
            ByteStream::from_path(local_path)
                .await
                .map_err(|e| DirectTransferError::Failed {
                    message: e.to_string(),
                    bytes_transferred: 0,
                })?;
        return match client
            .put_object()
            .bucket(bucket)
            .key(object_key)
            .body(body)
            .send()
            .await
        {
            Ok(_) => {
                on_progress(total, total);
                Ok(total)
            }
            Err(e) => {
                if is_cancelled(cancel) {
                    Err(DirectTransferError::Cancelled {
                        bytes_transferred: 0,
                    })
                } else {
                    Err(DirectTransferError::Failed {
                        message: format!("{e}"),
                        bytes_transferred: 0,
                    })
                }
            }
        };
    }

    let create = client
        .create_multipart_upload()
        .bucket(bucket)
        .key(object_key)
        .send()
        .await
        .map_err(|e| DirectTransferError::Failed {
            message: format!("create_multipart_upload failed: {e}"),
            bytes_transferred: 0,
        })?;

    let Some(upload_id) = create.upload_id().map(str::to_string) else {
        return Err(DirectTransferError::Failed {
            message: "missing upload_id".to_string(),
            bytes_transferred: 0,
        });
    };

    let mut file = match tokio::fs::File::open(local_path).await {
        Ok(f) => f,
        Err(e) => {
            let _ = client
                .abort_multipart_upload()
                .bucket(bucket)
                .key(object_key)
                .upload_id(&upload_id)
                .send()
                .await;
            return Err(DirectTransferError::Failed {
                message: e.to_string(),
                bytes_transferred: 0,
            });
        }
    };

    let mut completed_parts = Vec::new();
    let mut part_number: i32 = 1;
    let mut uploaded: u64 = 0;
    let mut buf = vec![0u8; MULTIPART_PART_SIZE_BYTES];

    loop {
        if is_cancelled(cancel) {
            let _ = client
                .abort_multipart_upload()
                .bucket(bucket)
                .key(object_key)
                .upload_id(&upload_id)
                .send()
                .await;
            return Err(DirectTransferError::Cancelled {
                bytes_transferred: uploaded,
            });
        }

        let mut filled = 0usize;
        while filled < buf.len() {
            match file.read(&mut buf[filled..]).await {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) => {
                    let _ = client
                        .abort_multipart_upload()
                        .bucket(bucket)
                        .key(object_key)
                        .upload_id(&upload_id)
                        .send()
                        .await;
                    return Err(DirectTransferError::Failed {
                        message: e.to_string(),
                        bytes_transferred: uploaded,
                    });
                }
            }
        }
        if filled == 0 {
            break;
        }

        let part_bytes = buf[..filled].to_vec();
        match client
            .upload_part()
            .bucket(bucket)
            .key(object_key)
            .upload_id(&upload_id)
            .part_number(part_number)
            .body(ByteStream::from(part_bytes))
            .send()
            .await
        {
            Ok(resp) => {
                let etag = resp.e_tag().map(str::to_string);
                completed_parts.push(
                    CompletedPart::builder()
                        .set_e_tag(etag)
                        .part_number(part_number)
                        .build(),
                );
                uploaded += filled as u64;
                on_progress(uploaded, total);
                part_number += 1;
            }
            Err(e) => {
                let _ = client
                    .abort_multipart_upload()
                    .bucket(bucket)
                    .key(object_key)
                    .upload_id(&upload_id)
                    .send()
                    .await;
                if is_cancelled(cancel) {
                    return Err(DirectTransferError::Cancelled {
                        bytes_transferred: uploaded,
                    });
                }
                return Err(DirectTransferError::Failed {
                    message: format!("upload_part {part_number} failed: {e}"),
                    bytes_transferred: uploaded,
                });
            }
        }
    }

    let complete = CompletedMultipartUpload::builder()
        .set_parts(Some(completed_parts))
        .build();
    match client
        .complete_multipart_upload()
        .bucket(bucket)
        .key(object_key)
        .upload_id(&upload_id)
        .multipart_upload(complete)
        .send()
        .await
    {
        Ok(_) => Ok(uploaded),
        Err(e) => {
            let _ = client
                .abort_multipart_upload()
                .bucket(bucket)
                .key(object_key)
                .upload_id(&upload_id)
                .send()
                .await;
            Err(DirectTransferError::Failed {
                message: format!("complete_multipart_upload failed: {e}"),
                bytes_transferred: uploaded,
            })
        }
    }
}

/// Stream an S3 object to a `.part` sibling file and atomically rename to `local_path`
/// only after the full stream succeeds. Cleans up `.part` on error or cancellation.
pub async fn download_object_to_file(
    client: &Client,
    bucket: &str,
    object_key: &str,
    local_path: &Path,
    version_id: Option<&str>,
    cancel: Option<&AtomicBool>,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<u64, DirectTransferError> {
    if let Some(parent) = local_path.parent()
        && !parent.as_os_str().is_empty()
    {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| DirectTransferError::Failed {
                message: e.to_string(),
                bytes_transferred: 0,
            })?;
    }

    let part_path = {
        let mut s = local_path.as_os_str().to_os_string();
        s.push(".part");
        PathBuf::from(s)
    };

    let mut req = client.get_object().bucket(bucket).key(object_key);
    if let Some(vid) = version_id.filter(|v| !v.is_empty()) {
        req = req.version_id(vid);
    }
    let resp = req.send().await.map_err(|e| DirectTransferError::Failed {
        message: format!("{e}"),
        bytes_transferred: 0,
    })?;

    let total_len = resp
        .content_length()
        .and_then(|len| (len >= 0).then_some(len as u64));
    if total_len.is_some() {
        on_progress(0, total_len);
    }

    let mut file =
        tokio::fs::File::create(&part_path)
            .await
            .map_err(|e| DirectTransferError::Failed {
                message: e.to_string(),
                bytes_transferred: 0,
            })?;

    let mut body = resp.body;
    let mut downloaded: u64 = 0;

    loop {
        if is_cancelled(cancel) {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(DirectTransferError::Cancelled {
                bytes_transferred: downloaded,
            });
        }
        match body.next().await {
            Some(Ok(chunk)) => {
                if let Err(e) = file.write_all(&chunk).await {
                    drop(file);
                    let _ = tokio::fs::remove_file(&part_path).await;
                    return Err(DirectTransferError::Failed {
                        message: e.to_string(),
                        bytes_transferred: downloaded,
                    });
                }
                downloaded += chunk.len() as u64;
                on_progress(downloaded, total_len);
            }
            Some(Err(e)) => {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(DirectTransferError::Failed {
                    message: e.to_string(),
                    bytes_transferred: downloaded,
                });
            }
            None => break,
        }
    }

    if let Err(e) = file.flush().await {
        drop(file);
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(DirectTransferError::Failed {
            message: e.to_string(),
            bytes_transferred: downloaded,
        });
    }
    drop(file);

    // Atomic rename on completion (remove existing target on Windows first if needed).
    if tokio::fs::try_exists(local_path).await.unwrap_or(false) {
        let _ = tokio::fs::remove_file(local_path).await;
    }
    if let Err(e) = tokio::fs::rename(&part_path, local_path).await {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(DirectTransferError::Failed {
            message: format!("failed to finalize downloaded file: {e}"),
            bytes_transferred: downloaded,
        });
    }

    Ok(downloaded)
}

async fn run_upload(
    inner: Arc<TransferInner>,
    client: Client,
    item: TransferItem,
    cancel: Arc<AtomicBool>,
) {
    let id = &item.id;
    let started = Instant::now();
    update_item(&inner, id, |it| it.status = TransferStatus::Running);

    match upload_local_file(
        &client,
        &item.bucket,
        &item.object_key,
        &item.local_path,
        Some(&cancel),
        |uploaded, total| {
            let elapsed = started.elapsed().as_secs_f64().max(0.001);
            update_item(&inner, id, |it| {
                it.total_bytes = total;
                it.bytes_transferred = uploaded;
                if uploaded > 0 {
                    it.speed_bps = uploaded as f64 / elapsed;
                }
            });
        },
    )
    .await
    {
        Ok(bytes) => finalize_item(&inner, id, TransferStatus::Completed, bytes, None),
        Err(DirectTransferError::Cancelled { bytes_transferred }) => finalize_item(
            &inner,
            id,
            TransferStatus::Cancelled,
            bytes_transferred,
            None,
        ),
        Err(DirectTransferError::Failed {
            message,
            bytes_transferred,
        }) => finalize_item(
            &inner,
            id,
            TransferStatus::Failed,
            bytes_transferred,
            Some(message),
        ),
    }
}

async fn run_download(
    inner: Arc<TransferInner>,
    client: Client,
    item: TransferItem,
    cancel: Arc<AtomicBool>,
) {
    let id = &item.id;
    let started = Instant::now();
    update_item(&inner, id, |it| it.status = TransferStatus::Running);

    match download_object_to_file(
        &client,
        &item.bucket,
        &item.object_key,
        &item.local_path,
        item.version_id.as_deref(),
        Some(&cancel),
        |downloaded, total_opt| {
            let elapsed = started.elapsed().as_secs_f64().max(0.001);
            update_item(&inner, id, |it| {
                if let Some(total) = total_opt {
                    it.total_bytes = total;
                }
                it.bytes_transferred = downloaded;
                if downloaded > 0 {
                    it.speed_bps = downloaded as f64 / elapsed;
                }
            });
        },
    )
    .await
    {
        Ok(bytes) => finalize_item(&inner, id, TransferStatus::Completed, bytes, None),
        Err(DirectTransferError::Cancelled { bytes_transferred }) => finalize_item(
            &inner,
            id,
            TransferStatus::Cancelled,
            bytes_transferred,
            None,
        ),
        Err(DirectTransferError::Failed {
            message,
            bytes_transferred,
        }) => finalize_item(
            &inner,
            id,
            TransferStatus::Failed,
            bytes_transferred,
            Some(message),
        ),
    }
}

fn normalize_upload_prefix(base_prefix: &str) -> String {
    let trimmed = base_prefix
        .trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}/")
    }
}

fn collect_dir_recursive(
    root_dir: &Path,
    cur_dir: &Path,
    root_name: &str,
    prefix: &str,
    out: &mut Vec<(PathBuf, String)>,
) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(cur_dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_dir_recursive(root_dir, &path, root_name, prefix, out)?;
        } else if file_type.is_file() {
            let rel = path.strip_prefix(root_dir).map_err(std::io::Error::other)?;
            let rel_posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let key = if root_name.is_empty() {
                format!("{prefix}{rel_posix}")
            } else {
                format!("{prefix}{root_name}/{rel_posix}")
            };
            out.push((path, key));
        }
    }
    Ok(())
}

/// Expand files and nested directories into `(local_path, target_s3_key)` pairs using `/` separators.
pub fn collect_upload_targets(
    paths: &[PathBuf],
    base_prefix: &str,
) -> Result<Vec<(PathBuf, String)>, std::io::Error> {
    let prefix = normalize_upload_prefix(base_prefix);
    let mut out = Vec::new();
    for path in paths {
        let meta = std::fs::metadata(path)?;
        if meta.is_file() {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("path has no file name: {}", path.display()),
                    )
                })?;
            out.push((path.clone(), format!("{prefix}{name}")));
        } else if meta.is_dir() {
            let dir_name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            collect_dir_recursive(path, path, &dir_name, &prefix, &mut out)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_upload_targets_flattens_files_and_nested_dirs() {
        let temp_root = std::env::temp_dir().join(format!("peti-upload-test-{}", Uuid::new_v4()));
        let nested = temp_root.join("bundle").join("sub").join("deep");
        std::fs::create_dir_all(&nested).unwrap();

        let standalone = temp_root.join("readme.md");
        let f1 = temp_root.join("bundle").join("a.txt");
        let f2 = nested.join("b.json");
        std::fs::write(&standalone, b"hi").unwrap();
        std::fs::write(&f1, b"1").unwrap();
        std::fs::write(&f2, b"{}").unwrap();

        let targets = collect_upload_targets(
            &[standalone.clone(), temp_root.join("bundle")],
            "uploads\\2026",
        )
        .unwrap();

        let keys: Vec<String> = targets.iter().map(|(_, k)| k.clone()).collect();
        assert_eq!(
            keys,
            vec![
                "uploads/2026/readme.md".to_string(),
                "uploads/2026/bundle/a.txt".to_string(),
                "uploads/2026/bundle/sub/deep/b.json".to_string(),
            ]
        );

        let root_targets = collect_upload_targets(&[standalone], "/").unwrap();
        assert_eq!(root_targets[0].1, "readme.md");

        let _ = std::fs::remove_dir_all(&temp_root);
    }
}
