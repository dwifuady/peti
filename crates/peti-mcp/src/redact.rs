pub const REDACTED: &str = "[REDACTED]";

const SENSITIVE_KEYS: &[&str] = &[
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "aws_secret_access_key",
    "aws_session_token",
    "secretAccessKey",
    "sessionToken",
    "X-Amz-Security-Token",
];

/// Scrub known AWS credential fields, env vars, headers, JSON fields, and query
/// parameters from text before returning it in MCP responses or errors.
pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = input.to_string();
    for key in SENSITIVE_KEYS {
        out = redact_key_occurrences(&out, key);
    }
    out
}

/// Scrub both known AWS credential patterns and any exact secret values collected
/// from the credential store or active session cache.
pub fn redact_sensitive_text_with_secrets(input: &str, secrets: &[String]) -> String {
    let mut out = input.to_string();
    for secret in secrets {
        let trimmed = secret.trim();
        if trimmed.len() >= 4 {
            out = out.replace(trimmed, REDACTED);
        }
    }
    redact_sensitive_text(&out)
}

fn redact_key_occurrences(input: &str, key: &str) -> String {
    let lower_input = input.to_ascii_lowercase();
    let lower_key = key.to_ascii_lowercase();
    let key_len = lower_key.len();

    let mut result = String::with_capacity(input.len());
    let mut cursor = 0usize;

    while let Some(rel_idx) = lower_input[cursor..].find(&lower_key) {
        let start = cursor + rel_idx;
        let end = start + key_len;

        // Avoid partial identifier matches (e.g. "my_aws_session_token_id").
        let prev_is_ident = input[..start]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let next_is_ident = input[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');

        if prev_is_ident || next_is_ident {
            result.push_str(&input[cursor..end]);
            cursor = end;
            continue;
        }

        // Preserve the key and check for delimiter syntax immediately following it.
        let mut pos = end;
        let bytes = input.as_bytes();

        // Optional closing quote for JSON keys like `"secretAccessKey": "..."`.
        let key_quoted = if pos < bytes.len() && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
            let quote = bytes[pos];
            pos += 1;
            Some(quote)
        } else {
            None
        };

        // Optional horizontal whitespace before ':' or '='.
        while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
            pos += 1;
        }

        if pos >= bytes.len() || (bytes[pos] != b'=' && bytes[pos] != b':') {
            result.push_str(&input[cursor..end]);
            cursor = end;
            continue;
        }

        let delim = bytes[pos];
        pos += 1;

        // Optional horizontal whitespace after delimiter.
        while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
            pos += 1;
        }

        // Copy up through delimiter and any whitespace.
        result.push_str(&input[cursor..pos]);

        if pos >= bytes.len() {
            cursor = pos;
            continue;
        }

        // Query parameter or header or JSON or env value.
        let is_query_param =
            delim == b'=' && start > 0 && (bytes[start - 1] == b'?' || bytes[start - 1] == b'&');

        if bytes[pos] == b'"' || bytes[pos] == b'\'' {
            let q = bytes[pos];
            result.push(q as char);
            let val_start = pos + 1;
            let mut val_end = val_start;
            while val_end < bytes.len() {
                if bytes[val_end] == b'\\' && val_end + 1 < bytes.len() {
                    val_end += 2;
                    continue;
                }
                if bytes[val_end] == q {
                    break;
                }
                val_end += 1;
            }
            result.push_str(REDACTED);
            if val_end < bytes.len() {
                result.push(q as char);
                cursor = val_end + 1;
            } else {
                cursor = val_end;
            }
        } else if key_quoted.is_some() && delim == b':' {
            // Unquoted JSON-like value (rare, e.g. null/token without quotes).
            let val_start = pos;
            let mut val_end = val_start;
            while val_end < bytes.len()
                && !matches!(bytes[val_end], b',' | b'}' | b']' | b'\r' | b'\n')
            {
                val_end += 1;
            }
            result.push_str(REDACTED);
            cursor = val_end;
        } else if is_query_param {
            let mut val_end = pos;
            while val_end < bytes.len()
                && !matches!(
                    bytes[val_end],
                    b'&' | b'#' | b'"' | b'\'' | b' ' | b'\t' | b'\r' | b'\n' | b')' | b'>'
                )
            {
                val_end += 1;
            }
            result.push_str(REDACTED);
            cursor = val_end;
        } else {
            // Unquoted env var / INI / header / debug trace value.
            let mut val_end = pos;
            while val_end < bytes.len()
                && !matches!(bytes[val_end], b'\r' | b'\n' | b';' | b',' | b'}' | b']')
            {
                // Stop before a trailing space followed by another key/flag or quote end.
                if delim == b'=' && matches!(bytes[val_end], b' ' | b'\t' | b'&' | b'"' | b'\'') {
                    break;
                }
                val_end += 1;
            }
            result.push_str(REDACTED);
            cursor = val_end;
        }
    }

    result.push_str(&input[cursor..]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_env_vars_and_powershell() {
        let input = "export AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n\
                     $env:AWS_SESSION_TOKEN=\"FwoGZXIvYXdzEBYaDExampleToken123\"\n\
                     set aws_secret_access_key=abcDEF123456";
        let out = redact_sensitive_text(input);
        assert!(!out.contains("wJalrXUtnFEMI"));
        assert!(!out.contains("FwoGZXIvYXdzEBYaDExampleToken123"));
        assert!(!out.contains("abcDEF123456"));
        assert!(out.contains("AWS_SECRET_ACCESS_KEY=[REDACTED]"));
        assert!(out.contains("AWS_SESSION_TOKEN=\"[REDACTED]\""));
        assert!(out.contains("aws_secret_access_key=[REDACTED]"));
    }

    #[test]
    fn redacts_ini_and_json_credentials() {
        let ini = "[default]\naws_access_key_id = AKIAIOSFODNN7EXAMPLE\n\
                   aws_secret_access_key = secretIniValue987\n\
                   aws_session_token = iniSessionTokenXYZ\n";
        let out_ini = redact_sensitive_text(ini);
        assert!(out_ini.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(!out_ini.contains("secretIniValue987"));
        assert!(!out_ini.contains("iniSessionTokenXYZ"));
        assert!(out_ini.contains("aws_secret_access_key = [REDACTED]"));
        assert!(out_ini.contains("aws_session_token = [REDACTED]"));

        let json =
            r#"{"secretAccessKey":"jsonSecretValue456","sessionToken":"jsonTok789","ok":true}"#;
        let out_json = redact_sensitive_text(json);
        assert!(!out_json.contains("jsonSecretValue456"));
        assert!(!out_json.contains("jsonTok789"));
        assert!(out_json.contains(r#""secretAccessKey":"[REDACTED]""#));
        assert!(out_json.contains(r#""sessionToken":"[REDACTED]""#));
        assert!(out_json.contains(r#""ok":true"#));
    }

    #[test]
    fn redacts_query_and_header_security_tokens() {
        let url = "https://bucket.s3.amazonaws.com/key?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Security-Token=IQoJb3JpZ2luX2Vj%2F%2F%2F&X-Amz-Expires=3600";
        let out_url = redact_sensitive_text(url);
        assert!(!out_url.contains("IQoJb3JpZ2luX2Vj"));
        assert!(out_url.contains("X-Amz-Security-Token=[REDACTED]"));
        assert!(out_url.contains("X-Amz-Expires=3600"));

        let header = "X-Amz-Security-Token: HeaderTokenValue==\nContent-Type: text/plain";
        let out_hdr = redact_sensitive_text(header);
        assert!(!out_hdr.contains("HeaderTokenValue=="));
        assert!(out_hdr.contains("X-Amz-Security-Token: [REDACTED]"));
        assert!(out_hdr.contains("Content-Type: text/plain"));
    }

    #[test]
    fn redacts_raw_secret_values_from_store() {
        let secrets = vec!["my-super-raw-secret-key-999".to_string()];
        let err = "SDK failure mentioning my-super-raw-secret-key-999 in trace";
        let out = redact_sensitive_text_with_secrets(err, &secrets);
        assert!(!out.contains("my-super-raw-secret-key-999"));
        assert!(out.contains(REDACTED));
    }
}
