use crate::config::Settings;
use anyhow::{Context, Result, ensure};
use hyper::Method;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{net::UnixStream, time::timeout};

use super::http::request;
pub const PROVIDER: &str = "api.cloudflare.com";

fn confirmation(data: &[u8], recipient: &str) -> Result<String> {
    let body: Value = serde_json::from_slice(data)?;
    let result = &body["result"];
    ensure!(body["success"] == true, "provider error");
    let mut accepted = Vec::new();
    for field in [
        "permanent_bounces",
        "suppressed_recipients",
        "delivered",
        "queued",
    ] {
        if let Some(items) = result.get(field) {
            let list = items.as_array().context("malformed delivery result")?;
            if matches!(field, "delivered" | "queued") {
                accepted.extend(list)
            } else {
                ensure!(list.is_empty(), "not delivered");
            }
        }
    }
    ensure!(
        accepted.len() == 1
            && accepted[0]
                .as_str()
                .is_some_and(|addr| addr.eq_ignore_ascii_case(recipient)),
        "wrong recipient"
    );
    Ok(result["message_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("missing ID")?
        .to_owned())
}
pub fn message(cfg: &Settings, to: &str, key: &str) -> Value {
    let link = format!("{}/login-actions/action-token?key={key}", cfg.issuer);
    json!({"from":{"address":cfg.sender,"name":"SSO"},"to":to,"subject":"SSO 이메일 주소 확인",
        "text": format!("SSO에 등록한 이메일 주소를 확인하려면 아래 링크를 여세요.\n\n{link}\n\n직접 요청하지 않았다면 이 메일을 무시하셔도 됩니다."),
        "html":format!("<p>SSO에 등록한 이메일 주소를 확인하려면 아래 링크를 여세요.</p><p><a href=\"{link}\">이메일 주소 확인</a></p><p>직접 요청하지 않았다면 이 메일을 무시하셔도 됩니다.</p>")})
}
pub async fn submit(cfg: &Settings, to: &str, key: &str) -> Result<String> {
    timeout(Duration::from_secs(20), async {
        let io = UnixStream::connect("/egress/cloudflare.sock").await?;
        let url = format!("/client/v4/accounts/{}/email/sending/send", cfg.account);
        let response = request(
            io,
            PROVIDER,
            Method::POST,
            &url,
            serde_json::to_vec(&message(cfg, to, key))?,
            Some(&cfg.api_token),
        )
        .await?;
        confirmation(response.body(), to)
    })
    .await?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_single_accepted_recipient() {
        let recipient = "test@example.test";
        let mut data =
            json!({"success":true,"result":{"message_id":"fixture","queued":[recipient]}});
        assert!(confirmation(data.to_string().as_bytes(), recipient).is_ok());
        assert!(confirmation(data.to_string().as_bytes(), "someone@example.test").is_err());
        data["result"]["suppressed_recipients"] = json!([recipient]);
        assert!(confirmation(data.to_string().as_bytes(), recipient).is_err());
    }
}
