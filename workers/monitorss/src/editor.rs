use crate::*;

fn login(site: &Site, path: &str, discord: bool) -> Result<Response> {
    if let Some(screen) = resume::screen(path) {
        return resume::login(site, screen, discord);
    }
    let (target, label) = if discord {
        (
            "/_sso/keycloak/check?flow=discord-start",
            "Discord로 기존 피드 열기",
        )
    } else {
        (
            "/_sso/keycloak/oauth2/start?rd=%2F_sso%2Fkeycloak%2Fcheck",
            "Keycloak으로 로그인",
        )
    };
    let body = include_str!("../templates/editor-login.html")
        .replace("@@target@@", target)
        .replace("@@label@@", label);
    html(
        200,
        &body,
        "default-src 'none'; base-uri 'none'; frame-ancestors 'none'",
        false,
        None,
    )
}

fn scoped_session(source: &Headers, out: &Headers) -> Result<bool> {
    let values = source.get_all("Set-Cookie")?;
    if values.is_empty() {
        return Ok(true);
    }
    let [line] = values.as_slice() else {
        return Ok(false);
    };
    let Some((first, _)) = line.split_once(';') else {
        return Ok(false);
    };
    let Some(value) = first.strip_prefix("session=") else {
        return Ok(false);
    };
    if !safe_cookie_value(value)
        || attribute(line, "Domain").is_some()
        || !flag(line, "Secure")
        || !flag(line, "HttpOnly")
    {
        return Ok(false);
    }
    let age = if value.is_empty() || attribute(line, "Max-Age") == Some("0") {
        0
    } else {
        900
    };
    append_cookie(out, NATIVE, value, "/_sso/keycloak/", age)?;
    Ok(true)
}

pub(super) async fn serve(req: &Request, url: Url, site: &Site) -> Result<Response> {
    let Some(path) = target_path(&url) else {
        return fail(404);
    };
    let method = req.method();
    let read = matches!(method, Method::Get | Method::Head);
    let client_route = client_page(path);
    let document = client_route || path == "/feeds" || path.starts_with("/feeds/");
    let asset = path.starts_with("/assets/");
    if asset && !asset_path(path) {
        return fail(404);
    }
    if !read {
        if !matches!(
            method,
            Method::Post | Method::Put | Method::Patch | Method::Delete
        ) || !path.starts_with("/api/v1/")
        {
            return fail(405);
        }
        if !same_origin(req, site)? {
            return fail(403);
        }
    }
    let raw = get(req.headers(), "Cookie")?;
    if preference(&raw) != Some("keycloak") {
        return if document && read {
            redirect(site, PROVIDER)
        } else {
            fail(401)
        };
    }
    let (Some(gate_only), Some(selected)) = (cookies(&raw, ""), cookies(&raw, NATIVE)) else {
        return fail(400);
    };
    let owner = match identity(site, &gate_only, true).await? {
        Identity::User(subject) => subject,
        Identity::Status(401) if document && read => return login(site, path, false),
        Identity::Status(code) => return fail(code),
    };
    if !selected.split("; ").any(|p| p.starts_with("session=")) {
        return if document && read {
            login(site, path, true)
        } else {
            fail(401)
        };
    }
    let headers = Headers::new();
    headers.set("Cookie", &selected)?;
    headers.set("X-MonitoRSS-Subject", &owner)?;
    // The native listener only serves the authenticated feed shell. The browser
    // restores the client-side page and query from its own URL before startup.
    let target = if client_route { "/feeds" } else { path };
    let query = if !client_route && !asset && !empty_query(&url) {
        format!("?{}", url.query().unwrap_or_default())
    } else {
        String::new()
    };
    headers.set("X-MonitoRSS-Target", &format!("{target}{query}"))?;
    copy_keys(
        req.headers(),
        &headers,
        &[
            "Accept",
            "Accept-Language",
            "Content-Type",
            "Origin",
            "Sec-Fetch-Site",
            "Range",
            "If-None-Match",
            "If-Modified-Since",
            "If-Match",
            "If-Unmodified-Since",
        ],
    )?;
    let endpoint = Url::parse(&format!(
        "{}{CHECK}?flow={}",
        site.public,
        if asset {
            "editor-asset"
        } else {
            "editor-request"
        }
    ))?;
    let body = if read {
        None
    } else {
        req.inner().body().map(JsValue::from)
    };
    let upstream = gate(
        site,
        &endpoint,
        if asset { Method::Head } else { method.clone() },
        headers,
        body,
    )
    .await?;
    let status = upstream.status_code();
    if get(upstream.headers(), "X-MonitoRSS-Gate")? != GATE_VERSION {
        return fail(502);
    }
    if status == 401 && document && read {
        return login(site, path, true);
    }
    let out = private_headers()?;
    copy_keys(
        upstream.headers(),
        &out,
        &[
            "Content-Type",
            "Content-Language",
            "ETag",
            "Last-Modified",
            "Content-Range",
            "Accept-Ranges",
            "Retry-After",
        ],
    )?;
    if path == "/api/v1/discord/logout" && read && (200..300).contains(&status) {
        expire_cookies(&out, &raw, &[])?
    } else if !scoped_session(upstream.headers(), &out)? {
        return fail(502);
    }
    if upstream.headers().has("Location")? {
        return fail(502);
    }
    if asset && matches!(status, 200 | 206 | 304) {
        out.set("Cache-Control", "private, max-age=31536000, immutable")?;
        let mime = match path.rsplit('.').next() {
            Some("js") => "application/javascript",
            Some("css") => "text/css",
            _ => "image/x-icon",
        };
        out.set("Content-Type", mime)?;
        return static_ui::asset(path, status, out, method == Method::Head).await;
    }
    if document && method == Method::Get && status == 200 {
        resume::clear(&out, &raw)?;
        if !get(&out, "Content-Type")?.starts_with("text/html") {
            return fail(502);
        }
        return static_ui::document(upstream.with_headers(out));
    }
    if method == Method::Head || matches!(status, 204 | 205 | 304) {
        return response(status, out);
    }
    Ok(upstream.with_headers(out))
}
