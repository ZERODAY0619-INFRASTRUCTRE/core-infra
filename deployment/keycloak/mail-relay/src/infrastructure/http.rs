use anyhow::{Result, ensure};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response,
    body::Bytes,
    client::conn::http1,
    header::{AUTHORIZATION, CONTENT_TYPE, HOST, HeaderValue},
};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};

use super::tls::{connect, trust};
pub async fn request<S>(
    io: S,
    host: &'static str,
    method: Method,
    path: &str,
    body: Vec<u8>,
    bearer: Option<&str>,
) -> Result<Response<Bytes>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let tls = connect(io, host, trust()).await?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(tls)).await?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header(HOST, host)
        .header("connection", "close");
    if let Some(token) = bearer {
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))?;
        value.set_sensitive(true);
        req = req
            .header(AUTHORIZATION, value)
            .header(CONTENT_TYPE, "application/json");
    } else if !body.is_empty() {
        req = req.header(CONTENT_TYPE, "application/jose+json");
    }
    let res = sender
        .send_request(req.body(Full::new(Bytes::from(body)))?)
        .await?;
    ensure!(res.status().is_success(), "provider rejected request");
    let (parts, incoming) = res.into_parts();
    let data = Limited::new(incoming, 65536)
        .collect()
        .await
        .map_err(|_| anyhow::anyhow!("invalid response"))?
        .to_bytes();
    Ok(Response::from_parts(parts, data))
}
