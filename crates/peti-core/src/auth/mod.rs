pub mod paste;
pub mod presets;
pub mod profile;
pub mod sso;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, RwLock};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::secrets::SecretError;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("session expired: {0}")]
    SessionExpired(String),
    #[error("invalid authentication configuration: {0}")]
    Config(String),
    #[error("AWS SSO error: {0}")]
    Sso(String),
    #[error("AWS profile error: {0}")]
    Profile(String),
    #[error("secret store error: {0}")]
    Secret(#[from] SecretError),
    #[error("refresh command failed: {0}")]
    RefreshCommandFailed(String),
    #[error("authentication cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    AwsSso,
    AwsProfile,
    TempCredentials,
    StaticKey,
}

impl AuthMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AwsSso => "aws_sso",
            Self::AwsProfile => "aws_profile",
            Self::TempCredentials => "temp_credentials",
            Self::StaticKey => "static_key",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AwsSso => "AWS SSO",
            Self::AwsProfile => "AWS Profile",
            Self::TempCredentials => "Quick-Paste",
            Self::StaticKey => "Static Key",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Option<Self> {
        match raw.trim() {
            "aws_sso" => Some(Self::AwsSso),
            "aws_profile" => Some(Self::AwsProfile),
            "temp_credentials" => Some(Self::TempCredentials),
            "static_key" => Some(Self::StaticKey),
            _ => None,
        }
    }
}

/// Non-secret authentication configuration persisted in SQLite.
/// Static secret keys live exclusively in `SecretStore` (Windows Credential Manager).
/// Temporary session credentials live exclusively in `SessionCredentialCache` (memory).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AuthConfig {
    AwsSso {
        start_url: String,
        sso_region: String,
        account_id: String,
        account_name: String,
        role_name: String,
        region: String,
    },
    AwsProfile {
        profile_name: String,
        region_override: Option<String>,
        refresh_command: Option<String>,
    },
    TempCredentials {
        region: String,
        endpoint_url: Option<String>,
        force_path_style: bool,
    },
    StaticKey {
        access_key_id: String,
        region: String,
        endpoint_url: Option<String>,
        force_path_style: bool,
        provider_preset: Option<String>,
    },
}

impl AuthConfig {
    pub const fn mode(&self) -> AuthMode {
        match self {
            Self::AwsSso { .. } => AuthMode::AwsSso,
            Self::AwsProfile { .. } => AuthMode::AwsProfile,
            Self::TempCredentials { .. } => AuthMode::TempCredentials,
            Self::StaticKey { .. } => AuthMode::StaticKey,
        }
    }

    pub fn region(&self) -> &str {
        match self {
            Self::AwsSso { region, .. }
            | Self::TempCredentials { region, .. }
            | Self::StaticKey { region, .. } => region.as_str(),
            Self::AwsProfile {
                region_override, ..
            } => region_override.as_deref().unwrap_or("us-east-1"),
        }
    }

    pub fn endpoint_url(&self) -> Option<&str> {
        match self {
            Self::TempCredentials { endpoint_url, .. } | Self::StaticKey { endpoint_url, .. } => {
                endpoint_url.as_deref().filter(|s| !s.trim().is_empty())
            }
            Self::AwsSso { .. } | Self::AwsProfile { .. } => None,
        }
    }

    pub fn force_path_style(&self) -> bool {
        match self {
            Self::TempCredentials {
                force_path_style, ..
            }
            | Self::StaticKey {
                force_path_style, ..
            } => *force_path_style,
            Self::AwsSso { .. } | Self::AwsProfile { .. } => false,
        }
    }
}

/// In-memory temporary AWS credentials. Never serialized to SQLite.
/// Custom `Debug` strictly redacts secret access key and session token.
#[derive(Clone, PartialEq, Eq)]
pub struct TempSessionCredentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    pub region: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl fmt::Debug for TempSessionCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TempSessionCredentials")
            .field("access_key_id", &mask_access_key(&self.access_key_id))
            .field("secret_access_key", &"[REDACTED]")
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("region", &self.region)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl TempSessionCredentials {
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_some_and(|exp| exp <= now)
    }
}

pub fn mask_access_key(key: &str) -> String {
    let trimmed = key.trim();
    if trimmed.len() <= 8 {
        return "****".to_string();
    }
    let prefix = &trimmed[..4];
    let suffix = &trimmed[trimmed.len() - 4..];
    format!("{prefix}••••{suffix}")
}

#[derive(Debug, Default, Clone)]
pub struct SessionCredentialCache {
    inner: Arc<RwLock<HashMap<String, TempSessionCredentials>>>,
}

impl SessionCredentialCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, space_id: &str, creds: TempSessionCredentials) {
        self.inner
            .write()
            .unwrap()
            .insert(space_id.to_string(), creds);
    }

    pub fn get(&self, space_id: &str) -> Option<TempSessionCredentials> {
        self.inner.read().unwrap().get(space_id).cloned()
    }

    pub fn remove(&self, space_id: &str) {
        self.inner.write().unwrap().remove(space_id);
    }
}
