use super::{
    account::{SERVICE_REALM, account_root},
    admin::CONSOLE,
};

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
    let lower = path.to_ascii_lowercase();
    if ["%2f", "%5c", "%00", "//"]
        .iter()
        .any(|s| lower.contains(s))
    {
        return Missing;
    }
    if account_root(path).is_some() {
        return Account;
    }
    if path.starts_with(concat!("/realms/", env!("PORTAL_REALM"), "/")) {
        return ServiceRealm;
    }
    match path {
        "/admin" | "/admin/" | "/admin/master/console" => Redirect,
        CONSOLE | "/admin/master/console/index.html" => Document,
        "/admin/serverinfo" | "/admin/realms" | "/admin/master/console/whoami" => Api,
        "/admin/master/console/messages.json"
        | "/admin/master/console/logout"
        | "/realms/master/.well-known/openid-configuration" => Read,
        _ if path.starts_with("/admin/realms/") => Api,
        _ if language_bundle(path) => Read,
        _ if theme_asset(path) => Asset,
        _ if login_action(path) => Form,
        _ => master_oidc(path),
    }
}

fn login_action(path: &str) -> bool {
    let action = path
        .strip_prefix("/realms/master/login-actions/")
        .and_then(|tail| tail.split('/').next());
    matches!(action, Some("authenticate" | "required-action" | "restart"))
}

fn master_oidc(path: &str) -> Route {
    match path.strip_prefix(OIDC) {
        Some("token") => Route::Token,
        Some("auth") => Route::Authorization,
        Some("certs") => Route::Read,
        Some("logout" | "logout/logout-confirm") => Route::Logout,
        Some(resource)
            if resource.starts_with("3p-cookies/")
                || resource.starts_with("login-status-iframe.html") =>
        {
            Route::Read
        }
        _ => Route::Missing,
    }
}

fn language_bundle(path: &str) -> bool {
    [
        "/resources/master/account/",
        concat!("/resources/", env!("PORTAL_REALM"), "/account/"),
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
