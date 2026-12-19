use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aws_config::{BehaviorVersion, Region};
use aws_sdk_sso::Client as SsoClient;
use aws_sdk_ssooidc::Client as SsoOidcClient;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::auth::{AuthError, TempSessionCredentials, profile::aws_dir};

pub const SSO_CLIENT_NAME: &str = "peti";
pub const SSO_CLIENT_TYPE: &str = "public";
pub const SSO_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
const EXPIRY_SKEW_SECS: i64 = 60;

/// AWS CLI-compatible SSO cache file format (`~/.aws/sso/cache/<sha1(start_url)>.json`).
/// Custom `Debug` redacts tokens and client secrets.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SsoCacheFile {
    pub start_url: String,
    pub region: String,
    pub access_token: String,
    pub expires_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registration_expires_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
}

impl fmt::Debug for SsoCacheFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SsoCacheFile")
            .field("start_url", &self.start_url)
            .field("region", &self.region)
            .field("access_token", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("registration_expires_at", &self.registration_expires_at)
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl SsoCacheFile {
    pub fn expires_at_dt(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(&self.expires_at)
            .ok()
            .map(|d| d.with_timezone(&Utc))
    }

    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.is_expired_with_skew(now, EXPIRY_SKEW_SECS)
    }

    pub fn is_expired_with_skew(&self, now: DateTime<Utc>, skew_secs: i64) -> bool {
        match self.expires_at_dt() {
            Some(exp) => exp <= now + chrono::Duration::seconds(skew_secs),
            None => true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeviceAuthStart {
    pub start_url: String,
    pub sso_region: String,
    pub client_id: String,
    pub client_secret: String,
    pub registration_expires_at: Option<String>,
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub interval_secs: u64,
    pub expires_in_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoAccount {
    pub account_id: String,
    pub account_name: String,
    pub email_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoAccountRole {
    pub account_id: String,
    pub role_name: String,
}

pub fn sso_cache_filename(start_url: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(start_url.trim().as_bytes());
    let digest = hasher.finalize();
    format!("{}.json", hex::encode(digest))
}

pub fn sso_cache_dir() -> Option<PathBuf> {
    aws_dir().map(|d| d.join("sso").join("cache"))
}

pub fn read_cached_sso_token(start_url: &str) -> Option<SsoCacheFile> {
    let dir = sso_cache_dir()?;
    let target = start_url.trim();

    // 1. Exact SHA-1(start_url).json lookup.
    let exact = dir.join(sso_cache_filename(target));
    if let Ok(text) = std::fs::read_to_string(&exact)
        && let Ok(parsed) = serde_json::from_str::<SsoCacheFile>(&text)
        && parsed.start_url.trim().eq_ignore_ascii_case(target)
    {
        return Some(parsed);
    }

    // 2. Fallback scan of ~/.aws/sso/cache/*.json matching startUrl.
    let entries = std::fs::read_dir(&dir).ok()?;
    let mut matches = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<SsoCacheFile>(&text) else {
            continue;
        };
        if parsed.start_url.trim().eq_ignore_ascii_case(target) {
            matches.push(parsed);
        }
    }

    // Prefer the entry with the latest expiry timestamp.
    matches.sort_by_key(|c| c.expires_at_dt());
    matches.pop()
}

pub fn write_cached_sso_token(cache: &SsoCacheFile) -> Result<PathBuf, AuthError> {
    let dir = sso_cache_dir()
        .ok_or_else(|| AuthError::Io("Could not locate ~/.aws/sso/cache directory".to_string()))?;
    std::fs::create_dir_all(&dir).map_err(|e| AuthError::Io(e.to_string()))?;
    let path = dir.join(sso_cache_filename(&cache.start_url));
    let json = serde_json::to_string_pretty(cache).map_err(|e| AuthError::Sso(e.to_string()))?;
    std::fs::write(&path, json).map_err(|e| AuthError::Io(e.to_string()))?;
    Ok(path)
}

pub fn open_browser_url(url: &str) -> Result<(), AuthError> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| AuthError::Io(e.to_string()))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = url;
        Err(AuthError::Io(
            "Opening browser URL is only implemented on Windows".to_string(),
        ))
    }
}

async fn sso_oidc_client(sso_region: &str) -> SsoOidcClient {
    let cfg = aws_config::defaults(BehaviorVersion::latest())
        .region(Region::new(sso_region.trim().to_string()))
        .no_credentials()
        .load()
        .await;
    SsoOidcClient::new(&cfg)
}

async fn sso_client(sso_region: &str) -> SsoClient {
    let cfg = aws_config::defaults(BehaviorVersion::latest())
        .region(Region::new(sso_region.trim().to_string()))
        .no_credentials()
        .load()
        .await;
    SsoClient::new(&cfg)
}

pub async fn start_device_auth(
    start_url: &str,
    sso_region: &str,
) -> Result<DeviceAuthStart, AuthError> {
    let start_url = start_url.trim();
    let sso_region = sso_region.trim();
    if start_url.is_empty() || sso_region.is_empty() {
        return Err(AuthError::Config(
            "SSO Start URL and SSO Region are required".to_string(),
        ));
    }

    let client = sso_oidc_client(sso_region).await;
    let reg = client
        .register_client()
        .client_name(SSO_CLIENT_NAME)
        .client_type(SSO_CLIENT_TYPE)
        .send()
        .await
        .map_err(|e| AuthError::Sso(format!("register_client failed: {e}")))?;

    let client_id = reg
        .client_id()
        .ok_or_else(|| AuthError::Sso("missing client_id in register_client response".to_string()))?
        .to_string();
    let client_secret = reg
        .client_secret()
        .ok_or_else(|| {
            AuthError::Sso("missing client_secret in register_client response".to_string())
        })?
        .to_string();
    let registration_expires_at =
        DateTime::from_timestamp(reg.client_secret_expires_at(), 0).map(|d| d.to_rfc3339());

    let auth = client
        .start_device_authorization()
        .client_id(&client_id)
        .client_secret(&client_secret)
        .start_url(start_url)
        .send()
        .await
        .map_err(|e| AuthError::Sso(format!("start_device_authorization failed: {e}")))?;

    let verification_uri = auth.verification_uri().unwrap_or_default().to_string();
    let verification_uri_complete = auth
        .verification_uri_complete()
        .unwrap_or(&verification_uri)
        .to_string();

    Ok(DeviceAuthStart {
        start_url: start_url.to_string(),
        sso_region: sso_region.to_string(),
        client_id,
        client_secret,
        registration_expires_at,
        device_code: auth.device_code().unwrap_or_default().to_string(),
        user_code: auth.user_code().unwrap_or_default().to_string(),
        verification_uri,
        verification_uri_complete,
        interval_secs: auth.interval().max(1) as u64,
        expires_in_secs: auth.expires_in().max(60) as u64,
    })
}

pub async fn poll_device_auth_token(
    start: &DeviceAuthStart,
    cancel: &AtomicBool,
) -> Result<SsoCacheFile, AuthError> {
    let client = sso_oidc_client(&start.sso_region).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(start.expires_in_secs);
    let mut interval = Duration::from_secs(start.interval_secs.max(1));

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AuthError::Cancelled);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(AuthError::Sso(
                "Device authorization timed out before approval".to_string(),
            ));
        }

        tokio::time::sleep(interval).await;
        if cancel.load(Ordering::Relaxed) {
            return Err(AuthError::Cancelled);
        }

        match client
            .create_token()
            .client_id(&start.client_id)
            .client_secret(&start.client_secret)
            .grant_type(SSO_GRANT_TYPE)
            .device_code(&start.device_code)
            .send()
            .await
        {
            Ok(resp) => {
                let access_token = resp
                    .access_token()
                    .ok_or_else(|| {
                        AuthError::Sso("missing access_token in create_token response".to_string())
                    })?
                    .to_string();
                let expires_at = (Utc::now()
                    + chrono::Duration::seconds(resp.expires_in().max(60) as i64))
                .to_rfc3339();
                let cache = SsoCacheFile {
                    start_url: start.start_url.clone(),
                    region: start.sso_region.clone(),
                    access_token,
                    expires_at,
                    client_id: Some(start.client_id.clone()),
                    client_secret: Some(start.client_secret.clone()),
                    registration_expires_at: start.registration_expires_at.clone(),
                    refresh_token: resp.refresh_token().map(str::to_string),
                };
                let _ = write_cached_sso_token(&cache);
                return Ok(cache);
            }
            Err(sdk_err) => {
                if let Some(svc_err) = sdk_err.as_service_error() {
                    if svc_err.is_authorization_pending_exception() {
                        continue;
                    }
                    if svc_err.is_slow_down_exception() {
                        interval += Duration::from_secs(5);
                        continue;
                    }
                }
                return Err(AuthError::Sso(format!("create_token failed: {sdk_err}")));
            }
        }
    }
}

