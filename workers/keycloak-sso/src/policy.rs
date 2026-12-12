use url::{Url, form_urlencoded};

pub const CONSOLE: &str = "/admin/master/console/";
pub const ACCOUNT: &str = "/realms/master/account/";
const SERVICE_REALM: &str = env!("PORTAL_REALM");
const OIDC: &str = "/realms/master/protocol/openid-connect/";

#[derive(PartialEq, Eq, Debug)]
pub enum Route {
    ServiceRealm,
    Asset,
    Redirect,
    Document,
    Token,
    Authorization,
    Api,
    Read,
    Form,
    Account,
    Logout,
    Missing,
}

fn theme_asset(path: &str) -> bool {
    let Some(resource) = path.strip_prefix("/resources/") else {
        return false;
    };
    let mut parts = resource.splitn(4, '/');
    let tag = parts.next().unwrap_or_default();
    let kind = parts.next().unwrap_or_default();
    let theme = parts.next().unwrap_or_default();
    let file = parts.next().unwrap_or_default();
    !matches!(tag, "master" | SERVICE_REALM)
        && !tag.is_empty()
        && tag.len() <= 64
        && tag
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        && matches!(
            kind,
            "admin" | "account" | "login" | "common" | "email" | "welcome"
        )
        && !theme.is_empty()
        && theme
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
        && !file.is_empty()
}

pub fn route(path: &str) -> Route {
    use Route::*;
    if path.starts_with(concat!("/realms/", env!("PORTAL_REALM"), "/")) {
        return ServiceRealm;
    }
    let lower = path.to_ascii_lowercase();
    if ["%2f", "%5c", "%00", "//"]
        .iter()
        .any(|s| lower.contains(s))
    {
        return Missing;
    }
    match path {
        "/admin" | "/admin/" | "/admin/master/console" => Redirect,
        CONSOLE | "/admin/master/console/index.html" => Document,
        "/admin/serverinfo" | "/admin/realms" | "/admin/master/console/whoami" => Api,
        "/admin/master/console/messages.json"
        | "/admin/master/console/logout"
        | "/realms/master/.well-known/openid-configuration" => Read,
        "/realms/master/account" => Account,
        _ if path.starts_with("/admin/realms/") => Api,
        _ if path.starts_with(ACCOUNT) => Account,
        _ if language_bundle(path) => Read,
        _ if theme_asset(path) => Asset,
        _ if path
            .strip_prefix("/realms/master/login-actions/")
            .is_some_and(|p| {
                matches!(
                    p.split('/').next(),
                    Some("authenticate" | "required-action" | "restart")
                )
            }) =>
        {
            Form
        }
        _ => match path.strip_prefix(OIDC) {
            Some("token") => Token,
            Some("auth") => Authorization,
            Some("certs") => Read,
            Some("logout" | "logout/logout-confirm") => Logout,
            Some(p)
                if p.starts_with("3p-cookies/") || p.starts_with("login-status-iframe.html") =>
            {
                Read
            }
            _ => Missing,
        },
    }
}

pub fn language_bundle(path: &str) -> bool {
    [
        "/resources/master/account/",
        "/resources/master/admin/",
        concat!("/resources/", env!("PORTAL_REALM"), "/admin/"),
    ]
    .iter()
    .any(|prefix| {
        path.strip_prefix(prefix).is_some_and(|tag| {
            !tag.is_empty()
                && tag.len() <= 35
                && tag
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
    })
}

struct Fields<'a>(&'a str);
impl Fields<'_> {
    fn one(&self, key: &str) -> Option<String> {
        let mut matches = form_urlencoded::parse(self.0.as_bytes()).filter(|(k, _)| k == key);
        let value = matches.next()?.1;
        if matches.next().is_some() || value.is_empty() {
            None
        } else {
            Some(value.into_owned())
        }
    }
    fn has(&self, key: &str) -> bool {
        form_urlencoded::parse(self.0.as_bytes()).any(|(k, _)| k == key)
    }
    fn online_scope(&self) -> bool {
        let mut scopes = form_urlencoded::parse(self.0.as_bytes()).filter(|(k, _)| k == "scope");
        let allowed = scopes
            .next()
            .is_none_or(|(_, v)| !v.split_whitespace().any(|s| s == "offline_access"));
        allowed && scopes.next().is_none()
    }
}

fn redirect_prefix(client: Option<&str>) -> Option<&'static str> {
    match client {
        Some("security-admin-console") => Some(CONSOLE),
        Some("account-console") => Some(ACCOUNT),
        _ => None,
    }
}

pub fn allowed_auth(url: &Url) -> bool {
    let f = Fields(url.query().unwrap_or_default());
    let Some(prefix) = redirect_prefix(f.one("client_id").as_deref()) else {
        return false;
    };
    let callback = f.one("redirect_uri").and_then(|s| Url::parse(&s).ok());
    f.one("response_type").as_deref() == Some("code")
        && f.one("code_challenge_method").as_deref() == Some("S256")
        && f.one("code_challenge").is_some()
        && f.online_scope()
        && callback.is_some_and(|u| {
            u.origin() == url.origin()
                && u.username().is_empty()
                && u.password().is_none()
                && u.path().starts_with(prefix)
        })
}

pub fn allowed_token(body: &str) -> bool {
    let f = Fields(body);
    redirect_prefix(f.one("client_id").as_deref()).is_some()
        && matches!(
            f.one("grant_type").as_deref(),
            Some("authorization_code" | "refresh_token")
        )
        && f.online_scope()
        && ![
            "client_assertion",
            "client_secret",
            "username",
            "password",
            "subject_token",
            "requested_token_type",
        ]
        .iter()
        .any(|k| f.has(k))
}

pub fn native_form_target(url: &Url) -> bool {
    if url.path() == "/realms/master/protocol/openid-connect/logout/logout-confirm" {
        return true;
    }
    let f = Fields(url.query().unwrap_or_default());
    matches!(
        url.path(),
        "/realms/master/login-actions/authenticate"
            | "/realms/master/login-actions/required-action"
    ) && redirect_prefix(f.one("client_id").as_deref()).is_some()
        && f.one("session_code").is_some()
        && f.one("tab_id").is_some()
}

pub fn keycloak_cookies(header: &str) -> String {
    header
        .split(';')
        .map(str::trim)
        .filter(|part| {
            part.split_once('=').is_some_and(|(name, _)| {
                matches!(
                    name,
                    "AUTH_SESSION_ID"
                        | "AUTH_SESSION_ID_LEGACY"
                        | "KC_AUTH_SESSION_HASH"
                        | "KC_RESTART"
                        | "KC_STATE_CHECKER"
                        | "KEYCLOAK_IDENTITY"
                        | "KEYCLOAK_IDENTITY_LEGACY"
                        | "KEYCLOAK_LOCALE"
                        | "KEYCLOAK_REMEMBER_ME"
                        | "KEYCLOAK_SESSION"
                        | "KEYCLOAK_SESSION_LEGACY"
                )
            })
        })
        .collect::<Vec<_>>()
        .join("; ")
}
