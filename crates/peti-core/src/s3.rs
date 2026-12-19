use std::collections::BTreeMap;
use std::time::Duration;

use aws_config::{BehaviorVersion, Region};
use aws_credential_types::Credentials;
use aws_sdk_s3::Client;
use aws_sdk_s3::config::Builder as S3ConfigBuilder;
use aws_sdk_s3::presigning::PresigningConfig;
use aws_sdk_s3::types::{Delete, ObjectIdentifier};
use chrono::{DateTime, Utc};
use thiserror::Error;

use crate::auth::{AuthConfig, AuthError, SessionCredentialCache, profile, sso};
use crate::secrets::{SecretStore, space_secret_key};
use crate::storage::Space;

#[derive(Debug, Error)]
pub enum S3Error {
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error("invalid S3 URI: {0}")]
    InvalidUri(String),
    #[error("S3 operation failed: {0}")]
    Operation(String),
}

impl S3Error {
    pub fn is_session_expired(&self) -> bool {
        matches!(self, Self::Auth(AuthError::SessionExpired(_)))
    }

    pub fn is_access_denied(&self) -> bool {
        let lower = self.to_string().to_ascii_lowercase();
        lower.contains("accessdenied")
            || lower.contains("access denied")
            || lower.contains("403")
            || lower.contains("forbidden")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Uri {
    pub bucket: String,
    pub key: String,
}

impl S3Uri {
    pub fn parse(raw: &str) -> Result<Self, S3Error> {
        let trimmed = raw.trim();
        let rest = trimmed
            .strip_prefix("s3://")
            .or_else(|| trimmed.strip_prefix("S3://"))
            .unwrap_or(trimmed);
        let rest = rest.trim_start_matches('/');
        if rest.is_empty() {
            return Err(S3Error::InvalidUri("empty S3 URI".to_string()));
        }
        let (bucket, key) = match rest.split_once('/') {
            Some((b, k)) => (b.trim(), k.trim_start_matches('/')),
            None => (rest.trim(), ""),
        };
        if bucket.is_empty() {
            return Err(S3Error::InvalidUri("missing bucket name".to_string()));
        }
        if bucket.contains(' ') {
            return Err(S3Error::InvalidUri(
                "bucket name must not contain spaces".to_string(),
            ));
        }
        Ok(Self {
            bucket: bucket.to_string(),
            key: key.to_string(),
        })
    }

    pub fn format_uri(&self) -> String {
        if self.key.is_empty() {
            format!("s3://{}/", self.bucket)
        } else {
            format!("s3://{}/{}", self.bucket, self.key.trim_start_matches('/'))
        }
    }

    pub fn is_folder_prefix(&self) -> bool {
        self.key.is_empty() || self.key.ends_with('/')
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BucketSummary {
    pub name: String,
    pub creation_date: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectEntry {
    pub key: String,
    pub display_name: String,
    pub is_folder: bool,
    pub size_bytes: u64,
    pub last_modified: Option<DateTime<Utc>>,
    pub storage_class: Option<String>,
    pub etag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectHead {
    pub key: String,
    pub content_type: Option<String>,
    pub content_length: u64,
    pub last_modified: Option<DateTime<Utc>>,
    pub etag: Option<String>,
    pub storage_class: Option<String>,
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ListObjectsPage {
    pub entries: Vec<ObjectEntry>,
    pub next_continuation_token: Option<String>,
    pub is_truncated: bool,
}

pub const PRESIGN_MIN_SECS: u64 = 1;
pub const PRESIGN_MAX_SECS: u64 = 604_800; // 7 days (SigV4 maximum)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresignTtl {
    Minutes15,
    Hours1,
    Hours24,
    Days7,
    Seconds(u64),
}

impl PresignTtl {
    pub const PRESETS: [Self; 4] = [Self::Minutes15, Self::Hours1, Self::Hours24, Self::Days7];

    pub fn raw_seconds(self) -> u64 {
        match self {
            Self::Minutes15 => 900,
            Self::Hours1 => 3_600,
            Self::Hours24 => 86_400,
            Self::Days7 => PRESIGN_MAX_SECS,
            Self::Seconds(s) => s,
        }
    }

    pub fn clamped_seconds(self) -> u64 {
        self.raw_seconds().clamp(PRESIGN_MIN_SECS, PRESIGN_MAX_SECS)
    }

    pub fn try_duration(self) -> Result<Duration, S3Error> {
        let secs = self.raw_seconds();
        if !(PRESIGN_MIN_SECS..=PRESIGN_MAX_SECS).contains(&secs) {
            return Err(S3Error::Operation(format!(
                "presign TTL must be between {PRESIGN_MIN_SECS} and {PRESIGN_MAX_SECS} seconds (got {secs})"
            )));
        }
        Ok(Duration::from_secs(secs))
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Minutes15 => "15m",
            Self::Hours1 => "1h",
            Self::Hours24 => "24h",
            Self::Days7 => "7d",
            Self::Seconds(_) => "Custom",
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Minutes15 => "15 minutes".to_string(),
            Self::Hours1 => "1 hour".to_string(),
            Self::Hours24 => "24 hours".to_string(),
            Self::Days7 => "7 days".to_string(),
            Self::Seconds(s) => format!("{s} seconds"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectTag {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectVersionEntry {
    pub version_id: String,
    pub is_latest: bool,
    pub is_delete_marker: bool,
    pub size_bytes: u64,
    pub last_modified: Option<DateTime<Utc>>,
    pub etag: Option<String>,
    pub storage_class: Option<String>,
}

/// Percent-encode an S3 key path according to RFC 3986 unreserved characters while preserving `/`.
pub fn encode_s3_path(path: &str) -> String {
    let trimmed = path.trim_start_matches('/');
    let mut out = String::with_capacity(trimmed.len());
    for byte in trimmed.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

pub fn format_copy_source(bucket: &str, key: &str, version_id: Option<&str>) -> String {
    let base = format!("{bucket}/{}", encode_s3_path(key));
    match version_id.filter(|v| !v.is_empty()) {
        Some(vid) => {
            let mut enc_vid = String::with_capacity(vid.len());
            for byte in vid.bytes() {
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                    enc_vid.push(byte as char);
                } else {
                    enc_vid.push('%');
                    enc_vid.push_str(&format!("{byte:02X}"));
                }
            }
            format!("{base}?versionId={enc_vid}")
        }
        None => base,
    }
}

/// Build the canonical HTTPS URL for an object in a Space.
/// Honors custom endpoint URLs and `force_path_style` vs virtual-hosted AWS S3 URLs.
pub fn object_https_url(space: &Space, bucket: &str, key: &str) -> String {
    let encoded_key = encode_s3_path(key);
    let force_path_style = space.auth_config.force_path_style();
    if let Some(raw_ep) = space.auth_config.endpoint_url() {
        let ep = raw_ep.trim().trim_end_matches('/');
        if force_path_style {
            return format!("{ep}/{bucket}/{encoded_key}");
        }
        if let Some((scheme, rest)) = ep.split_once("://") {
            return format!("{scheme}://{bucket}.{rest}/{encoded_key}");
        }
        return format!("https://{bucket}.{ep}/{encoded_key}");
    }

    let region = normalize_region(space.auth_config.region());
    if region == "us-east-1" {
        format!("https://{bucket}.s3.amazonaws.com/{encoded_key}")
    } else {
        format!("https://{bucket}.s3.{region}.amazonaws.com/{encoded_key}")
    }
}

pub async fn build_s3_client(
    space: &Space,
    secrets: &dyn SecretStore,
    session_cache: &SessionCredentialCache,
) -> Result<Client, S3Error> {
    let now = Utc::now();

    match &space.auth_config {
        AuthConfig::AwsSso {
            start_url,
            sso_region,
            account_id,
            role_name,
            region,
            ..
        } => {
            let creds = match session_cache.get(&space.id) {
                Some(cached) if !cached.is_expired(now) => cached,
                _ => {
                    let fetched = sso::get_sso_role_credentials(
                        start_url, sso_region, account_id, role_name, region,
                    )
                    .await?;
                    session_cache.set(&space.id, fetched.clone());
                    fetched
                }
            };
            let effective_region = normalize_region(region);
            let sdk_creds = Credentials::new(
                creds.access_key_id,
                creds.secret_access_key,
                creds.session_token,
                None,
                "peti-sso",
            );
            let sdk_cfg = aws_config::defaults(BehaviorVersion::latest())
                .region(Region::new(effective_region))
                .credentials_provider(sdk_creds)
                .load()
                .await;
            Ok(Client::from_conf(S3ConfigBuilder::from(&sdk_cfg).build()))
        }
        AuthConfig::AwsProfile {
            profile_name,
            region_override,
            ..
        } => {
            let sdk_cfg =
                profile::load_profile_sdk_config(profile_name, region_override.as_deref()).await?;
            Ok(Client::from_conf(S3ConfigBuilder::from(&sdk_cfg).build()))
        }
        AuthConfig::TempCredentials {
            region,
            endpoint_url,
            force_path_style,
        } => {
            let creds = session_cache.get(&space.id).ok_or_else(|| {
                AuthError::SessionExpired(
                    "No active temporary credentials in memory — paste credentials to connect"
                        .to_string(),
                )
            })?;
            if creds.is_expired(now) {
                return Err(AuthError::SessionExpired(
                    "Temporary credentials have expired — paste fresh credentials".to_string(),
                )
                .into());
            }
            let effective_region =
                normalize_region(creds.region.as_deref().unwrap_or(region.as_str()));
            let sdk_creds = Credentials::new(
                creds.access_key_id,
                creds.secret_access_key,
                creds.session_token,
                None,
                "peti-temp-paste",
            );
            let sdk_cfg = aws_config::defaults(BehaviorVersion::latest())
                .region(Region::new(effective_region))
                .credentials_provider(sdk_creds)
                .load()
                .await;
            let mut builder = S3ConfigBuilder::from(&sdk_cfg).force_path_style(*force_path_style);
            if let Some(ep) = endpoint_url.as_deref().filter(|s| !s.trim().is_empty()) {
                builder = builder.endpoint_url(ep.trim());
            }
            Ok(Client::from_conf(builder.build()))
        }
        AuthConfig::StaticKey {
            access_key_id,
            region,
            endpoint_url,
            force_path_style,
            ..
        } => {
            let secret_key = secrets
                .get_secret(&space_secret_key(&space.id))
                .map_err(AuthError::Secret)?
                .ok_or_else(|| {
                    AuthError::Config(
                        "Secret access key not found in Windows Credential Manager — edit Space to re-enter it".to_string(),
                    )
                })?;
            let effective_region = normalize_region(region);
            let sdk_creds = Credentials::new(
                access_key_id.trim(),
                secret_key,
                None,
                None,
                "peti-static-key",
            );
            let sdk_cfg = aws_config::defaults(BehaviorVersion::latest())
                .region(Region::new(effective_region))
                .credentials_provider(sdk_creds)
                .load()
                .await;
            let mut builder = S3ConfigBuilder::from(&sdk_cfg).force_path_style(*force_path_style);
            if let Some(ep) = endpoint_url.as_deref().filter(|s| !s.trim().is_empty()) {
                builder = builder.endpoint_url(ep.trim());
            }
            Ok(Client::from_conf(builder.build()))
        }
    }
}

fn normalize_region(region: &str) -> String {
    let trimmed = region.trim();
    if trimmed.is_empty() {
        "us-east-1".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn map_s3_error(context: &str, err_msg: String) -> S3Error {
    let lower = err_msg.to_ascii_lowercase();
    if lower.contains("expiredtoken")
        || lower.contains("expired token")
        || lower.contains("token has expired")
        || lower.contains("invalidtoken")
        || lower.contains("sso session")
        || lower.contains("token is expired")
    {
        S3Error::Auth(AuthError::SessionExpired(format!("{context}: {err_msg}")))
    } else {
        S3Error::Operation(format!("{context}: {err_msg}"))
    }
}

fn aws_dt_to_chrono(dt: &aws_sdk_s3::primitives::DateTime) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(dt.secs(), dt.subsec_nanos())
}

pub async fn list_buckets(client: &Client) -> Result<Vec<BucketSummary>, S3Error> {
    let resp = client
        .list_buckets()
        .send()
        .await
        .map_err(|e| map_s3_error("list_buckets", format!("{e:?}")))?;
    let mut out: Vec<BucketSummary> = resp
        .buckets()
        .iter()
        .filter_map(|b| {
            let name = b.name()?.to_string();
            Some(BucketSummary {
                name,
                creation_date: b.creation_date().and_then(aws_dt_to_chrono),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub async fn list_objects_v2(
    client: &Client,
    bucket: &str,
    prefix: &str,
    continuation_token: Option<&str>,
) -> Result<ListObjectsPage, S3Error> {
    list_objects_v2_page(client, bucket, prefix, None, continuation_token).await
}

pub async fn list_objects_v2_page(
    client: &Client,
    bucket: &str,
    prefix: &str,
    max_keys: Option<i32>,
    continuation_token: Option<&str>,
) -> Result<ListObjectsPage, S3Error> {
    let mut req = client.list_objects_v2().bucket(bucket).delimiter("/");
    if !prefix.is_empty() {
        req = req.prefix(prefix);
    }
    if let Some(mk) = max_keys {
        req = req.max_keys(mk.clamp(1, 1000));
    }
    if let Some(tok) = continuation_token {
        req = req.continuation_token(tok);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| map_s3_error("list_objects_v2", format!("{e:?}")))?;

    let mut entries = Vec::new();
    for cp in resp.common_prefixes() {
        let Some(p) = cp.prefix() else { continue };
        let display = p
            .strip_prefix(prefix)
            .unwrap_or(p)
            .trim_end_matches('/')
            .to_string();
        if display.is_empty() {
            continue;
        }
        entries.push(ObjectEntry {
            key: p.to_string(),
            display_name: display,
            is_folder: true,
            size_bytes: 0,
            last_modified: None,
            storage_class: None,
            etag: None,
        });
    }

    for obj in resp.contents() {
        let Some(key) = obj.key() else { continue };
        // Skip the directory placeholder object matching the current prefix.
        if key == prefix {
            continue;
        }
        let display = key.strip_prefix(prefix).unwrap_or(key).to_string();
        if display.is_empty() {
            continue;
        }
        entries.push(ObjectEntry {
            key: key.to_string(),
            display_name: display,
            is_folder: false,
            size_bytes: obj.size().unwrap_or(0).max(0) as u64,
            last_modified: obj.last_modified().and_then(aws_dt_to_chrono),
            storage_class: obj.storage_class().map(|s| s.as_str().to_string()),
            etag: obj.e_tag().map(|s| s.trim_matches('"').to_string()),
        });
    }

    Ok(ListObjectsPage {
        entries,
        next_continuation_token: resp.next_continuation_token().map(str::to_string),
        is_truncated: resp.is_truncated().unwrap_or(false),
    })
}

pub async fn head_object(client: &Client, bucket: &str, key: &str) -> Result<ObjectHead, S3Error> {
    let resp = client
        .head_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .map_err(|e| map_s3_error("head_object", format!("{e:?}")))?;

    let mut metadata = BTreeMap::new();
    if let Some(m) = resp.metadata() {
        for (k, v) in m {
            metadata.insert(k.clone(), v.clone());
        }
    }

    Ok(ObjectHead {
        key: key.to_string(),
        content_type: resp.content_type().map(str::to_string),
        content_length: resp.content_length().unwrap_or(0).max(0) as u64,
        last_modified: resp.last_modified().and_then(aws_dt_to_chrono),
        etag: resp.e_tag().map(|s| s.trim_matches('"').to_string()),
        storage_class: resp.storage_class().map(|s| s.as_str().to_string()),
        metadata,
    })
}

pub async fn create_folder(client: &Client, bucket: &str, folder_key: &str) -> Result<(), S3Error> {
    let mut normalized = folder_key.trim().trim_start_matches('/').to_string();
    if normalized.is_empty() {
        return Err(S3Error::Operation(
            "folder name cannot be empty".to_string(),
        ));
    }
    if !normalized.ends_with('/') {
        normalized.push('/');
    }
    client
        .put_object()
        .bucket(bucket)
        .key(&normalized)
        .body(aws_sdk_s3::primitives::ByteStream::from_static(&[]))
        .send()
        .await
        .map_err(|e| map_s3_error("create_folder", format!("{e:?}")))?;
    Ok(())
}

pub async fn delete_object(client: &Client, bucket: &str, key: &str) -> Result<(), S3Error> {
    client
        .delete_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .map_err(|e| map_s3_error("delete_object", format!("{e:?}")))?;
    Ok(())
}

pub async fn delete_objects(
    client: &Client,
    bucket: &str,
    keys: &[String],
) -> Result<usize, S3Error> {
    if keys.is_empty() {
        return Ok(0);
    }
    let mut deleted_total = 0;
    for chunk in keys.chunks(1000) {
        let mut objs = Vec::with_capacity(chunk.len());
        for k in chunk {
            let oid = ObjectIdentifier::builder()
                .key(k)
                .build()
                .map_err(|e| S3Error::Operation(format!("invalid object key: {e}")))?;
            objs.push(oid);
        }
        let delete = Delete::builder()
            .set_objects(Some(objs))
            .quiet(true)
            .build()
            .map_err(|e| S3Error::Operation(format!("failed to build delete request: {e}")))?;
        client
            .delete_objects()
            .bucket(bucket)
            .delete(delete)
            .send()
            .await
            .map_err(|e| map_s3_error("delete_objects", format!("{e:?}")))?;
        deleted_total += chunk.len();
    }
    Ok(deleted_total)
}

pub async fn presign_get_url(
    client: &Client,
    bucket: &str,
    key: &str,
    ttl: PresignTtl,
) -> Result<String, S3Error> {
    let duration = ttl.try_duration()?;
    let cfg = PresigningConfig::expires_in(duration)
        .map_err(|e| S3Error::Operation(format!("invalid presign config: {e}")))?;
    let presigned = client
        .get_object()
        .bucket(bucket)
        .key(key)
        .presigned(cfg)
        .await
        .map_err(|e| map_s3_error("presign_get_url", format!("{e:?}")))?;
    Ok(presigned.uri().to_string())
}

pub async fn copy_object(
    client: &Client,
    src_bucket: &str,
    src_key: &str,
    dst_bucket: &str,
    dst_key: &str,
) -> Result<(), S3Error> {
    let source = format_copy_source(src_bucket, src_key, None);
    client
        .copy_object()
        .copy_source(source)
        .bucket(dst_bucket)
        .key(dst_key)
        .send()
        .await
        .map_err(|e| map_s3_error("copy_object", format!("{e:?}")))?;
    Ok(())
}

pub async fn move_object(
    client: &Client,
    src_bucket: &str,
    src_key: &str,
    dst_bucket: &str,
    dst_key: &str,
) -> Result<(), S3Error> {
    if src_bucket == dst_bucket && src_key == dst_key {
        return Err(S3Error::Operation(
            "source and destination are identical".to_string(),
        ));
    }
    copy_object(client, src_bucket, src_key, dst_bucket, dst_key).await?;
    delete_object(client, src_bucket, src_key).await?;
    Ok(())
}

pub async fn get_object_tagging(
    client: &Client,
    bucket: &str,
    key: &str,
) -> Result<Vec<ObjectTag>, S3Error> {
    let resp = client
        .get_object_tagging()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .map_err(|e| map_s3_error("get_object_tagging", format!("{e:?}")))?;
    let mut tags: Vec<ObjectTag> = resp
        .tag_set()
        .iter()
        .map(|t| ObjectTag {
            key: t.key().to_string(),
            value: t.value().to_string(),
        })
        .collect();
    tags.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(tags)
}

pub async fn list_object_versions(
    client: &Client,
    bucket: &str,
    key: &str,
) -> Result<Vec<ObjectVersionEntry>, S3Error> {
    let mut entries = Vec::new();
    let mut key_marker: Option<String> = None;
    let mut version_id_marker: Option<String> = None;

    for _ in 0..5 {
        let mut req = client.list_object_versions().bucket(bucket).prefix(key);
        if let Some(km) = key_marker.as_deref() {
            req = req.key_marker(km);
        }
        if let Some(vm) = version_id_marker.as_deref() {
            req = req.version_id_marker(vm);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| map_s3_error("list_object_versions", format!("{e:?}")))?;

        for v in resp.versions() {
            if v.key() != Some(key) {
                continue;
            }
            entries.push(ObjectVersionEntry {
                version_id: v.version_id().unwrap_or("null").to_string(),
                is_latest: v.is_latest().unwrap_or(false),
                is_delete_marker: false,
                size_bytes: v.size().unwrap_or(0).max(0) as u64,
                last_modified: v.last_modified().and_then(aws_dt_to_chrono),
                etag: v.e_tag().map(|s| s.trim_matches('"').to_string()),
                storage_class: v.storage_class().map(|s| s.as_str().to_string()),
            });
        }

        for dm in resp.delete_markers() {
            if dm.key() != Some(key) {
                continue;
            }
            entries.push(ObjectVersionEntry {
                version_id: dm.version_id().unwrap_or("null").to_string(),
                is_latest: dm.is_latest().unwrap_or(false),
                is_delete_marker: true,
                size_bytes: 0,
                last_modified: dm.last_modified().and_then(aws_dt_to_chrono),
                etag: None,
                storage_class: None,
            });
        }

        if resp.is_truncated().unwrap_or(false) {
            key_marker = resp.next_key_marker().map(str::to_string);
            version_id_marker = resp.next_version_id_marker().map(str::to_string);
            if key_marker.is_none() && version_id_marker.is_none() {
                break;
            }
        } else {
            break;
        }
    }

    entries.sort_by(|a, b| {
        b.is_latest
            .cmp(&a.is_latest)
            .then_with(|| b.last_modified.cmp(&a.last_modified))
    });
    Ok(entries)
}

pub async fn restore_object_version(
    client: &Client,
    bucket: &str,
    key: &str,
    version_id: &str,
) -> Result<(), S3Error> {
    let source = format_copy_source(bucket, key, Some(version_id));
    client
        .copy_object()
        .copy_source(source)
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .map_err(|e| map_s3_error("restore_object_version", format!("{e:?}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_space(auth_config: AuthConfig) -> Space {
        Space::new("Test".into(), "#2FD3A0".into(), None, false, auth_config, 0)
    }

    #[test]
    fn presign_ttl_validation_and_clamping() {
        assert_eq!(PresignTtl::Minutes15.try_duration().unwrap().as_secs(), 900);
        assert_eq!(PresignTtl::Hours1.try_duration().unwrap().as_secs(), 3_600);
        assert_eq!(
            PresignTtl::Hours24.try_duration().unwrap().as_secs(),
            86_400
        );
        assert_eq!(PresignTtl::Days7.try_duration().unwrap().as_secs(), 604_800);
        assert_eq!(PresignTtl::Seconds(0).clamped_seconds(), 1);
        assert_eq!(PresignTtl::Seconds(999_999).clamped_seconds(), 604_800);
        assert!(PresignTtl::Seconds(0).try_duration().is_err());
        assert!(PresignTtl::Seconds(604_801).try_duration().is_err());
        assert_eq!(
            PresignTtl::Seconds(120).try_duration().unwrap().as_secs(),
            120
        );
    }

    #[test]
    fn object_https_url_formats_aws_minio_r2_and_encodes_segments() {
        let aws_east = test_space(AuthConfig::TempCredentials {
            region: "us-east-1".into(),
            endpoint_url: None,
            force_path_style: false,
        });
        assert_eq!(
            object_https_url(&aws_east, "my-bucket", "docs/my report (final).pdf"),
            "https://my-bucket.s3.amazonaws.com/docs/my%20report%20%28final%29.pdf"
        );

        let aws_sg = test_space(AuthConfig::AwsSso {
            start_url: "https://ex.awsapps.com/start".into(),
            sso_region: "us-east-1".into(),
            account_id: "123".into(),
            account_name: "prod".into(),
            role_name: "Admin".into(),
            region: "ap-southeast-1".into(),
        });
        assert_eq!(
            object_https_url(&aws_sg, "data-sg", "logs/2026/a+b.json"),
            "https://data-sg.s3.ap-southeast-1.amazonaws.com/logs/2026/a%2Bb.json"
        );

        let minio = test_space(AuthConfig::StaticKey {
            access_key_id: "minioadmin".into(),
            region: "us-east-1".into(),
            endpoint_url: Some("http://localhost:9000/".into()),
            force_path_style: true,
            provider_preset: Some("minio".into()),
        });
        assert_eq!(
            object_https_url(&minio, "dev-bucket", "dir/file name.txt"),
            "http://localhost:9000/dev-bucket/dir/file%20name.txt"
        );

        let r2 = test_space(AuthConfig::StaticKey {
            access_key_id: "r2id".into(),
            region: "auto".into(),
            endpoint_url: Some("https://acct.r2.cloudflarestorage.com".into()),
            force_path_style: false,
            provider_preset: Some("cloudflare_r2".into()),
        });
        assert_eq!(
            object_https_url(&r2, "assets", "img/cat & dog.png"),
            "https://assets.acct.r2.cloudflarestorage.com/img/cat%20%26%20dog.png"
        );

        assert_eq!(
            format_copy_source("src-b", "folder/my file #1.txt", None),
            "src-b/folder/my%20file%20%231.txt"
        );
        assert_eq!(
            format_copy_source("src-b", "a/b c.txt", Some("v1/abc")),
            "src-b/a/b%20c.txt?versionId=v1%2Fabc"
        );
    }

    #[test]
    fn s3_uri_parse_and_format() {
        let uri = S3Uri::parse("s3://my-bucket/logs/2026/app.log").unwrap();
        assert_eq!(uri.bucket, "my-bucket");
        assert_eq!(uri.key, "logs/2026/app.log");
        assert!(!uri.is_folder_prefix());
        assert_eq!(uri.format_uri(), "s3://my-bucket/logs/2026/app.log");

        let root = S3Uri::parse("s3://my-bucket").unwrap();
        assert_eq!(root.bucket, "my-bucket");
        assert_eq!(root.key, "");
        assert!(root.is_folder_prefix());
        assert_eq!(root.format_uri(), "s3://my-bucket/");

        let bare = S3Uri::parse("analytics-bucket/raw/").unwrap();
        assert_eq!(bare.bucket, "analytics-bucket");
        assert_eq!(bare.key, "raw/");
        assert!(bare.is_folder_prefix());

        assert!(S3Uri::parse("").is_err());
        assert!(S3Uri::parse("s3://").is_err());
        assert!(S3Uri::parse("s3://bad bucket/key").is_err());
    }

    #[test]
    fn expired_token_maps_to_session_expired() {
        let err = map_s3_error("list_buckets", "ServiceError: ExpiredToken".to_string());
        assert!(err.is_session_expired());

        let other = map_s3_error("list_buckets", "AccessDenied".to_string());
        assert!(!other.is_session_expired());
    }
}
