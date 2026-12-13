pub fn asset(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match path {
        "/" => (
            "text/html; charset=utf-8",
            include_str!(concat!(env!("OUT_DIR"), "/index.html")),
        ),
        "/portal/" => (
            "text/html; charset=utf-8",
            include_str!("../../portal/portal.html"),
        ),
        "/portal/signed-out" => (
            "text/html; charset=utf-8",
            include_str!("../../portal/signed-out.html"),
        ),
        "/portal/portal.js" => (
            "text/javascript; charset=utf-8",
            include_str!(concat!(env!("OUT_DIR"), "/portal.js")),
        ),
        "/portal/account.js" => (
            "text/javascript; charset=utf-8",
            include_str!("../../portal/account.js"),
        ),
        "/portal/directory.js" => (
            "text/javascript; charset=utf-8",
            include_str!(concat!(env!("OUT_DIR"), "/directory.js")),
        ),
        "/portal/keycloak.js" => (
            "text/javascript; charset=utf-8",
            include_str!("../../portal/keycloak.js"),
        ),
        "/portal/keycloak-license.txt" => (
            "text/plain; charset=utf-8",
            include_str!("../../portal/LICENSE-keycloak-js"),
        ),
        "/portal/portal.css" => (
            "text/css; charset=utf-8",
            include_str!("../../portal/portal.css"),
        ),
        _ => return None,
    })
}
