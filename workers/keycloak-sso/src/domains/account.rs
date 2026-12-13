pub const ADMIN_ACCOUNT: &str = "/realms/master/account/";
pub const SERVICE_REALM: &str = env!("PORTAL_REALM");
pub const SERVICE_ACCOUNT: &str = concat!("/realms/", env!("PORTAL_REALM"), "/account/");

pub fn account_root(path: &str) -> Option<&'static str> {
    [ADMIN_ACCOUNT, SERVICE_ACCOUNT]
        .into_iter()
        .find(|root| path == root.trim_end_matches('/') || path.starts_with(root))
}

/// Only the browser document needs a trailing slash for the OIDC callback.
/// Bearer requests to the same path use Keycloak's account REST API.
pub fn document_redirect(
    path: &str,
    accept: &str,
    has_authorization: bool,
) -> Option<&'static str> {
    if has_authorization
        || path.ends_with('/')
        || !accept.split(',').any(|part| {
            part.split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/html"))
        })
    {
        return None;
    }
    account_root(path).filter(|root| path == root.trim_end_matches('/'))
}
