mod editor;
mod policy;
mod reader;
mod resume;
mod static_ui;

use futures_util::StreamExt;
use policy::*;
use worker::{
    CacheMode, Context, Env, Fetch, Headers, Method, Request, RequestInit, RequestRedirect,
    Response, Result, Url, event, wasm_bindgen::JsValue,
};

struct Site {
    public: String,
    issuer: String,
    transport: String,
}

fn get(headers: &Headers, key: &str) -> Result<String> {
    Ok(headers.get(key)?.unwrap_or_default())
}

fn private_headers() -> Result<Headers> {
    let headers = Headers::new();
    for (key, value) in [
        ("Cache-Control", "private, no-store"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Content-Type-Options", "nosniff"),
    ] {
        headers.set(key, value)?;
    }
    Ok(headers)
}

fn response(status: u16, headers: Headers) -> Result<Response> {
    Ok(Response::empty()?.with_status(status).with_headers(headers))
}

fn fail(status: u16) -> Result<Response> {
    response(status, private_headers()?)
}

fn redirect(site: &Site, path: &str) -> Result<Response> {
    let h = private_headers()?;
    h.set("Location", &format!("{}{path}", site.public))?;
    response(303, h)
}

fn html(
    status: u16,
    body: &str,
    csp: &str,
    same_origin: bool,
    marker: Option<&str>,
) -> Result<Response> {
    let h = private_headers()?;
    h.set("Content-Type", "text/html; charset=utf-8")?;
    h.set("Content-Language", "ko")?;
    h.set("X-Frame-Options", "DENY")?;
    const THEME: &str = include_str!("../templates/sign-in.css");
    const STYLE_HASH: &str = "ovKxt+7DoEBfhzhF1gaP7lrudVAmtL+idag2IOcTHyM=";
    let body = body.replacen("</title>", &format!("</title><style>{THEME}</style>"), 1);
    h.set(
        "Content-Security-Policy",
        &format!("{csp}; style-src 'sha256-{STYLE_HASH}'"),
    )?;
    if same_origin {
        h.set("Referrer-Policy", "same-origin")?
    }
    if let Some(value) = marker {
        h.set("X-MonitoRSS-Gate", value)?
    }
    Ok(Response::ok(body)?.with_status(status).with_headers(h))
}

fn form_policy(site: &Site) -> String {
    format!(
        "default-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self' {}",
        site.issuer
    )
}

fn form_request(req: &Request, site: &Site) -> Result<bool> {
    let content = get(req.headers(), "Content-Type")?;
    Ok(same_origin(req, site)?
        && content
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/x-www-form-urlencoded"))
}

fn same_origin(req: &Request, site: &Site) -> Result<bool> {
    Ok(get(req.headers(), "Origin")? == site.public
        && get(req.headers(), "Sec-Fetch-Site")? == "same-origin")
}

fn choice(req: &Request, url: &Url, site: &Site) -> Result<Response> {
    if req.method() == Method::Get && empty_query(url) {
        return html(
            200,
            include_str!("../templates/provider.html"),
            &form_policy(site),
            true,
            None,
        );
    }
    if req.method() != Method::Post {
        return fail(404);
    }
    if !form_request(req, site)? {
        return fail(403);
    }
    let selected = unique_query(url, "use").unwrap_or_default();
    let dest = match selected.as_str() {
        "keycloak" if url.query_pairs().count() == 1 => {
            "/_sso/keycloak/oauth2/start?rd=%2F_sso%2Fkeycloak%2Fcheck"
        }
        // A stale form must not establish a retired preference or start a different login.
        "authentik" if url.query_pairs().count() == 1 => {
            return html(
                410,
                include_str!("../templates/provider.html"),
                &form_policy(site),
                true,
                None,
            );
        }
        _ => return fail(400),
    };
    let res = redirect(site, dest)?;
    resume::clear(res.headers(), &get(req.headers(), "Cookie")?)?;
    res.headers().append(
        "Set-Cookie",
        &format!(
            "{PREFERENCE}={selected}; Path=/; Max-Age=2592000; Secure; HttpOnly; SameSite=Lax"
        ),
    )?;
    Ok(res)
}

fn copy_keys(source: &Headers, target: &Headers, names: &[&str]) -> Result<()> {
    for name in names {
        if let Some(value) = source.get(name)? {
            target.set(name, &value)?
        }
    }
    Ok(())
}

async fn gate(
    site: &Site,
    url: &Url,
    method: Method,
    headers: Headers,
    body: Option<JsValue>,
) -> Result<Response> {
    let mut init = RequestInit::new();
    init.with_method(method)
        .with_headers(headers)
        .with_redirect(RequestRedirect::Manual)
        .with_cache(CacheMode::NoStore)
        .with_body(body);
    // Setting resolveOverride through the SDK also supplies cacheTtl=0, which workerd rejects with no-store.
    let options: web_sys::RequestInit = (&init).into();
    let cf = worker::js_sys::Object::new();
    worker::js_sys::Reflect::set(
        &cf,
        &"resolveOverride".into(),
        &site.transport.as_str().into(),
    )?;
    worker::js_sys::Reflect::set(&options, &"cf".into(), &cf)?;
    let upstream = web_sys::Request::new_with_str_and_init(url.as_str(), &options)?;
    Fetch::Request(Request::from(upstream)).send().await
}

enum Identity {
    User(String),
    Status(u16),
}
async fn identity(site: &Site, cookie: &str, editor: bool) -> Result<Identity> {
    if cookie.is_empty() {
        return Ok(Identity::Status(401));
    }
    let flow = if editor {
        "editor-identity"
    } else {
        "discord-identity"
    };
    let url = Url::parse(&format!("{}{CHECK}?flow={flow}", site.public))?;
    let headers = Headers::new();
    headers.set("Accept", "application/json")?;
    headers.set("Cookie", cookie)?;
    let mut res = gate(site, &url, Method::Get, headers, None).await?;
    let code = res.status_code();
    if get(res.headers(), "X-MonitoRSS-Gate")? != GATE_VERSION {
        return Ok(Identity::Status(502));
    }
    if matches!(code, 401 | 403) {
        return Ok(Identity::Status(code));
    }
    if code != 200 || !get(res.headers(), "Content-Type")?.starts_with("application/json") {
        return Ok(Identity::Status(502));
    }
    let mut bytes = Vec::new();
    let mut stream = res.stream()?;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if chunk.len() > 16384 - bytes.len() {
            return Ok(Identity::Status(502));
        }
        bytes.extend(chunk);
    }
    let payload: serde_json::Value = serde_json::from_slice(&bytes)?;
    let role_ok = !editor
        || payload["groups"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|v| v.as_str() == Some(EDITOR)));
    Ok(match payload["user"].as_str() {
        Some(s) if role_ok && valid_uuid(s, editor) => Identity::User(s.to_string()),
        _ => Identity::Status(403),
    })
}

