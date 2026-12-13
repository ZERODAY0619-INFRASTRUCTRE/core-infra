use crate::{
    config::{Settings, digest, valid_issuer},
    domains::{
        delivery,
        verification::{self, Action, Kind},
    },
    infrastructure::{cloudflare, smtp, tls},
};
use anyhow::Result;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
};
use openssl::ssl::{Ssl, SslConnector, SslMethod, SslVerifyMode};
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use tokio_openssl::SslStream;

const TO: &str = "recipient@example.test";
const SERVER: &str = "relay.example.test";
fn fixture(dir: &Path) -> Settings {
    Settings {
        issuer: "https://issuer.example.test/realms/example".into(),
        username: "fixture".into(),
        password: digest("fixture").into(),
        sender: "sender@example.test".into(),
        peer: "192.0.2.2".parse().unwrap(),
        account: String::new(),
        api_token: String::new().into(),
        recipient: digest(TO),
        subject: digest("owner"),
        state: dir.into(),
        policy: dir.join("transactional"),
    }
}

fn action(settings: &Settings, kind: &str, subject: &str, age: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let header = json!({"alg":"HS512","kid":"fixture"});
    let mut body = json!({"iss":settings.issuer,"sub":subject,"aud":[settings.issuer],"eml":TO,
        "typ":kind,"iat":now-age,"exp":now+3600,"jti":"one","nonce":"two"});
    if kind == "reset-credentials" {
        body["azp"] = json!("fixture");
        body["asid"] = json!("session.tab.client");
        body["exp"] = json!(now + 300);
    }
    format!(
        "{}.{}.{}",
        B64.encode(header.to_string()),
        B64.encode(body.to_string()),
        B64.encode([0; 64])
    )
}

#[test]
fn verification_redacts_sender_metadata_and_bounds_scope() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let c = fixture(temp.path());
    let key = action(&c, "verify-email", "owner", 0);
    let url = format!(
        "{}/login-actions/action-token?key={key}&client_id=fixture",
        c.issuer
    );
    let raw = format!(
        "From: SSO <{}>\r\nTo: {TO}\r\nX-Originating-IP: 192.0.2.1\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
        c.sender,
        STANDARD.encode(&url)
    );
    let checked = verification::extract(&c, raw.as_bytes(), TO)?;
    assert_eq!(checked.key, key);
    assert_eq!(checked.kind, Kind::VerifyEmail);
    let outbound = cloudflare::message(&c, TO, &checked).to_string();
    assert!(!outbound.contains("192.0.2.1") && !outbound.contains("client_id"));
    for bad in [
        action(&c, "execute-actions", "owner", 0),
        action(&c, "verify-email", "other", 0),
        action(&c, "verify-email", "owner", 120),
    ] {
        assert!(verification::validate(&c, &bad, TO).is_err());
    }
    assert!(verification::validate(&c, &key, "other@example.test").is_err());
    assert!(
        verification::extract(&c, raw.replace("text/plain", "text/html").as_bytes(), TO).is_err()
    );
    for invalid in [
        "http://example.test/realms/demo",
        "https://x@example.test/realms/test",
        "https://example.test/realms/demo?",
    ] {
        assert!(!valid_issuer(invalid));
    }
    Ok(())
}

