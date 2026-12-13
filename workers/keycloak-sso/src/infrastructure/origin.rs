use super::http::header;
use crate::domains::authentication::keycloak_cookies;
use worker::{
    CacheMode, Env, Error, Fetch, Method, Request, RequestInit, RequestRedirect, Response, Result,
    Url, wasm_bindgen::JsValue,
};

pub async fn upstream(
    request: &Request,
    mut url: Url,
    env: &Env,
    replacement: Option<String>,
    public_asset: bool,
) -> Result<Response> {
    let host = env.var("TRANSPORT_HOST")?.to_string();
    url.set_host(Some(&host))
        .map_err(|_| Error::RustError("Invalid configured transport".into()))?;
    let headers = request.headers().clone();
    let cookies = keycloak_cookies(&header(&headers, "Cookie")?);
    for name in [
        "Host",
        "Forwarded",
        "X-Forwarded-Host",
        "X-Forwarded-Proto",
        "X-Forwarded-Port",
        "Cookie",
        "X-Sso-Transport",
    ] {
        headers.delete(name)?;
    }
    if public_asset {
        headers.delete("Authorization")?;
    } else if !cookies.is_empty() {
        headers.set("Cookie", &cookies)?;
    }
    headers.set("X-Sso-Transport", &env.secret("ORIGIN_TOKEN")?.to_string())?;
    let body = if let Some(text) = replacement {
        Some(JsValue::from_str(&text))
    } else if matches!(request.method(), Method::Get | Method::Head) {
        None
    } else {
        request.inner().body().map(JsValue::from)
    };
    let mut init = RequestInit::new();
    init.with_method(request.method())
        .with_headers(headers)
        .with_body(body)
        .with_redirect(RequestRedirect::Manual)
        .with_cache(CacheMode::NoStore);
    let response = Fetch::Request(Request::new_with_init(url.as_str(), &init)?)
        .send()
        .await?;
    // The platform Headers constructor preserves distinct Set-Cookie fields on the copied response.
    let h = response.headers().clone();
    h.delete("X-Sso-Transport")?;
    let cache = header(&h, "Cache-Control")?;
    let browser_ttl = cache
        .strip_prefix("max-age=")
        .and_then(|s| s.parse::<u32>().ok());
    if public_asset
        && matches!(response.status_code(), 200 | 304)
        && !h.has("Set-Cookie")?
        && let Some(seconds) = browser_ttl
    {
        h.set("Cache-Control", &format!("private, max-age={seconds}"))?;
    } else {
        h.set("Cache-Control", "private, no-store")?;
    }
    Ok(response.with_headers(h))
}