pub async fn list_sso_accounts(
    sso_region: &str,
    access_token: &str,
) -> Result<Vec<SsoAccount>, AuthError> {
    let client = sso_client(sso_region).await;
    let mut accounts = Vec::new();
    let mut next_token: Option<String> = None;

    loop {
        let mut req = client.list_accounts().access_token(access_token);
        if let Some(tok) = next_token.take() {
            req = req.next_token(tok);
        }
        let resp = req.send().await.map_err(|e| {
            if is_sso_unauthorized(&e.to_string()) {
                AuthError::SessionExpired("SSO access token expired or was rejected".to_string())
            } else {
                AuthError::Sso(format!("list_accounts failed: {e}"))
            }
        })?;
        for acc in resp.account_list() {
            accounts.push(SsoAccount {
                account_id: acc.account_id().unwrap_or_default().to_string(),
                account_name: acc
                    .account_name()
                    .or_else(|| acc.account_id())
                    .unwrap_or_default()
                    .to_string(),
                email_address: acc.email_address().map(str::to_string),
            });
        }
        match resp.next_token() {
            Some(t) if !t.is_empty() => next_token = Some(t.to_string()),
            _ => break,
        }
    }
    accounts.sort_by(|a, b| a.account_name.cmp(&b.account_name));
    Ok(accounts)
}

