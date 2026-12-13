use crate::config::Settings;
use crate::domains::verification::{Action, Kind};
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
pub fn message(cfg: &Settings, to: &str, action: &Action) -> Value {
    // Rebuild the message so SMTP headers, IP addresses and session parameters stay private.
    let link = format!(
        "{}/login-actions/action-token?key={}",
        cfg.issuer, action.key
    );
    let (sender, title, instructions) = match action.kind {
        Kind::VerifyEmail => (
            "SSO",
            "이메일 주소 확인",
            "SSO에 등록한 이메일 주소를 확인하려면 아래 링크를 여세요.",
        ),
        Kind::ResetPassword => (
            "TOMORI ID",
            "비밀번호 재설정",
            "아래 링크에서 새 비밀번호를 설정하세요. 링크는 발급 후 5분 동안 한 번만 사용할 수 있습니다. 변경 후에는 기존 인증 수단으로 다시 로그인해 주세요.",
        ),
    };
    let notice = "직접 요청하지 않았다면 링크를 열지 말고 이 메일을 삭제하세요.";
    json!({
        "from":{"address":cfg.sender,"name":sender},
        "to":to,
        "subject":format!("{sender} {title}"),
        "text":format!("{instructions}\n\n{link}\n\n{notice}"),
        "html":format!("<p>{instructions}</p><p><a href=\"{link}\">{title}</a></p><p>{notice}</p>")
    })
}
pub async fn submit(cfg: &Settings, to: &str, action: &Action) -> Result<String> {
    timeout(Duration::from_secs(20), async {
        let io = UnixStream::connect("/egress/cloudflare.sock").await?;
        let url = format!("/client/v4/accounts/{}/email/sending/send", cfg.account);
        let response = request(
            io,
            PROVIDER,
            Method::POST,
            &url,
            serde_json::to_vec(&message(cfg, to, action))?,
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
