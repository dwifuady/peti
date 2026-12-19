use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::Command;

use aws_config::{BehaviorVersion, Region, SdkConfig};

use crate::auth::AuthError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    Sso,
    AssumeRole,
    CredentialProcess,
    Static,
    Unknown,
}

impl ProfileKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sso => "SSO",
            Self::AssumeRole => "Assume Role",
            Self::CredentialProcess => "Process",
            Self::Static => "Static",
            Self::Unknown => "Profile",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredProfile {
    pub name: String,
    pub region: Option<String>,
    pub sso_session: Option<String>,
    pub sso_start_url: Option<String>,
    pub sso_region: Option<String>,
    pub sso_account_id: Option<String>,
    pub sso_role_name: Option<String>,
    pub role_arn: Option<String>,
    pub source_profile: Option<String>,
    pub credential_process: Option<String>,
    pub has_static_credentials: bool,
    pub has_session_token: bool,
    pub kind: ProfileKind,
}

pub fn aws_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)?;
    Some(home.join(".aws"))
}

pub fn config_file_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("AWS_CONFIG_FILE") {
        let p = PathBuf::from(path);
        if !p.as_os_str().is_empty() {
            return Some(p);
        }
    }
    aws_dir().map(|d| d.join("config"))
}

pub fn credentials_file_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("AWS_SHARED_CREDENTIALS_FILE") {
        let p = PathBuf::from(path);
        if !p.as_os_str().is_empty() {
            return Some(p);
        }
    }
    aws_dir().map(|d| d.join("credentials"))
}

pub fn discover_aws_profiles() -> Vec<DiscoveredProfile> {
    let config_text = config_file_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let creds_text = credentials_file_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    parse_aws_config_and_credentials(&config_text, &creds_text)
}

pub fn parse_aws_config_and_credentials(
    config_text: &str,
    creds_text: &str,
) -> Vec<DiscoveredProfile> {
    let config_sections = parse_ini(config_text);
    let cred_sections = parse_ini(creds_text);

    let mut sso_sessions: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut profiles: BTreeMap<String, DiscoveredProfile> = BTreeMap::new();

    for (section, kv) in &config_sections {
        if let Some(session_name) = section.strip_prefix("sso-session ") {
            sso_sessions.insert(session_name.trim().to_string(), kv.clone());
        }
    }

    for (section, kv) in config_sections {
        if section.starts_with("sso-session ") || section.starts_with("services ") {
            continue;
        }
        let name = if let Some(rest) = section.strip_prefix("profile ") {
            rest.trim().to_string()
        } else {
            section.trim().to_string()
        };
        if name.is_empty() {
            continue;
        }

        let sso_session = kv.get("sso_session").cloned();
        let linked_session = sso_session.as_ref().and_then(|s| sso_sessions.get(s));

        let sso_start_url = kv
            .get("sso_start_url")
            .cloned()
            .or_else(|| linked_session.and_then(|s| s.get("sso_start_url").cloned()));
        let sso_region = kv
            .get("sso_region")
            .cloned()
            .or_else(|| linked_session.and_then(|s| s.get("sso_region").cloned()));

        let profile = DiscoveredProfile {
            name: name.clone(),
            region: kv.get("region").cloned(),
            sso_session,
            sso_start_url,
            sso_region,
            sso_account_id: kv.get("sso_account_id").cloned(),
            sso_role_name: kv.get("sso_role_name").cloned(),
            role_arn: kv.get("role_arn").cloned(),
            source_profile: kv.get("source_profile").cloned(),
            credential_process: kv.get("credential_process").cloned(),
            has_static_credentials: false,
            has_session_token: false,
            kind: ProfileKind::Unknown,
        };
        profiles.insert(name, profile);
    }

    for (section, kv) in cred_sections {
        let name = section.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let entry = profiles.entry(name.clone()).or_insert(DiscoveredProfile {
            name,
            region: None,
            sso_session: None,
            sso_start_url: None,
            sso_region: None,
            sso_account_id: None,
            sso_role_name: None,
            role_arn: None,
            source_profile: None,
            credential_process: None,
            has_static_credentials: false,
            has_session_token: false,
            kind: ProfileKind::Unknown,
        });
        if kv.contains_key("aws_access_key_id") && kv.contains_key("aws_secret_access_key") {
            entry.has_static_credentials = true;
        }
        if kv.contains_key("aws_session_token") {
            entry.has_session_token = true;
        }
        if entry.region.is_none() {
            entry.region = kv.get("region").cloned();
        }
    }

    for profile in profiles.values_mut() {
        profile.kind = if profile.sso_start_url.is_some() || profile.sso_session.is_some() {
            ProfileKind::Sso
        } else if profile.role_arn.is_some() {
            ProfileKind::AssumeRole
        } else if profile.credential_process.is_some() {
            ProfileKind::CredentialProcess
        } else if profile.has_static_credentials {
            ProfileKind::Static
        } else {
            ProfileKind::Unknown
        };
    }

    profiles.into_values().collect()
}

