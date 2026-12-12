use crate::{config::get, domains::certificates::valid_token};
use anyhow::{Result, ensure};
use http_body_util::Full;
use hyper::{
    Method, Request, Response,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{
    fs,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{net::UnixListener, time::timeout};

fn answer<B>(
    req: Request<B>,
    name: &str,
    dir: &Path,
) -> Result<Response<Full<Bytes>>, hyper::http::Error> {
    let proof = req
        .uri()
        .path()
        .strip_prefix("/.well-known/acme-challenge/")
        .filter(|key| {
            valid_token(key)
                && req.method() == Method::GET
                && req.uri().query().is_none()
                && req.headers().get("host").is_some_and(|h| h == name)
        })
        .and_then(|key| fs::read(dir.join(key)).ok())
        .filter(|data| data.len() <= 512);
    Response::builder()
        .status(if proof.is_some() { 200 } else { 404 })
        .header("cache-control", "no-store")
        .header("content-type", "text/plain")
        .body(Full::new(Bytes::from(proof.unwrap_or_default())))
}
pub async fn serve(name: &str) -> Result<()> {
    let dir = PathBuf::from(get("RELAY_ACME_DIR")?).join("challenges");
    let path = PathBuf::from(get("RELAY_CHALLENGE_SOCKET")?);
    if let Ok(info) = path.symlink_metadata() {
        ensure!(
            info.file_type().is_socket(),
            "refuse to unlink a non-socket"
        );
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o660))?;
    loop {
        let (stream, _) = listener.accept().await?;
        let service =
            service_fn(|req: Request<Incoming>| std::future::ready(answer(req, name, &dir)));
        let _ = timeout(
            Duration::from_secs(5),
            http1::Builder::new()
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), service),
        )
        .await;
    }
}
