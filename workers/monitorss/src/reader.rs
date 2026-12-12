use crate::*;

fn login(site: &Site, expired: bool) -> Result<Response> {
    let (heading, detail, button) = if expired {
        (
            "로그인 요청을 다시 시작해 주세요",
            "브라우저에서 이전 로그인 요청을 확인할 수 없습니다. 아래 버튼을 누르면 새 요청이 시작됩니다.",
            "Keycloak으로 다시 로그인",
        )
    } else {
        (
            "MonitoRSS 로그인",
            "준비되면 아래 버튼을 눌러 주세요. 버튼을 누른 뒤 15분 안에 Keycloak 로그인과 다중 인증을 마쳐 주세요.",
            "Keycloak으로 로그인",
        )
    };
    let body = include_str!("../templates/login.html")
        .replace("@@heading@@", heading)
        .replace("@@detail@@", detail)
        .replace("@@button@@", button);
    html(
        200,
        &body,
        &form_policy(site),
        false,
        Some(if expired {
            "keycloak-restart"
        } else {
            GATE_VERSION
        }),
    )
}

fn sign_out_form() -> Result<Response> {
    html(
        200,
        include_str!("../templates/sign-out.html"),
        "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        true,
        None,
    )
}

fn notice(code: u16) -> Result<Response> {
    let (message, action, label) = if code == 401 {
        (
            "로그인 시간이 지났습니다. Keycloak 인증부터 다시 진행해 주세요.",
            PROVIDER,
            "Keycloak으로 다시 로그인",
        )
    } else {
        let message = match code {
            429 => "요청이 많습니다. 잠시 후 Discord 인증을 다시 시작해 주세요.",
            502 => "Discord에 연결하지 못했습니다. 잠시 후 다시 시도해 주세요.",
            _ => {
                "Discord 승인을 확인하지 못했습니다. 기존 피드를 소유한 Discord 계정으로 다시 승인해 주세요."
            }
        };
        (
            message,
            "/_sso/keycloak/check?flow=discord-start",
            "Discord 다시 연결",
        )
    };
    let body = include_str!("../templates/notice.html")
        .replace("@@detail@@", message)
        .replace("@@action@@", action)
        .replace("@@label@@", label);
    html(
        code,
        &body,
        "default-src 'none'; base-uri 'none'; frame-ancestors 'none'",
        false,
        None,
    )
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Action {
    Read,
    Start,
    Callback,
}

fn linked_redirect(
    site: &Site,
    upstream: Response,
    action: Action,
    out: Headers,
) -> Result<Response> {
    let start = action == Action::Start;
    let status = upstream.status_code();
    if start && status == 401 {
        return notice(401);
    }
    let kind = get(upstream.headers(), "X-MonitoRSS-Discord")?;
    if status != 303 || kind != if start { "start" } else { "linked" } {
        return notice(match status {
            400 | 401 | 403 | 429 => status,
            _ => 502,
        });
    }
    let location = Url::parse(&site.public)?.join(&get(upstream.headers(), "Location")?)?;
    if start {
        let valid = location.origin().ascii_serialization() == "https://discord.com"
            && location.path() == "/api/v9/oauth2/authorize"
            && unique_query(&location, "redirect_uri")
                == Some(format!("{}{CALLBACK}", site.public))
            && native_state(unique_query(&location, "state").as_deref())
            && unique_query(&location, "response_type").as_deref() == Some("code")
            && unique_query(&location, "scope").as_deref() == Some("identify guilds");
        if !valid {
            return fail(502);
        }
    } else if location.as_str() != format!("{}{LANDING}", site.public) {
        return fail(502);
    }
    let cookies = upstream.headers().get_all("Set-Cookie")?;
    let [line] = cookies.as_slice() else {
        return fail(502);
    };
    let Some(value) = line
        .strip_prefix("session=")
        .and_then(|s| s.strip_suffix("; Path=/; Secure; HttpOnly"))
        .filter(|s| !s.is_empty() && safe_cookie_value(s))
    else {
        return fail(502);
    };
    if start {
        append_cookie(&out, PENDING, value, "/_sso/keycloak/", 600)?;
        append_cookie(&out, MARKER, "v1", CALLBACK, 600)?;
    } else {
        append_cookie(&out, NATIVE, value, "/_sso/keycloak/", 900)?;
        append_cookie(&out, PENDING, "", "/_sso/keycloak/", 0)?;
        append_cookie(&out, MARKER, "", CALLBACK, 0)?;
    }
    out.set("Location", location.as_str())?;
    response(303, out)
}

pub(super) async fn serve(req: &Request, mut url: Url, site: &Site) -> Result<Response> {
    let form = url.path() == CHECK && only_query(&url, "flow", "sign-out");
    if form {
        match req.method() {
            Method::Get => return sign_out_form(),
            Method::Post if form_request(req, site)? => {}
            Method::Post => return fail(403),
            _ => return fail(405),
        }
        url.set_path(SIGN_OUT);
        url.set_query(Some("rd=/feeds"));
    } else if req.method() != Method::Get {
        return fail(404);
    }
    if !valid_reader_route(&mut url) {
        return fail(404);
    }
    let signing_out = url.path() == SIGN_OUT;
    if signing_out
        && !form
        && matches!(
            get(req.headers(), "Sec-Fetch-Site")?.as_str(),
            "cross-site" | "same-site"
        )
    {
        return sign_out_form();
    }
    if url.path() == "/_sso/keycloak/restart" {
        return login(site, true);
    }
    let native = matches!(
        url.path(),
        "/_sso/keycloak/feeds" | "/_sso/keycloak/profile"
    );
    let action = if url.path() == CHECK && only_query(&url, "flow", "discord-start") {
        Action::Start
    } else if url.path() == CHECK && unique_query(&url, "state").is_some() {
        Action::Callback
    } else {
        Action::Read
    };
    if action == Action::Start && get(req.headers(), "Sec-Fetch-Site")? != "same-origin" {
        return fail(403);
    }
    if action == Action::Callback {
        let pairs: Vec<_> = url
            .query_pairs()
            .filter(|(k, _)| !matches!(k.as_ref(), "iss" | "error_description"))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        url.query_pairs_mut().clear().extend_pairs(pairs);
    }
    let native_name = if action == Action::Callback {
        PENDING
    } else if native {
        if unique_query(&url, "source").as_deref() == Some("discord") {
            NATIVE
        } else {
            "session"
        }
    } else {
        ""
    };
    let raw = get(req.headers(), "Cookie")?;
    let Some(cookie) = cookies(&raw, native_name) else {
        return fail(400);
    };
    let headers = Headers::new();
    headers.set(
        "Accept",
        if native {
            "application/json"
        } else {
            "text/html, */*"
        },
    )?;
    if !cookie.is_empty() {
        headers.set("Cookie", &cookie)?
    }
    if action != Action::Read {
        let Some(gate_cookie) = cookies(&raw, "") else {
            return fail(400);
        };
        match identity(site, &gate_cookie, false).await? {
            Identity::User(id) => headers.set("X-MonitoRSS-Subject", &id)?,
            Identity::Status(401) => {
                return notice(401);
            }
            Identity::Status(code) => return fail(code),
        }
        if action == Action::Start {
            url.query_pairs_mut()
                .clear()
                .append_pair("flow", "discord-owner-start");
        }
    }
    let mut upstream = gate(site, &url, Method::Get, headers, None).await?;
    if get(upstream.headers(), "X-MonitoRSS-Gate")? != GATE_VERSION {
        return fail(502);
    }
    let out = private_headers()?;
    copy_keys(
        upstream.headers(),
        &out,
        &[
            "content-type",
            "content-security-policy",
            "x-frame-options",
            "x-monitorss-gate",
        ],
    )?;
    if action != Action::Read {
        return linked_redirect(site, upstream, action, out);
    }
    if let Some(value) = upstream.headers().get("Location")? {
        let target = Url::parse(&site.public)?.join(&value)?;
        let origin = target.origin().ascii_serialization();
        if !(origin == site.public && matches!(target.path(), START | CHECK | "/feeds" | "/")
            || origin == site.issuer
                && target.path()
                    == concat!(
                        "/realms/",
                        env!("PORTAL_REALM"),
                        "/protocol/openid-connect/auth"
                    ))
        {
            return fail(502);
        }
        if url.path() == CHECK
            && upstream.status_code() == 302
            && origin == site.public
            && target.path() == START
            && unique_query(&target, "rd").as_deref() == Some(CHECK)
        {
            return login(site, false);
        }
        out.set("location", target.as_str())?;
    }
    let mut cleared = Vec::new();
    if url.path().starts_with("/_sso/keycloak/oauth2/") {
        for cookie in upstream.headers().get_all("Set-Cookie")? {
            let name = cookie.split('=').next().unwrap_or_default();
            if !gate_cookie(name)
                || attribute(&cookie, "Domain").is_some()
                || !flag(&cookie, "Secure")
                || !flag(&cookie, "HttpOnly")
                || attribute(&cookie, "Path") != Some("/_sso/keycloak/")
            {
                return fail(502);
            }
            if signing_out {
                cleared.push(name.to_string())
            } else {
                out.append("Set-Cookie", &cookie)?
            }
        }
    }
    if signing_out {
        if !matches!(upstream.status_code(), 302 | 303)
            || get(&out, "Location")? != format!("{}/feeds", site.public)
        {
            return fail(502);
        }
        expire_cookies(&out, &raw, &cleared)?;
        if form {
            out.set("Location", &format!("{}{CHECK}", site.public))?
        }
        return response(if form { 303 } else { upstream.status_code() }, out);
    }
    if url.path() == "/_sso/keycloak/oauth2/callback"
        && upstream.status_code() == 403
        && get(upstream.headers(), "Content-Type")?
            .to_lowercase()
            .starts_with("text/html")
    {
        let body = upstream.text().await?;
        if body.contains("Login Failed: Unable to find a valid CSRF token. Please try again.") {
            return redirect(site, "/_sso/keycloak/restart");
        }
        return Ok(Response::ok(body)?.with_status(403).with_headers(out));
    }
    Ok(upstream.with_headers(out))
}
