use futures_util::StreamExt;
use worker::{ByteStream, Headers, Response, Result};

pub fn empty(status: u16) -> Result<Response> {
    let response = Response::empty()?.with_status(status);
    response
        .headers()
        .set("Cache-Control", "private, no-store")?;
    Ok(response)
}

pub fn header(headers: &Headers, key: &str) -> Result<String> {
    Ok(headers.get(key)?.unwrap_or_default())
}

pub fn form_encoded(headers: &Headers) -> Result<bool> {
    let value = header(headers, "Content-Type")?;
    Ok(value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("application/x-www-form-urlencoded"))
}

pub async fn bounded_text(mut stream: ByteStream, limit: usize) -> Option<String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if chunk.len() > limit - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).ok()
}
