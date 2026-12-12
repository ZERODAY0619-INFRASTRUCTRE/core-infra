use serde_json::Value;
use worker::Url;

pub const PREFIX: &str = "/_sso/keycloak";
pub const CHECK: &str = "/_sso/keycloak/check";
pub const START: &str = "/_sso/keycloak/oauth2/start";
pub const SIGN_OUT: &str = "/_sso/keycloak/oauth2/sign_out";
pub const PROVIDER: &str = "/_sso/keycloak/provider";
pub const APP: &str = "/_sso/keycloak/app";
pub const LANDING: &str = "/_sso/keycloak/check?view=discord-linked";
pub const CALLBACK: &str = "/api/v1/discord/callback-v2";
pub const GATE: &str = "__Secure-monitorss-sso";
pub const NATIVE: &str = "__Secure-monitorss-native";
pub const PENDING: &str = "__Secure-monitorss-discord-pending";
pub const MARKER: &str = "__Secure-monitorss-discord-route";
pub const PREFERENCE: &str = "__Host-monitorss-login";
pub const GATE_VERSION: &str = env!("MONITORSS_GATE_VERSION");
pub const EDITOR: &str = env!("MONITORSS_EDITOR_GROUP");

pub fn unique_query(url: &Url, name: &str) -> Option<String> {
    let mut values = url.query_pairs().filter(|(key, _)| key == name);
    let first = values.next()?.1.into_owned();
    values.next().is_none().then_some(first)
}

pub fn only_query(url: &Url, name: &str, value: &str) -> bool {
    url.query_pairs().count() == 1 && unique_query(url, name).as_deref() == Some(value)
}

pub fn empty_query(url: &Url) -> bool {
    url.query().unwrap_or_default().is_empty()
}

pub fn preference(header: &str) -> Option<&str> {
    let mut choices = header.split(';').filter_map(|raw| {
        let (name, value) = raw.trim().split_once('=')?;
        (name == PREFERENCE).then_some(value)
    });
    let selected = choices.next()?;
    (choices.next().is_none() && selected == "keycloak").then_some(selected)
}

pub fn gate_cookie(name: &str) -> bool {
    if name == GATE {
        return true;
    }
    let Some(suffix) = name.strip_prefix(GATE).and_then(|s| s.strip_prefix('_')) else {
        return false;
    };
    suffix == "csrf"
        || !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
        || suffix.strip_suffix("_csrf").is_some_and(|tag| {
            tag.len() == 8
                && tag
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        })
}

pub fn safe_cookie_value(value: &str) -> bool {
    !value
        .chars()
        .any(|c| c.is_whitespace() || c < ' ' || matches!(c, ';' | ','))
}

pub fn cookies(raw: &str, native: &str) -> Option<String> {
    let mut selected = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut extra = None;
    for part in raw.split(';') {
        let Some((name, value)) = part.trim().split_once('=') else {
            continue;
        };
        if name.is_empty() || (!gate_cookie(name) && name != native) {
            continue;
        }
        if !seen.insert(name) || !safe_cookie_value(value) {
            return None;
        }
        if gate_cookie(name) {
            selected.push(format!("{name}={value}"))
        } else {
            extra = Some(format!("session={value}"))
        }
    }
    selected.extend(extra);
    Some(selected.join("; "))
}

pub fn valid_uuid(s: &str, uppercase: bool) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit() && (uppercase || !b.is_ascii_uppercase())
            }
        })
}

pub fn native_state(raw: Option<&str>) -> bool {
    let Some(v) = raw.and_then(|s| serde_json::from_str::<Value>(s).ok()) else {
        return false;
    };
    v["path"].as_str() == Some(LANDING)
        && v["id"].as_str().is_some_and(|s| {
            valid_uuid(s, false) && s.as_bytes()[14] == b'4' && b"89ab".contains(&s.as_bytes()[19])
        })
}

pub fn valid_reader_route(url: &mut Url) -> bool {
    match url.path().strip_prefix(PREFIX).unwrap_or_default() {
        "/oauth2/callback" => url.query().map_or(0, |q| q.len() + 1) <= 8192,
        "/oauth2/start" | "/oauth2/sign_out" => {
            let dest = if url.path() == START { CHECK } else { "/feeds" };
            if !empty_query(url) && !only_query(url, "rd", dest) {
                return false;
            }
            url.query_pairs_mut().clear().append_pair("rd", dest);
            true
        }
        "/check" if empty_query(url) => true,
        "/check" if url.query_pairs().count() == 1 => {
            only_query(url, "flow", "discord-start") || only_query(url, "view", "discord-linked")
        }
        "/check" => {
            if url.query().map_or(0, |q| q.len() + 1) > 4096
                || !native_state(unique_query(url, "state").as_deref())
                || unique_query(url, "iss").as_deref() != Some("https://discord.com")
            {
                return false;
            }
            if let Some(code) = unique_query(url, "code") {
                return url.query_pairs().count() == 3
                    && !code.is_empty()
                    && code.len() <= 512
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b));
            }
            unique_query(url, "error").as_deref() == Some("access_denied")
                && url
                    .query_pairs()
                    .filter(|(k, _)| k == "error_description")
                    .count()
                    <= 1
                && url.query_pairs().all(|(k, _)| {
                    matches!(k.as_ref(), "state" | "iss" | "error" | "error_description")
                })
        }
        path @ ("/feeds" | "/profile") => {
            let allowed = url
                .query_pairs()
                .all(|(k, _)| k == "source" || (path == "/feeds" && k == "offset"));
            let source = url.query_pairs().any(|(k, _)| k == "source");
            let offset = url.query_pairs().any(|(k, _)| k == "offset");
            allowed
                && (!source || unique_query(url, "source").as_deref() == Some("discord"))
                && (!offset
                    || unique_query(url, "offset").is_some_and(|s| {
                        s == "0"
                            || (1..=8).contains(&s.len())
                                && !s.starts_with('0')
                                && s.bytes().all(|b| b.is_ascii_digit())
                    }))
        }
        "/restart" => empty_query(url),
        _ => false,
    }
}

pub fn client_page(path: &str) -> bool {
    crate::resume::screen(path).is_some()
}

pub fn target_path(url: &Url) -> Option<&str> {
    let path = url.path().strip_prefix(APP)?;
    let lower = path.to_ascii_lowercase();
    (url.query().map_or(0, |q| q.len() + 1) <= 8192
        && !["%2f", "%5c", "%2e", "//", "\\", "\r", "\n"]
            .iter()
            .any(|s| lower.contains(s))
        && (client_page(path)
            || path == "/feeds"
            || ["/feeds/", "/assets/", "/api/v1/"]
                .iter()
                .any(|p| path.starts_with(p))))
    .then_some(path)
}

pub fn asset_path(path: &str) -> bool {
    let Some((name, ext)) = path
        .strip_prefix("/assets/")
        .and_then(|p| p.rsplit_once('.'))
    else {
        return false;
    };
    matches!(ext, "js" | "css" | "ico")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        && name
            .match_indices('-')
            .any(|(i, _)| i > 0 && name.len() - i > 6)
}

pub fn attribute<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    value.split(';').skip(1).find_map(|raw| {
        let (key, val) = raw.trim().split_once('=').unwrap_or((raw.trim(), ""));
        key.trim().eq_ignore_ascii_case(name).then_some(val.trim())
    })
}

pub fn flag(value: &str, name: &str) -> bool {
    value
        .split(';')
        .skip(1)
        .any(|raw| raw.trim().eq_ignore_ascii_case(name))
}
