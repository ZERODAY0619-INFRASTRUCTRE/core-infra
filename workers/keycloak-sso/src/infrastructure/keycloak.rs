use super::{
    http::{bounded_text, empty, form_encoded, header},
    origin::upstream,
};
use crate::domains::{
    account, admin, authentication,
    routing::{self, Route},
};
use worker::{Env, Method, Request, Response, Result, Url};

fn browser_origin(request: &Request, url: &Url, public: &str) -> Result<bool> {
    let headers = request.headers();
    let origin = header(headers, "Origin")?;
    if origin.is_empty() || origin == public {
        return Ok(true);
    }
    // Keycloak's no-referrer form pages send an opaque Origin on same-site navigations.
    Ok(request.method() == Method::Post
        && origin == "null"
        && header(headers, "Sec-Fetch-Site")? == "same-origin"
        && header(headers, "Sec-Fetch-Mode")? == "navigate"
        && header(headers, "Sec-Fetch-Dest")? == "document"
        && authentication::native_form_target(url)
        && (url.path().ends_with("/logout/logout-confirm") || form_encoded(headers)?))
}

async fn token_form(request: &mut Request) -> Result<Option<String>> {
    if request.method() != Method::Post
        || request.headers().has("Authorization")?
        || !form_encoded(request.headers())?
    {
        return Ok(None);
    }
    let Ok(stream) = request.stream() else {
        return Ok(None);
    };
    // Reading consumes the stream. Forward exactly the body that passed validation.
    Ok(bounded_text(stream, 65_536)
        .await
        .filter(|body| authentication::allowed_token_exchange(body)))
}

async fn console_document(
    mut response: Response,
    public: &str,
    internal: &str,
) -> Result<Response> {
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
    let Some(html) = admin::document(&html, public, internal) else {
        return empty(502);
    };
    let headers = response.headers().clone();
    for name in ["Content-Length", "Content-Encoding", "ETag", "Content-MD5"] {
        headers.delete(name)?;
    }
    Ok(Response::ok(html)?.with_headers(headers))
}

pub async fn serve(
    mut request: Request,
    env: &Env,
    mut url: Url,
    public: &str,
) -> Result<Response> {
    let route = routing::route(url.path());
    let read = matches!(request.method(), Method::Head | Method::Get);
    match route {
        Route::Missing => return empty(404),
        Route::ServiceRealm => return upstream(&request, url, env, None, false).await,
        Route::Asset | Route::Redirect | Route::Read | Route::Document if !read => {
            return empty(405);
        }
        Route::Asset => return upstream(&request, url, env, None, true).await,
        Route::Redirect => {
            let response = empty(302)?;
            response
                .headers()
                .set("Location", &format!("{public}{}", admin::CONSOLE))?;
            return Ok(response);
        }
        Route::Account if read => {
            if let Some(root) = account::document_redirect(
                url.path(),
                &header(request.headers(), "Accept")?,
                request.headers().has("Authorization")?,
            ) {
                url.set_path(root);
                let response = empty(302)?;
                response.headers().set("Location", url.as_str())?;
                response.headers().set("Referrer-Policy", "no-referrer")?;
                return Ok(response);
            }
        }
        _ => (),
    }

    if !read && !browser_origin(&request, &url, public)? {
        return empty(403);
    }
    let replacement = match route {
        Route::Token => {
            let Some(body) = token_form(&mut request).await? else {
                return empty(403);
            };
            Some(body)
        }
        Route::Authorization if !read || !authentication::allowed_authorization(&url) => {
            return empty(403);
        }
        Route::Api if !admin::has_bearer(&header(request.headers(), "Authorization")?) => {
            let response = empty(401)?;
            response.headers().set("WWW-Authenticate", "Bearer")?;
            return Ok(response);
        }
        _ => None,
    };
    let internal = env.var("ADMIN_ORIGIN")?.to_string();
    let response = upstream(&request, url.clone(), env, replacement, false).await?;
    if internal != public
        && let Some(location) = response.headers().get("Location")?
        && let Some(target) = admin::public_location(&url, &location, public, &internal)
    {
        response.headers().set("Location", &target)?;
    }
    if route == Route::Document && request.method() == Method::Get && response.status_code() == 200
    {
        return console_document(response, public, &internal).await;
    }
    Ok(response)
}