#[test]
fn password_recovery_accepts_native_keycloak_mail() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let c = fixture(temp.path());
    let key = action(&c, "reset-credentials", "owner", 0);
    let raw = format!(
        "From: SSO <{}>\r\nTo: {TO}\r\nContent-Type: text/plain\r\n\r\n{}/login-actions/action-token?key={key}&execution=step&client_id=fixture&tab_id=tab&client_data=private\r\n",
        c.sender, c.issuer
    );
    let checked = verification::extract(&c, raw.as_bytes(), TO)?;
    assert_eq!(checked.kind, Kind::ResetPassword);
    let outbound = cloudflare::message(&c, TO, &checked);
    assert_eq!(outbound["subject"], "TOMORI ID 비밀번호 재설정");
    for field in ["text", "html"] {
        let text = outbound[field].as_str().unwrap();
        assert!(text.contains(&format!(
            "{}/login-actions/action-token?key={key}",
            c.issuer
        )));
        assert!(
            !text.contains("private") && !text.contains("execution") && !text.contains("tab_id")
        );
    }
    for bad in [
        raw.replace("execution=step", "execution=step&execution=other"),
        raw.replace("execution=step", "redirect_uri=other"),
        raw.replace(&key, &action(&c, "verify-email", "owner", 0)),
        raw.replace(&key, &action(&c, "reset-credentials", "other", 0)),
        raw.replace(&key, &action(&c, "reset-credentials", "owner", 2)),
    ] {
        assert!(verification::extract(&c, bad.as_bytes(), TO).is_err());
    }
    let parts: Vec<_> = key.split('.').collect();
    let claims: serde_json::Value = serde_json::from_slice(&B64.decode(parts[1])?)?;
    for field in ["asid", "azp", "nonce", "eml"] {
        let mut changed = claims.clone();
        changed.as_object_mut().unwrap().remove(field);
        let bad = key.replace(parts[1], &B64.encode(changed.to_string()));
        assert!(verification::validate(&c, &bad, TO).is_err());
    }
    Ok(())
}

fn verification_action(key: &str) -> Action {
    Action {
        kind: Kind::VerifyEmail,
        key: key.into(),
    }
}

#[tokio::test]
async fn recovery_requires_commissioning_and_does_not_consume_verification_permit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cfg = fixture(dir.path());
    let unexpected = || async { panic!("unexpected provider call") };
    let mut reset = Action {
        kind: Kind::ResetPassword,
        key: "reset".into(),
    };
    let permit = cfg.state.join("one-send.permit");
    fs::write(&permit, &cfg.recipient)?;
    assert!(delivery::once(&cfg, &reset, unexpected).await.is_err());
    assert!(permit.exists());
    delivery::once(&cfg, &verification_action("initial"), || async {
        Ok("ok".into())
    })
    .await?;
    fs::write(&cfg.policy, &cfg.recipient)?;
    delivery::once(&cfg, &reset, || async { Ok("ok".into()) }).await?;
    delivery::once(&cfg, &reset, unexpected).await?;
    reset.key = "another".into();
    delivery::once(&cfg, &reset, unexpected).await?;
    assert_eq!(fs::read_dir(cfg.state.join("events"))?.count(), 1);
    delivery::once(&cfg, &verification_action("verify"), || async {
        Ok("ok".into())
    })
    .await?;
    assert_eq!(fs::read_dir(cfg.state.join("events"))?.count(), 2);
    Ok(())
}

#[tokio::test]
async fn accepted_and_uncertain_sends_survive_restart() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let c = fixture(temp.path());
    let unexpected = || async { panic!("unexpected provider call") };
    assert!(
        delivery::once(&c, &verification_action("first"), unexpected)
            .await
            .is_err()
    );
    fs::write(c.state.join("one-send.permit"), &c.recipient)?;
    delivery::once(&c, &verification_action("first"), || async {
        Ok("accepted".into())
    })
    .await?;
    let c = fixture(temp.path());
    delivery::once(&c, &verification_action("first"), unexpected).await?;
    fs::write(&c.policy, &c.recipient)?;
    delivery::once(&c, &verification_action("first"), unexpected).await?;
    assert!(
        delivery::once(&c, &verification_action("second"), || async {
            anyhow::bail!("timeout")
        })
        .await
        .is_err()
    );
    assert!(
        delivery::once(&c, &verification_action("second"), unexpected)
            .await
            .is_err()
    );
    delivery::once(&c, &verification_action("third"), || async {
        Ok("confirmed".into())
    })
    .await?;
    delivery::once(&c, &verification_action("third"), unexpected).await?;
    Ok(())
}

