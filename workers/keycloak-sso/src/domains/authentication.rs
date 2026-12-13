use super::{account::ADMIN_ACCOUNT, admin::CONSOLE};
use url::{Url, form_urlencoded};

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
        Some("account-console") => Some(ADMIN_ACCOUNT),
        _ => None,
    }
}

pub fn allowed_authorization(url: &Url) -> bool {
    let fields = Fields(url.query().unwrap_or_default());
    let Some(prefix) = redirect_prefix(fields.one("client_id").as_deref()) else {
        return false;
    };
    let callback = fields.one("redirect_uri").and_then(|s| Url::parse(&s).ok());
    fields.one("response_type").as_deref() == Some("code")
        && fields.one("code_challenge_method").as_deref() == Some("S256")
        && fields.one("code_challenge").is_some()
        && fields.online_scope()
        && callback.is_some_and(|callback| {
            callback.origin() == url.origin()
                && callback.username().is_empty()
                && callback.password().is_none()
                && callback.path().starts_with(prefix)
        })
}

pub fn allowed_token_exchange(body: &str) -> bool {
    let fields = Fields(body);
    redirect_prefix(fields.one("client_id").as_deref()).is_some()
        && matches!(
            fields.one("grant_type").as_deref(),
            Some("authorization_code" | "refresh_token")
        )
        && fields.online_scope()
        && ![
            "client_assertion",
            "client_secret",
            "username",
            "password",
            "subject_token",
            "requested_token_type",
        ]
        .iter()
        .any(|k| fields.has(k))
}

pub fn native_form_target(url: &Url) -> bool {
    if url.path() == "/realms/master/protocol/openid-connect/logout/logout-confirm" {
        return true;
    }
    let fields = Fields(url.query().unwrap_or_default());
    matches!(
        url.path(),
        "/realms/master/login-actions/authenticate"
            | "/realms/master/login-actions/required-action"
    ) && redirect_prefix(fields.one("client_id").as_deref()).is_some()
        && fields.one("session_code").is_some()
        && fields.one("tab_id").is_some()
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
