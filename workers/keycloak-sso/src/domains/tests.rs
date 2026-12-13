use super::{
    account::{ADMIN_ACCOUNT, SERVICE_ACCOUNT, SERVICE_REALM, document_redirect},
    admin, authentication, portal,
    routing::{Route, route},
};
use url::Url;

#[test]
fn account_documents_and_api_requests_use_different_entry_points() {
    for root in [SERVICE_ACCOUNT, ADMIN_ACCOUNT] {
        let bare = root.trim_end_matches('/');
        assert_eq!(route(bare), Route::Account);
        assert_eq!(route(&format!("{root}credentials")), Route::Account);
        assert_eq!(document_redirect(bare, "text/html", false), Some(root));
        assert_eq!(document_redirect(bare, "application/json", false), None);
        assert_eq!(document_redirect(bare, "text/html", true), None);
        assert_eq!(document_redirect(root, "text/html", false), None);
        assert_eq!(route(&format!("{root}nested%2Fpath")), Route::Missing);
    }
    assert_eq!(
        route(&format!(
            "/realms/{SERVICE_REALM}/protocol/openid-connect/auth"
        )),
        Route::ServiceRealm
    );
    assert_eq!(
        route("/realms/master/protocol/openid-connect/auth"),
        Route::Authorization
    );
}

#[test]
fn translations_are_read_only_and_distinct_from_versioned_assets() {
    for realm in ["master", SERVICE_REALM] {
        for theme in ["account", "admin"] {
            let prefix = format!("/resources/{realm}/{theme}/");
            assert_eq!(route(&format!("{prefix}ko-KR")), Route::Read);
            assert_eq!(route(&format!("{prefix}en/other")), Route::Missing);
        }
    }
    assert_eq!(
        route("/resources/v12345/admin/keycloak.v2/assets/module.js"),
        Route::Asset
    );
}

#[test]
fn master_sessions_only_accept_the_matching_console_callback() {
    let mut url =
        Url::parse("https://sso.example.invalid/realms/master/protocol/openid-connect/auth")
            .unwrap();
    url.set_query(Some("client_id=account-console&response_type=code&code_challenge=sample&code_challenge_method=S256"));
    let mut valid = url.clone();
    valid
        .query_pairs_mut()
        .append_pair("redirect_uri", url.join(ADMIN_ACCOUNT).unwrap().as_str());
    assert!(authentication::allowed_authorization(&valid));
    url.query_pairs_mut().append_pair(
        "redirect_uri",
        &format!("https://sso.example.invalid{SERVICE_ACCOUNT}"),
    );
    assert!(!authentication::allowed_authorization(&url));
    valid
        .query_pairs_mut()
        .append_pair("scope", "offline_access");
    assert!(!authentication::allowed_authorization(&valid));
}

#[test]
fn master_token_exchange_and_bearer_checks_are_independent() {
    let body = "client_id=account-console&grant_type=authorization_code";
    assert!(authentication::allowed_token_exchange(body));
    for extra in [
        "scope=offline_access",
        "grant_type=refresh_token",
        "username=test",
    ] {
        assert!(!authentication::allowed_token_exchange(&format!(
            "{body}&{extra}"
        )));
    }
    assert!(admin::has_bearer("Bearer sample"));
    assert!(!admin::has_bearer("Bearer first,second"));
    assert!(!admin::has_bearer("Bearer "));
}

#[test]
fn portal_modules_are_available_only_at_their_public_paths() {
    for path in [
        "/portal/account.js",
        "/portal/directory.js",
        "/portal/portal.js",
    ] {
        let (mime, script) = portal::asset(path).unwrap();
        assert!(mime.starts_with("text/javascript"));
        let script = std::str::from_utf8(script).unwrap();
        assert!(!script.contains("__SERVICE_REALM__"));
        assert!(!script.contains("__FEED_CHECK__"));
        assert!(!script.contains("__FEED_EDITOR__"));
    }
    assert!(portal::asset("/portal/account.js.map").is_none());
}