pub async fn list_sso_account_roles(
    sso_region: &str,
    access_token: &str,
    account_id: &str,
) -> Result<Vec<SsoAccountRole>, AuthError> {
    let client = sso_client(sso_region).await;
    let mut roles = Vec::new();
    let mut next_token: Option<String> = None;

    loop {
        let mut req = client
            .list_account_roles()
            .access_token(access_token)
            .account_id(account_id);
        if let Some(tok) = next_token.take() {
            req = req.next_token(tok);
        }
        let resp = req.send().await.map_err(|e| {
            if is_sso_unauthorized(&e.to_string()) {
                AuthError::SessionExpired("SSO access token expired or was rejected".to_string())
            } else {
                AuthError::Sso(format!("list_account_roles failed: {e}"))
            }
        })?;
        for role in resp.role_list() {
            roles.push(SsoAccountRole {
                account_id: role.account_id().unwrap_or(account_id).to_string(),
                role_name: role.role_name().unwrap_or_default().to_string(),
            });
        }
        match resp.next_token() {
            Some(t) if !t.is_empty() => next_token = Some(t.to_string()),
            _ => break,
        }
    }
    roles.sort_by(|a, b| a.role_name.cmp(&b.role_name));
    Ok(roles)
}

pub async fn get_sso_role_credentials(
    start_url: &str,
    sso_region: &str,
    account_id: &str,
    role_name: &str,
    target_region: &str,
) -> Result<TempSessionCredentials, AuthError> {
    let cache = read_cached_sso_token(start_url).ok_or_else(|| {
        AuthError::SessionExpired(format!("No cached SSO token found for {start_url}"))
    })?;
    if cache.is_expired(Utc::now()) {
        return Err(AuthError::SessionExpired(
            "SSO access token has expired — please re-authenticate".to_string(),
        ));
    }

    let client = sso_client(sso_region).await;
    let resp = client
        .get_role_credentials()
        .access_token(&cache.access_token)
        .account_id(account_id)
        .role_name(role_name)
        .send()
        .await
        .map_err(|e| {
            if is_sso_unauthorized(&e.to_string()) {
                AuthError::SessionExpired("SSO session expired or was rejected by AWS".to_string())
            } else {
                AuthError::Sso(format!("get_role_credentials failed: {e}"))
            }
        })?;

    let creds = resp.role_credentials().ok_or_else(|| {
        AuthError::Sso("missing role_credentials in get_role_credentials response".to_string())
    })?;
    let access_key_id = creds.access_key_id().unwrap_or_default().to_string();
    let secret_access_key = creds.secret_access_key().unwrap_or_default().to_string();
    if access_key_id.is_empty() || secret_access_key.is_empty() {
        return Err(AuthError::Sso(
            "incomplete credentials returned by AWS SSO".to_string(),
        ));
    }
    let expires_at = DateTime::from_timestamp_millis(creds.expiration());

    Ok(TempSessionCredentials {
        access_key_id,
        secret_access_key,
        session_token: creds.session_token().map(str::to_string),
        region: Some(target_region.to_string()),
        expires_at,
    })
}

