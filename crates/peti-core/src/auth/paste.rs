use std::fmt;

use thiserror::Error;

use crate::auth::{TempSessionCredentials, mask_access_key};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PasteError {
    #[error("no AWS credentials found in pasted text")]
    Empty,
    #[error("missing AWS_ACCESS_KEY_ID")]
    MissingAccessKeyId,
    #[error("missing AWS_SECRET_ACCESS_KEY")]
    MissingSecretAccessKey,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ParsedTempCredentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    pub region: Option<String>,
}

impl fmt::Debug for ParsedTempCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedTempCredentials")
            .field("access_key_id", &mask_access_key(&self.access_key_id))
            .field("secret_access_key", &"[REDACTED]")
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("region", &self.region)
            .finish()
    }
}

impl ParsedTempCredentials {
    pub fn into_session_credentials(self) -> TempSessionCredentials {
        TempSessionCredentials {
            access_key_id: self.access_key_id,
            secret_access_key: self.secret_access_key,
            session_token: self.session_token,
            region: self.region,
            expires_at: None,
        }
    }
}

/// Parses pasted AWS credentials from:
/// - Bash/zsh: `export AWS_ACCESS_KEY_ID="ASIA..."`
/// - PowerShell: `$env:AWS_ACCESS_KEY_ID="ASIA..."`
/// - Windows CMD: `set AWS_ACCESS_KEY_ID=ASIA...`
/// - INI / `~/.aws/credentials`: `aws_access_key_id = ASIA...`
pub fn parse_pasted_credentials(input: &str) -> Result<ParsedTempCredentials, PasteError> {
    let mut access_key_id: Option<String> = None;
    let mut secret_access_key: Option<String> = None;
    let mut session_token: Option<String> = None;
    let mut region: Option<String> = None;
    let mut saw_any_pair = false;

    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with(';')
            || line.starts_with('[')
        {
            continue;
        }
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("REM ") {
            continue;
        }

        // Strip common shell assignment prefixes.
        let stripped = if let Some(rest) = strip_prefix_case_insensitive(line, "export ") {
            rest.trim()
        } else if let Some(rest) = strip_prefix_case_insensitive(line, "$env:") {
            rest.trim()
        } else if let Some(rest) = strip_prefix_case_insensitive(line, "set ") {
            rest.trim()
        } else {
            line
        };

        // Handle CMD `set "KEY=VAL"`
        let stripped =
            if stripped.starts_with('"') && stripped.ends_with('"') && stripped.len() >= 2 {
                &stripped[1..stripped.len() - 1]
            } else {
                stripped
            };

        let Some((raw_key, raw_val)) = stripped.split_once('=') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_uppercase();
        let val = unquote(raw_val.trim());
        if val.is_empty() {
            continue;
        }
        saw_any_pair = true;

        match key.as_str() {
            "AWS_ACCESS_KEY_ID" => access_key_id = Some(val),
            "AWS_SECRET_ACCESS_KEY" => secret_access_key = Some(val),
            "AWS_SESSION_TOKEN" | "AWS_SECURITY_TOKEN" => session_token = Some(val),
            "AWS_DEFAULT_REGION" | "AWS_REGION" | "REGION" => region = Some(val),
            _ => {}
        }
    }

    if !saw_any_pair && access_key_id.is_none() && secret_access_key.is_none() {
        return Err(PasteError::Empty);
    }

    let access_key_id = access_key_id.ok_or(PasteError::MissingAccessKeyId)?;
    let secret_access_key = secret_access_key.ok_or(PasteError::MissingSecretAccessKey)?;

    Ok(ParsedTempCredentials {
        access_key_id,
        secret_access_key,
        session_token,
        region,
    })
}

