//! The scrape token is independent of all inference credentials.
pub fn token(raw: &str) -> Option<&str> {
    let token = raw.trim_end_matches(['\r', '\n']);
    (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())).then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_invalid_scrape_tokens() {
        let valid = "ab".repeat(32);
        assert_eq!(token(&format!("{valid}\r\n")), Some(valid.as_str()));
        for value in [
            String::new(),
            "0123".repeat(15),
            "x".repeat(64),
            format!("{valid}\nextra"),
        ] {
            assert!(token(&value).is_none());
        }
    }
}
