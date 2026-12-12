use crate::domain::forwarding::{ADDRESS, PROOF, replace_header};
use std::net::IpAddr;
use worker::{Fetch, Request, Response, Result, web_sys};

pub(crate) async fn forward(req: Request, visitor: IpAddr, proof: &str) -> Result<Response> {
    let headers = req.headers().clone();
    let discard: Vec<_> = headers.keys().filter(|key| replace_header(key)).collect();
    for key in discard {
        headers.delete(&key)?;
    }
    headers.set(ADDRESS, &visitor.to_string())?;
    headers.set(PROOF, proof)?;

    // Preserve the method, URL, streaming body and upgrade. A redirect must never
    // forward the proof or the user's cookies to a second destination.
    let options = web_sys::RequestInit::new();
    options.set_redirect(web_sys::RequestRedirect::Manual);
    options.set_headers_headers(&headers.0);
    let outgoing = web_sys::Request::new_with_request_and_init(req.inner(), &options)?;
    let response = Fetch::Request(outgoing.into()).send().await?;
    let reply = response.headers().clone();
    reply.delete(PROOF)?;
    reply.delete(ADDRESS)?;
    Ok(response.with_headers(reply))
}
