use worker::{Response, Result};

pub fn asset(path: &str, head: bool) -> Result<Response> {
    let (mime, body) = match path {
        "/" => (
            "text/html; charset=utf-8",
            include_str!(concat!(env!("OUT_DIR"), "/index.html")),
        ),
        "/portal/" => (
            "text/html; charset=utf-8",
            include_str!("../portal/portal.html"),
        ),
        "/portal/signed-out" => (
            "text/html; charset=utf-8",
            include_str!("../portal/signed-out.html"),
        ),
        "/portal/portal.js" => (
            "text/javascript; charset=utf-8",
            include_str!(concat!(env!("OUT_DIR"), "/portal.js")),
        ),
        "/portal/keycloak.js" => (
            "text/javascript; charset=utf-8",
            include_str!("../portal/keycloak.js"),
        ),
        "/portal/keycloak-license.txt" => (
            "text/plain; charset=utf-8",
            include_str!("../portal/LICENSE-keycloak-js"),
        ),
        "/portal/portal.css" => (
            "text/css; charset=utf-8",
            include_str!("../portal/portal.css"),
        ),
        _ => return super::empty(404),
    };
    let response = if head {
        Response::empty()?
    } else {
        Response::ok(body)?
    };
    let headers = response.headers();
    headers.set("Content-Type", mime)?;
    headers.set("X-Content-Type-Options", "nosniff")?;
    headers.set("Cache-Control", "private, no-store, no-transform")?;
    headers.set("Referrer-Policy", "no-referrer")?;
    if path == "/portal/keycloak.js" {
        headers.set("Link", "</portal/keycloak-license.txt>; rel=\"license\"")?;
    }
    headers.set("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'")?;
    Ok(response)
}
