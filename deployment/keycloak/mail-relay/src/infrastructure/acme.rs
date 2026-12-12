//! Pin ACME requests to the existing CA and use the same TLS policy as the relay.
use super::http::request;
use crate::config::get;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http_body_util::{BodyExt, Full};
use hyper::{Request, body::Bytes};
use instant_acme::{Account, AccountCredentials, BodyWrapper, BytesResponse, HttpClient};
use openssl::pkey::PKey;
use serde::Deserialize;
use serde_json::json;
use std::{fs, pin::Pin};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

const CA: &str = "acme-v02.api.letsencrypt.org";
struct IssuerClient;

async fn send(req: Request<BodyWrapper<Bytes>>) -> Result<BytesResponse> {
    let (parts, body) = req.into_parts();
    ensure!(
        parts.uri.scheme_str() == Some("https")
            && parts.uri.authority().map(|v| v.as_str()) == Some(CA),
        "unexpected CA endpoint"
    );
    let path = parts
        .uri
        .path_and_query()
        .context("missing CA path")?
        .as_str();
    let body = body.collect().await?.to_bytes().to_vec();
    let io = TcpStream::connect((CA, 443)).await?;
    let response = request(io, CA, parts.method, path, body, None).await?;
    Ok(BytesResponse::from(response.map(Full::new)))
}
impl HttpClient for IssuerClient {
    fn request(
        &self,
        req: Request<BodyWrapper<Bytes>>,
    ) -> Pin<Box<dyn Future<Output = Result<BytesResponse, instant_acme::Error>> + Send>> {
        Box::pin(async {
            send(req)
                .await
                .map_err(|err| instant_acme::Error::Other(err.into()))
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registration {
    status: String,
    location: String,
    terms_of_service_agreed: bool,
}
pub async fn account() -> Result<Account> {
    let registration: Registration = serde_json::from_slice(&fs::read(get("ACME_REGISTRATION")?)?)?;
    let prefix = format!("https://{CA}/acme/acct/");
    ensure!(
        registration.status == "valid"
            && registration.terms_of_service_agreed
            && registration
                .location
                .strip_prefix(&prefix)
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit())),
        "invalid ACME registration"
    );
    let pem = Zeroizing::new(fs::read(get("ACME_ACCOUNT_KEY")?)?);
    let key = PKey::private_key_from_pem(&pem)?;
    let der = Zeroizing::new(key.private_key_to_pkcs8()?);
    let credentials: AccountCredentials = serde_json::from_value(json!({
        "id":registration.location,"directory":format!("https://{CA}/directory"),
        "key_pkcs8":URL_SAFE_NO_PAD.encode(&der)
    }))?;
    Ok(Account::builder_with_http(Box::new(IssuerClient))
        .from_credentials(credentials)
        .await?)
}