#[tokio::test]
async fn smtp_requires_authentication_and_rejects_another_recipient() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cfg = fixture(tmp.path());
    let (mut client, server) = duplex(4096);
    let proof = STANDARD.encode(format!("\0{}\0{}", cfg.username, cfg.password.as_str()));
    let exchange = format!(
        "EHLO client\r\nMAIL FROM:<{}>\r\nAUTH PLAIN {proof}\r\nMAIL FROM:<{}>\r\nRCPT TO:<{TO}>\r\nRCPT TO:<outside@example.test>\r\nDATA\r\nmalformed\r\n.\r\nQUIT\r\n",
        cfg.sender, cfg.sender
    );
    let response = async {
        client.write_all(exchange.as_bytes()).await?;
        let mut reply = String::new();
        client.read_to_string(&mut reply).await?;
        Ok::<_, anyhow::Error>(reply)
    };
    let (result, reply) = tokio::join!(smtp::session(server, SERVER, &cfg), response);
    result?;
    let lines = reply?;
    assert!(
        lines.contains("530 ")
            && lines.contains("235 ")
            && lines.contains("503 ")
            && lines.contains("550 ")
            && lines.contains("221 ")
    );
    assert!(!lines.contains(&proof));
    Ok(())
}

fn ephemeral_pair(path: &Path) -> Result<Vec<u8>> {
    let cert = path.join("cert");
    let key = path.join("key");
    let result = Command::new("openssl")
        .args([
            "req",
            "-new",
            "-x509",
            "-nodes",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-384",
            "-days",
            "1",
            "-subj",
            &format!("/CN={SERVER}"),
            "-addext",
            &format!("subjectAltName=DNS:{SERVER}"),
            "-out",
        ])
        .arg(&cert)
        .arg("-keyout")
        .arg(&key)
        .output()?;
    assert!(result.status.success());
    let mut pem = fs::read(&cert)?;
    pem.extend(fs::read(key)?);
    Ok(pem)
}
#[test]
fn renewal_requires_a_trusted_matching_certificate() -> Result<()> {
    use crate::domains::certificates::{bundle_ok, valid_token};
    let folder = tempfile::tempdir()?;
    let other = tempfile::tempdir()?;
    let pem = ephemeral_pair(folder.path())?;
    ephemeral_pair(other.path())?;
    let issuer = folder.path().join("cert");
    assert!(!bundle_ok(&pem, SERVER, &issuer)?);
    assert!(bundle_ok(&pem, "different.example.invalid", &issuer).is_err());
    assert!(bundle_ok(&pem, SERVER, &other.path().join("cert")).is_err());
    assert!(valid_token("challenge_example-1234"));
    for key in [
        "short",
        "../challenge_example-1234",
        "challenge_example-1234/",
    ] {
        assert!(!valid_token(key));
    }
    Ok(())
}

#[tokio::test]
async fn tls_only_offers_the_approved_groups() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let pem = ephemeral_pair(tmp.path())?;
    let ca = tmp.path().join("cert");
    for (group, allowed) in [
        ("X25519MLKEM768", true),
        ("P-521", true),
        ("X25519", false),
        ("P-256", false),
    ] {
        let mut connector = SslConnector::builder(SslMethod::tls_client())?;
        connector.set_ca_file(&ca)?;
        connector.set_verify(SslVerifyMode::PEER);
        connector.set_groups_list(group)?;
        let ssl: Ssl = connector.build().configure()?.into_ssl(SERVER)?;
        let (client, server) = duplex(65536);
        let mut client = SslStream::new(ssl, client)?;
        let (accepted, connected) = tokio::join!(
            tls::accept(server, SERVER, &pem),
            std::pin::Pin::new(&mut client).connect()
        );
        assert_eq!(accepted.is_ok() && connected.is_ok(), allowed, "{group}");
    }
    let (a, b) = duplex(65536);
    let (server, client) = tokio::join!(tls::accept(a, SERVER, &pem), tls::connect(b, SERVER, &ca));
    server?;
    client?;
    Ok(())
}
