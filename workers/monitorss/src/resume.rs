use crate::*;

const COOKIE: &str = "__Secure-monitorss-resume";
const SCOPE: &str = "/_sso/keycloak/";
pub(super) const START_PATH: &str = "/_sso/keycloak/resume";

// The browser can select a screen, never an arbitrary redirect or OAuth callback.
const SCREENS: [(&str, &str); 4] = [
    ("settings", "/settings"),
    ("settings-slash", "/settings/"),
    ("add-feeds", "/add-feeds"),
    ("add-feeds-slash", "/add-feeds/"),
];

pub(super) fn screen(path: &str) -> Option<&'static str> {
    SCREENS
        .iter()
        .find_map(|(name, p)| (*p == path).then_some(*name))
}

fn intent(value: &str) -> Option<(&str, &'static str)> {
    let (stage, name) = value.split_once('.')?;
    if !matches!(stage, "keycloak" | "discord") {
        return None;
    }
    let path = SCREENS
        .iter()
        .find_map(|(key, path)| (*key == name).then_some(*path))?;
    Some((stage, path))
}

fn saved(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(';').filter_map(|piece| {
        let (key, value) = piece.trim().split_once('=')?;
        (key == COOKIE).then_some(value)
    })
}

pub(super) fn clear(headers: &Headers, raw: &str) -> Result<()> {
    if saved(raw).next().is_some() {
        append_cookie(headers, COOKIE, "", SCOPE, 0)?;
    }
    Ok(())
}

pub(super) fn login(site: &Site, screen: &str, discord: bool) -> Result<Response> {
    let (stage, label, origin) = if discord {
        ("discord", "Discord로 기존 피드 열기", "https://discord.com")
    } else {
        ("keycloak", "Keycloak으로 로그인", site.issuer.as_str())
    };
    let page = if screen.starts_with("settings") {
        "설정"
    } else {
        "피드 추가"
    };
    let body = include_str!("../templates/resume.html")
        .replace("@@page@@", page)
        .replace("@@label@@", label)
        .replace("@@step@@", &format!("{stage}.{screen}"));
    let policy = format!(
        "default-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self' {origin}"
    );
    html(200, &body, &policy, true, None)
}

pub(super) fn begin(req: &Request, url: &Url, site: &Site) -> Result<Response> {
    if req.method() != Method::Post {
        return fail(405);
    }
    if !form_request(req, site)? || preference(&get(req.headers(), "Cookie")?) != Some("keycloak") {
        return fail(403);
    }
    let step = unique_query(url, "step").unwrap_or_default();
    if url.query_pairs().count() != 1 {
        return fail(400);
    }
    let Some((stage, _)) = intent(&step) else {
        return fail(400);
    };
    let target = if stage == "keycloak" {
        "/_sso/keycloak/oauth2/start?rd=%2F_sso%2Fkeycloak%2Fcheck"
    } else {
        "/_sso/keycloak/check?flow=discord-start"
    };
    let response = redirect(site, target)?;
    append_cookie(response.headers(), COOKIE, &step, SCOPE, 900)?;
    Ok(response)
}

// Call only after the private receiver confirms the editor role. Both session
// checks still run on the destination, including the original Discord binding.
pub(super) fn finish(site: &Site, raw: &str, linked: bool) -> Result<Response> {
    let mut items = saved(raw);
    let stage = if linked { "discord" } else { "keycloak" };
    let next = match (items.next().and_then(intent), items.next()) {
        (Some((kind, path)), None) if kind == stage => format!("{APP}{path}"),
        _ => "/feeds".into(),
    };
    let result = redirect(site, &next)?;
    clear(result.headers(), raw)?;
    Ok(result)
}
