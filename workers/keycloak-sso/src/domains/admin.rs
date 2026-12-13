use serde_json::Value;
use url::{Position, Url};

pub const CONSOLE: &str = "/admin/master/console/";

pub fn has_bearer(authorization: &str) -> bool {
    authorization.split_once(' ').is_some_and(|(kind, value)| {
        kind.eq_ignore_ascii_case("Bearer")
            && !value.is_empty()
            && !value.chars().any(|c| c.is_whitespace() || c == ',')
    })
}

pub fn public_location(base: &Url, location: &str, public: &str, internal: &str) -> Option<String> {
    let destination = base.join(location).ok()?;
    (destination.origin().ascii_serialization() == internal)
        .then(|| format!("{public}{}", &destination[Position::BeforePath..]))
}

pub fn document(html: &str, public: &str, internal: &str) -> Option<String> {
    const OPEN: &str = "<script id=\"environment\" type=\"application/json\">";
    let (prefix, rest) = html.split_once(OPEN)?;
    if rest.contains(OPEN) {
        return None;
    }
    let (raw, suffix) = rest.split_once("</script>")?;
    let mut data: Value = serde_json::from_str(raw).ok()?;
    if data["realm"] != "master"
        || data["masterRealm"] != "master"
        || data["clientId"] != "security-admin-console"
        || data["consoleBaseUrl"].as_str()?.trim_end_matches('/') != CONSOLE.trim_end_matches('/')
        || !data["resourceUrl"].as_str()?.starts_with("/resources/")
    {
        return None;
    }
    // Keycloak retains the two legacy aliases for older themes and plans to remove them.
    for (field, required) in [
        ("serverBaseUrl", true),
        ("adminBaseUrl", true),
        ("authServerUrl", false),
        ("authUrl", false),
    ] {
        match data.get_mut(field) {
            Some(Value::String(url)) if url == public || url == internal => {
                public.clone_into(url);
            }
            None if !required => (),
            _ => return None,
        }
    }
    let encoded = serde_json::to_string(&data).ok()?.replace('<', "\\u003c");
    let output = format!("{prefix}{OPEN}{encoded}</script>{suffix}");
    (!output.contains(internal)).then_some(output)
}
