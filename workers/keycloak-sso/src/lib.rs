mod console;
mod policy;
mod portal;

use futures_util::StreamExt;
use policy::Route;
use worker::{
    ByteStream, CacheMode, Context, Env, Error, Fetch, Headers, Method, Request, RequestInit,
    RequestRedirect, Response, Result, Url, event, wasm_bindgen::JsValue,
};

fn empty(status: u16) -> Result<Response> {
    let response = Response::empty()?.with_status(status);
    response
        .headers()
        .set("Cache-Control", "private, no-store")?;
    Ok(response)
}

fn header(headers: &Headers, key: &str) -> Result<String> {
    Ok(headers.get(key)?.unwrap_or_default())
}

fn form_encoded(headers: &Headers) -> Result<bool> {
    let value = header(headers, "Content-Type")?;
    Ok(value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("application/x-www-form-urlencoded"))
}

fn browser_origin(request: &Request, url: &Url, public: &str) -> Result<bool> {
    let h = request.headers();
    let origin = header(h, "Origin")?;
    if origin.is_empty() || origin == public {
        return Ok(true);
    }
    // Keycloak's no-referrer form pages send an opaque Origin on same-site navigations.
    Ok(request.method() == Method::Post
        && origin == "null"
        && header(h, "Sec-Fetch-Site")? == "same-origin"
        && header(h, "Sec-Fetch-Mode")? == "navigate"
        && header(h, "Sec-Fetch-Dest")? == "document"
        && policy::native_form_target(url)
        && (url.path().ends_with("/logout/logout-confirm") || form_encoded(h)?))
}

async fn bounded_text(mut stream: ByteStream, limit: usize) -> Option<String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if chunk.len() > limit - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).ok()
}

async fn upstream(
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
    let cookies = policy::keycloak_cookies(&header(&headers, "Cookie")?);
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

async fn serve(mut req: Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let public = format!("https://{}", env.var("CANONICAL_HOST")?);
    if url.origin().ascii_serialization() != public
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return empty(404);
    }
    let read = matches!(req.method(), Method::Head | Method::Get);
    let route = if url.path() == "/" || url.path().starts_with("/portal/") {
        if env
            .var("PORTAL_ENABLED")
            .ok()
            .map(|v| v.to_string())
            .as_deref()
            != Some("1")
        {
            return empty(404);
        }
        if !read {
            return empty(405);
        }
        if url.query().is_some() {
            return empty(400);
        }
        return portal::asset(url.path(), req.method() == Method::Head);
    } else {
        policy::route(url.path())
    };
    if route == Route::ServiceRealm {
        return upstream(&req, url, env, None, false).await;
    }
    if route == Route::Asset {
        if !read {
            return empty(405);
        }
        return upstream(&req, url, env, None, true).await;
    }
    if route == Route::Missing {
        return empty(404);
    }
    // Keycloak's account link omits the slash. Its browser adapter uses the
    // document URL verbatim as the OIDC callback, so normalize before login.
    if read
        && route == Route::Account
        && url.path() == policy::ACCOUNT.trim_end_matches('/')
        && !req.headers().has("Authorization")?
        && header(req.headers(), "Accept")?.split(',').any(|part| {
            part.split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/html"))
        })
    {
        let mut target = url;
        target.set_path(policy::ACCOUNT);
        let response = empty(302)?;
        response.headers().set("Location", target.as_str())?;
        response.headers().set("Referrer-Policy", "no-referrer")?;
        return Ok(response);
    }
    if route == Route::Redirect {
        if !read {
            return empty(405);
        }
        let response = empty(302)?;
        response
            .headers()
            .set("Location", &format!("{public}{}", policy::CONSOLE))?;
        return Ok(response);
    }
    if !read && !browser_origin(&req, &url, &public)? {
        return empty(403);
    }
    let mut replacement = None;
    match route {
        Route::Token => {
            if req.method() != Method::Post
                || req.headers().has("Authorization")?
                || !form_encoded(req.headers())?
            {
                return empty(403);
            }
            let Ok(stream) = req.stream() else {
                return empty(403);
            };
            let Some(text) = bounded_text(stream, 65_536).await else {
                return empty(403);
            };
            if !policy::allowed_token(&text) {
                return empty(403);
            }
            replacement = Some(text);
        }
        Route::Authorization if !read || !policy::allowed_auth(&url) => return empty(403),
        Route::Api => {
            let auth = header(req.headers(), "Authorization")?;
            if !auth.split_once(' ').is_some_and(|(kind, value)| {
                kind.eq_ignore_ascii_case("Bearer")
                    && !value.is_empty()
                    && !value.chars().any(|c| c.is_whitespace() || c == ',')
            }) {
                let response = empty(401)?;
                response.headers().set("WWW-Authenticate", "Bearer")?;
                return Ok(response);
            }
        }
        Route::Document | Route::Read if !read => return empty(405),
        _ => (),
    }
    let internal = env.var("ADMIN_ORIGIN")?.to_string();
    let mut response = upstream(&req, url.clone(), env, replacement, false).await?;
    if internal != public
        && let Some(location) = response.headers().get("Location")?
        && let Ok(dest) = url.join(&location)
        && dest.origin().ascii_serialization() == internal
    {
        response.headers().set(
            "Location",
            &format!("{public}{}", &dest[url::Position::BeforePath..]),
        )?;
    }
    if route != Route::Document || req.method() != Method::Get || response.status_code() != 200 {
        return Ok(response);
    }
    if !header(response.headers(), "Content-Type")?
        .to_ascii_lowercase()
        .starts_with("text/html")
    {
        return empty(502);
    }
    // A canonical admin hostname lets Keycloak serve its own console without a template contract.
    if internal == public {
        return Ok(response);
    }
    let Some(html) = bounded_text(response.stream()?, 65_536).await else {
        return empty(502);
    };
    let Some(html) = console::document(&html, &public, &internal) else {
        return empty(502);
    };
    let headers = response.headers().clone();
    for k in ["Content-Length", "Content-Encoding", "ETag", "Content-MD5"] {
        headers.delete(k)?;
    }
    Ok(Response::ok(html)?.with_headers(headers))
}

#[event(fetch)]
pub async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    match serve(req, &env).await {
        Ok(response) => Ok(response),
        Err(_) => empty(502),
    }
}