fn parse_ini(text: &str) -> Vec<(String, HashMap<String, String>)> {
    let mut sections: Vec<(String, HashMap<String, String>)> = Vec::new();
    let mut current: Option<(String, HashMap<String, String>)> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if let Some(prev) = current.take() {
                sections.push(prev);
            }
            current = Some((name.trim().to_string(), HashMap::new()));
            continue;
        }
        if let Some((_, ref mut map)) = current
            && let Some((k, v)) = line.split_once('=')
        {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if !key.is_empty() {
                map.insert(key, val);
            }
        }
    }
    if let Some(last) = current {
        sections.push(last);
    }
    sections
}

pub async fn load_profile_sdk_config(
    profile_name: &str,
    region_override: Option<&str>,
) -> Result<SdkConfig, AuthError> {
    let trimmed = profile_name.trim();
    if trimmed.is_empty() {
        return Err(AuthError::Config("AWS profile name is empty".to_string()));
    }
    let mut loader = aws_config::defaults(BehaviorVersion::latest()).profile_name(trimmed);
    if let Some(region) = region_override.map(str::trim).filter(|s| !s.is_empty()) {
        loader = loader.region(Region::new(region.to_string()));
    }
    let cfg = loader.load().await;
    Ok(cfg)
}

#[derive(Debug, Clone)]
pub struct RefreshCommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub success: bool,
}

pub fn run_refresh_command(command: &str) -> Result<RefreshCommandOutput, AuthError> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(AuthError::Config("refresh command is empty".to_string()));
    }

    #[cfg(target_os = "windows")]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = Command::new("cmd");
        c.args(["/C", trimmed]).creation_flags(CREATE_NO_WINDOW);
        c
    };

    #[cfg(not(target_os = "windows"))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", trimmed]);
        c
    };

    let output = cmd.output().map_err(|e| AuthError::Io(e.to_string()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let success = output.status.success();
    let exit_code = output.status.code();

    Ok(RefreshCommandOutput {
        stdout,
        stderr,
        exit_code,
        success,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_sso_assume_role_process_and_static_profiles() {
        let config = r#"
[default]
region = us-east-1

[sso-session corp]
sso_start_url = https://corp.awsapps.com/start
sso_region = us-east-1

[profile dev-sso]
sso_session = corp
sso_account_id = 123456789012
sso_role_name = ReadOnlyAccess
region = ap-southeast-1

[profile prod-role]
role_arn = arn:aws:iam::999999999999:role/Admin
source_profile = default
region = us-west-2

[profile saml-okta]
credential_process = okta-aws-cli --profile saml-okta
region = eu-central-1
"#;

        let creds = r#"
[default]
aws_access_key_id = AKIAEXAMPLE
aws_secret_access_key = SECRETEXAMPLE

[temp-only]
aws_access_key_id = ASIAEXAMPLE
aws_secret_access_key = TEMPSECRET
aws_session_token = TEMPTOKEN
region = eu-west-1
"#;

        let profiles = parse_aws_config_and_credentials(config, creds);
        let find = |name: &str| profiles.iter().find(|p| p.name == name).unwrap();

        let default = find("default");
        assert_eq!(default.kind, ProfileKind::Static);
        assert!(default.has_static_credentials);
        assert_eq!(default.region.as_deref(), Some("us-east-1"));

        let sso = find("dev-sso");
        assert_eq!(sso.kind, ProfileKind::Sso);
        assert_eq!(
            sso.sso_start_url.as_deref(),
            Some("https://corp.awsapps.com/start")
        );
        assert_eq!(sso.sso_region.as_deref(), Some("us-east-1"));
        assert_eq!(sso.sso_account_id.as_deref(), Some("123456789012"));
        assert_eq!(sso.sso_role_name.as_deref(), Some("ReadOnlyAccess"));

        let role = find("prod-role");
        assert_eq!(role.kind, ProfileKind::AssumeRole);
        assert_eq!(role.source_profile.as_deref(), Some("default"));

        let proc_prof = find("saml-okta");
        assert_eq!(proc_prof.kind, ProfileKind::CredentialProcess);

        let temp = find("temp-only");
        assert_eq!(temp.kind, ProfileKind::Static);
        assert!(temp.has_session_token);
        assert_eq!(temp.region.as_deref(), Some("eu-west-1"));
    }
}