fn strip_prefix_case_insensitive<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn unquote(val: &str) -> String {
    let bytes = val.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        val[1..val.len() - 1].trim().to_string()
    } else {
        val.trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bash_export_credentials() {
        let input = r#"
export AWS_ACCESS_KEY_ID="ASIAEXAMPLE123456"
export AWS_SECRET_ACCESS_KEY="wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
export AWS_SESSION_TOKEN='IQoJb3JpZ2luX2VjEexample'
export AWS_DEFAULT_REGION=ap-southeast-1
"#;
        let parsed = parse_pasted_credentials(input).unwrap();
        assert_eq!(parsed.access_key_id, "ASIAEXAMPLE123456");
        assert_eq!(
            parsed.secret_access_key,
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
        );
        assert_eq!(
            parsed.session_token.as_deref(),
            Some("IQoJb3JpZ2luX2VjEexample")
        );
        assert_eq!(parsed.region.as_deref(), Some("ap-southeast-1"));
    }

    #[test]
    fn parses_powershell_env_credentials() {
        let input = r#"
$env:AWS_ACCESS_KEY_ID="ASIAWINDOWS0001"
$env:AWS_SECRET_ACCESS_KEY="secretWindowsValue"
$env:AWS_SESSION_TOKEN="tokenWindowsValue"
$env:AWS_REGION="eu-west-1"
"#;
        let parsed = parse_pasted_credentials(input).unwrap();
        assert_eq!(parsed.access_key_id, "ASIAWINDOWS0001");
        assert_eq!(parsed.secret_access_key, "secretWindowsValue");
        assert_eq!(parsed.session_token.as_deref(), Some("tokenWindowsValue"));
        assert_eq!(parsed.region.as_deref(), Some("eu-west-1"));
    }

    #[test]
    fn parses_cmd_set_and_ini_credentials() {
        let cmd = r#"
REM AWS temp creds
set AWS_ACCESS_KEY_ID=ASIACMD123456
set "AWS_SECRET_ACCESS_KEY=cmdSecret"
set AWS_SESSION_TOKEN=cmdToken
"#;
        let parsed_cmd = parse_pasted_credentials(cmd).unwrap();
        assert_eq!(parsed_cmd.access_key_id, "ASIACMD123456");
        assert_eq!(parsed_cmd.secret_access_key, "cmdSecret");
        assert_eq!(parsed_cmd.session_token.as_deref(), Some("cmdToken"));

        let ini = r#"
[default]
aws_access_key_id = ASIAINI99999
aws_secret_access_key = iniSecretKey
aws_session_token = iniSessionToken
region = us-west-2
"#;
        let parsed_ini = parse_pasted_credentials(ini).unwrap();
        assert_eq!(parsed_ini.access_key_id, "ASIAINI99999");
        assert_eq!(parsed_ini.secret_access_key, "iniSecretKey");
        assert_eq!(parsed_ini.session_token.as_deref(), Some("iniSessionToken"));
        assert_eq!(parsed_ini.region.as_deref(), Some("us-west-2"));
    }

    #[test]
    fn rejects_malformed_inputs_and_redacts_debug() {
        assert_eq!(parse_pasted_credentials(""), Err(PasteError::Empty));
        assert_eq!(
            parse_pasted_credentials("just some random text"),
            Err(PasteError::Empty)
        );
        assert_eq!(
            parse_pasted_credentials("export AWS_ACCESS_KEY_ID=ASIAONLY"),
            Err(PasteError::MissingSecretAccessKey)
        );
        assert_eq!(
            parse_pasted_credentials("export AWS_SECRET_ACCESS_KEY=SECRETONLY"),
            Err(PasteError::MissingAccessKeyId)
        );

        let parsed = parse_pasted_credentials(
            "export AWS_ACCESS_KEY_ID=ASIA1234567890ABCD\nexport AWS_SECRET_ACCESS_KEY=TOP_SECRET_VALUE\nexport AWS_SESSION_TOKEN=TOP_TOKEN_VALUE",
        )
        .unwrap();
        let debug = format!("{parsed:?}");
        assert!(!debug.contains("TOP_SECRET_VALUE"));
        assert!(!debug.contains("TOP_TOKEN_VALUE"));
        assert!(debug.contains("[REDACTED]"));
        assert!(debug.contains("ASIA••••ABCD"));
    }
}