fn is_sso_unauthorized(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("unauthorized")
        || lower.contains("expired")
        || lower.contains("session token not found")
        || lower.contains("invalid token")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sso_cache_filename_uses_sha1_of_start_url() {
        let name = sso_cache_filename("https://example.awsapps.com/start");
        assert!(name.ends_with(".json"));
        let stem = name.strip_suffix(".json").unwrap();
        assert_eq!(stem.len(), 40);
        assert!(
            stem.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        // Deterministic with whitespace trimmed
        assert_eq!(
            name,
            sso_cache_filename("  https://example.awsapps.com/start  ")
        );
    }

    #[test]
    fn sso_cache_serde_roundtrip_and_expiry_detection() {
        let now = Utc::now();
        let future = (now + chrono::Duration::hours(2)).to_rfc3339();
        let past = (now - chrono::Duration::minutes(5)).to_rfc3339();

        let cache = SsoCacheFile {
            start_url: "https://corp.awsapps.com/start".to_string(),
            region: "us-east-1".to_string(),
            access_token: "super-secret-sso-token".to_string(),
            expires_at: future,
            client_id: Some("cid-123".to_string()),
            client_secret: Some("csec-456".to_string()),
            registration_expires_at: Some((now + chrono::Duration::days(90)).to_rfc3339()),
            refresh_token: Some("rt-789".to_string()),
        };

        let json = serde_json::to_string(&cache).unwrap();
        assert!(json.contains("\"startUrl\""));
        assert!(json.contains("\"accessToken\""));
        assert!(json.contains("\"expiresAt\""));
        assert!(json.contains("\"clientId\""));
        assert!(json.contains("\"clientSecret\""));

        let decoded: SsoCacheFile = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, cache);
        assert!(!decoded.is_expired(now));

        let dbg = format!("{decoded:?}");
        assert!(!dbg.contains("super-secret-sso-token"));
        assert!(!dbg.contains("csec-456"));
        assert!(!dbg.contains("rt-789"));

        let expired = SsoCacheFile {
            expires_at: past,
            ..cache
        };
        assert!(expired.is_expired(now));
    }
}
