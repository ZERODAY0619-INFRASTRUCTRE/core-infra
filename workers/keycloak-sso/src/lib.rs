mod domains;
mod infrastructure;

use infrastructure::{http::empty, keycloak, portal};
use worker::{Context, Env, Request, Response, Result, event};

async fn serve(req: Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let public = format!("https://{}", env.var("CANONICAL_HOST")?);
    if url.origin().ascii_serialization() != public
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return empty(404);
    }
    if url.path() == "/" || url.path().starts_with("/portal/") {
        return portal::serve(&req, &url, env);
    }
    keycloak::serve(req, env, url, &public).await
}

#[event(fetch)]
pub async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    match serve(req, &env).await {
        Ok(response) => Ok(response),
        Err(_) => empty(502),
    }
}
