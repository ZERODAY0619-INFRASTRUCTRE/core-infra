use std::io::{self, Error, ErrorKind};

// This is the single YAML document emitted by the pinned AI:GO version.
// Keep credentials out of both the generated file and the process arguments.
const SCRAPE: &str = r#"
metrics:
  enabled: true
  port: 9090
  path: /metrics
  auth:
    method: bearer
    bearer_token: "${ROUTER_SCRAPE_TOKEN}"
"#;

pub fn with_scrape_auth(mut config: String) -> io::Result<String> {
    if !config.lines().any(|line| line.starts_with("server:"))
        || config
            .lines()
            .any(|line| line.starts_with("metrics:") || line.trim() == "...")
    {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "Unexpected AI:GO config layout",
        ));
    }
    config.push_str(SCRAPE);
    Ok(config)
}

pub fn validate_token(raw: &str) -> io::Result<&str> {
    let token = raw.trim_end_matches(['\r', '\n']);
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "Expected a 32-byte hexadecimal scrape token",
        ));
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_provider_and_api_key_policy() {
        let base = "server:\n  workers: 2\napi_keys:\n  mode: blocking\nbackends: []";
        let rendered = with_scrape_auth(base.to_owned()).unwrap();
        assert!(rendered.starts_with(base));
        assert!(rendered.contains("\nmetrics:\n"));
        assert!(rendered.contains("method: bearer"));
        assert!(rendered.contains("${ROUTER_SCRAPE_TOKEN}"));
    }

    #[test]
    fn reject_ambiguous_settings() {
        for content in ["", "server: {}\nmetrics: {}", "server: {}\n..."] {
            assert!(with_scrape_auth(content.to_owned()).is_err());
        }
    }

    #[test]
    fn reject_wrong_credentials_without_echoing_them() {
        let token = "ab".repeat(32);
        assert_eq!(validate_token(&format!("{token}\n")).unwrap(), token);
        for value in [
            String::new(),
            "0123".repeat(15),
            "x".repeat(64),
            format!("{token}\nextra"),
        ] {
            assert!(validate_token(&value).is_err());
        }
    }
}
