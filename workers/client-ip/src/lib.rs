mod domain;
mod infrastructure;

use domain::{address::visitor, forwarding::valid_secret};
use worker::{Context, Env, Request, Response, Result, event};

fn reject(status: u16) -> Result<Response> {
    let response = Response::error("Request unavailable", status)?;
    response.headers().set("Cache-Control", "no-store")?;
    Ok(response)
}

async fn route(request: Request, env: Env) -> Result<Response> {
    let (Ok(host), Ok(proof)) = (env.var("PUBLIC_HOST"), env.secret("ORIGIN_TOKEN")) else {
        return reject(503);
    };
    let host = host.to_string();
    let proof = proof.to_string();
    if host.is_empty() || !valid_secret(&proof) {
        return reject(503);
    }
    let url = request.url()?;
    if url.scheme() != "https"
        || url.domain() != Some(host.as_str())
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || request.headers().has("CF-Worker")?
    {
        return reject(403);
    }

    let ip = request.headers().get("CF-Connecting-IP")?;
    let ipv6 = request.headers().get("CF-Connecting-IPv6")?;
    let Some(address) = ip.and_then(|v| visitor(&v, ipv6.as_deref())) else {
        return reject(403);
    };

    infrastructure::origin::forward(request, address, &proof).await
}

#[event(fetch)]
pub async fn fetch(request: Request, env: Env, _ctx: Context) -> Result<Response> {
    // Keep platform errors, credentials and visitor addresses out of public responses.
    match route(request, env).await {
        Ok(response) => Ok(response),
        Err(_) => reject(502),
    }
}
