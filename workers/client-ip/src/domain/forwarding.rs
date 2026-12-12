pub(crate) const ADDRESS: &str = "x-tomori-client-ip";
pub(crate) const PROOF: &str = "x-tomori-edge-auth";

/// Some upstreams map underscores to hyphens. Remove both spellings before forwarding.
pub(crate) fn replace_header(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace('_', "-");
    matches!(
        name.as_str(),
        ADDRESS
            | PROOF
            | "host"
            | "forwarded"
            | "client-ip"
            | "x-client-ip"
            | "x-real-ip"
            | "true-client-ip"
            | "x-cluster-client-ip"
            | "x-original-forwarded-for"
            | "x-envoy-external-address"
            | "cf-connecting-ip"
            | "cf-connecting-ipv6"
            | "cf-pseudo-ipv4"
            | "x-forwarded"
    ) || name.starts_with("x-forwarded-")
}

pub(crate) fn valid_secret(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_forwarding_aliases_but_preserves_application_headers() {
        for key in [
            "Host",
            "X_Forwarded_For",
            "X-Real-IP",
            "Forwarded",
            "True-Client-IP",
            "CF-Connecting-IPv6",
            "X_Tomori-Client_IP",
            "X-Tomori-Edge-Auth",
        ] {
            assert!(replace_header(key));
        }
        for key in [
            "Authorization",
            "Cookie",
            "Content-Type",
            "Origin",
            "Upgrade",
            "Range",
        ] {
            assert!(!replace_header(key));
        }
    }

    #[test]
    fn missing_or_malformed_bindings_fail_closed() {
        assert!(!valid_secret(""));
        assert!(!valid_secret(&"f".repeat(63)));
        assert!(!valid_secret(&"z".repeat(64)));
        assert!(valid_secret(&"a1".repeat(32)));
    }
}
