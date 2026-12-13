use super::http::empty;
use crate::domains::portal;
use worker::{Env, Method, Request, Response, Result, Url};

pub fn serve(req: &Request, url: &Url, env: &Env) -> Result<Response> {
    if env
        .var("PORTAL_ENABLED")
        .ok()
        .map(|v| v.to_string())
        .as_deref()
        != Some("1")
    {
        return empty(404);
    }
    if !matches!(req.method(), Method::Head | Method::Get) {
        return empty(405);
    }
    if url.query().is_some() {
        return empty(400);
    }
    let path = url.path();
    let Some((mime, body)) = portal::asset(path) else {
        return empty(404);
    };
    let response = if req.method() == Method::Head {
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