fn append_cookie(h: &Headers, name: &str, value: &str, path: &str, age: u32) -> Result<()> {
    h.append(
        "Set-Cookie",
        &format!("{name}={value}; Path={path}; Max-Age={age}; Secure; HttpOnly; SameSite=Lax"),
    )
}

fn expire_cookies(h: &Headers, raw: &str, gate_names: &[String]) -> Result<()> {
    resume::clear(h, raw)?;
    let mut names = vec![NATIVE, PENDING, MARKER, GATE];
    for name in raw
        .split(';')
        .filter_map(|s| s.trim().split('=').next())
        .chain(gate_names.iter().map(String::as_str))
    {
        if gate_cookie(name) && !names.contains(&name) {
            names.push(name)
        }
    }
    for name in names {
        append_cookie(
            h,
            name,
            "",
            if name == MARKER {
                CALLBACK
            } else {
                "/_sso/keycloak/"
            },
            0,
        )?;
    }
    Ok(())
}

async fn serve(req: Request, env: &Env) -> Result<Response> {
    let site = Site {
        public: env.var("PUBLIC_ORIGIN")?.to_string(),
        issuer: env.var("ISSUER_ORIGIN")?.to_string(),
        transport: env.var("TRANSPORT_HOST")?.to_string(),
    };
    let url = req.url()?;
    if url.origin().ascii_serialization() != site.public
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return fail(404);
    }
    if url.path() == resume::START_PATH {
        return resume::begin(&req, &url, &site);
    }
    if url.path() == PROVIDER {
        return choice(&req, &url, &site);
    }
    if url
        .path()
        .strip_prefix(APP)
        .is_some_and(|p| p.starts_with('/'))
    {
        return editor::serve(&req, url, &site).await;
    }
    if url.path() == CHECK
        && req.method() == Method::Get
        && preference(&get(req.headers(), "Cookie")?) == Some("keycloak")
        && (empty_query(&url) || only_query(&url, "view", "discord-linked"))
    {
        let raw = get(req.headers(), "Cookie")?;
        let Some(session) = cookies(&raw, "") else {
            return fail(400);
        };
        match identity(&site, &session, true).await? {
            Identity::User(_) => return resume::finish(&site, &raw, !empty_query(&url)),
            // The reader gateway separately authenticates this request and checks its read grant.
            Identity::Status(401 | 403) => {
                let result = reader::serve(&req, url, &site).await?;
                resume::clear(result.headers(), &raw)?;
                return Ok(result);
            }
            Identity::Status(code) => return fail(code),
        }
    }
    reader::serve(&req, url, &site).await
}

#[event(fetch)]
pub async fn fetch(request: Request, env: Env, _ctx: Context) -> Result<Response> {
    match serve(request, &env).await {
        Ok(res) => Ok(res),
        Err(_) => fail(502),
    }
}
