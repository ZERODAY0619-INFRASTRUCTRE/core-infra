pub const FAVICON_PATH: &str = "/favicon.ico";
pub const LOGO_PATH: &str = "/portal/tomori.png";

pub fn handles(path: &str) -> bool {
    matches!(path, "/" | FAVICON_PATH) || path.starts_with("/portal/")
}

pub fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match path {
        "/" => (
            "text/html; charset=utf-8",
            include_bytes!(concat!(env!("OUT_DIR"), "/index.html")),
        ),
        "/portal/" => (
            "text/html; charset=utf-8",
            include_bytes!("../../portal/portal.html"),
        ),
        FAVICON_PATH => ("image/x-icon", include_bytes!("../../portal/favicon.ico")),
        LOGO_PATH => ("image/png", include_bytes!("../../portal/tomori.png")),
        "/portal/signed-out" => (
            "text/html; charset=utf-8",
            include_bytes!("../../portal/signed-out.html"),
        ),
        "/portal/portal.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!(concat!(env!("OUT_DIR"), "/portal.js")),
        ),
        "/portal/account.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../../portal/account.js"),
        ),
        "/portal/directory.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!(concat!(env!("OUT_DIR"), "/directory.js")),
        ),
        "/portal/keycloak.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../../portal/keycloak.js"),
        ),
        "/portal/keycloak-license.txt" => (
            "text/plain; charset=utf-8",
            include_bytes!("../../portal/LICENSE-keycloak-js"),
        ),
        "/portal/portal.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../../portal/portal.css"),
        ),
        _ => return None,
    })
}
