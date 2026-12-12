use crate::{
    config::{Settings, digest, same},
    infrastructure::{cloudflare, receipts::atomic},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

pub async fn deliver(settings: &Settings, recipient: &str, token: &str) -> Result<()> {
    once(settings, token, || {
        cloudflare::submit(settings, recipient, token)
    })
    .await
}

fn accepted(path: &Path) -> Result<String> {
    let data: Value = serde_json::from_slice(&fs::read(path)?)?;
    let previous = data["digest"].as_str().context("missing receipt digest")?;
    ensure!(
        data["status"] == "accepted"
            && previous.len() == 64
            && previous.bytes().all(|b| b.is_ascii_hexdigit()),
        "pending receipt"
    );
    Ok(previous.to_owned())
}
fn authorized(path: &Path, recipient: &str) -> Result<()> {
    ensure!(
        same(fs::read_to_string(path)?.trim(), recipient),
        "unauthorized delivery"
    );
    Ok(())
}

// A durable reservation survives timeouts and restarts. Never automatically retry an uncertain send.
pub async fn once<F, Fut>(cfg: &Settings, action: &str, submit: F) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<String>>,
{
    let fingerprint = digest(action);
    let first = cfg.state.join("delivery.json");
    let commissioning = !cfg.policy.try_exists()?;
    let path = if !commissioning {
        authorized(&cfg.policy, &cfg.recipient)?;
        if same(&accepted(&first)?, &fingerprint) {
            return Ok(());
        }
        let events = cfg.state.join("events");
        fs::create_dir_all(&events)?;
        events.join(format!("{fingerprint}.json"))
    } else {
        first
    };
    if path.try_exists()? {
        ensure!(
            same(&accepted(&path)?, &fingerprint),
            "send already reserved"
        );
        return Ok(());
    }
    if commissioning {
        authorized(&cfg.state.join("one-send.permit"), &cfg.recipient)?;
    }
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?
        .sync_all()?;
    let receipt = |status: &str, id: &str| {
        atomic(
            &path,
            &serde_json::to_vec(&json!({
                "status":status,"digest":fingerprint,"provider_message_id":id
            }))?,
            0o600,
        )
    };
    receipt("submitting", "")?;
    if commissioning {
        fs::remove_file(cfg.state.join("one-send.permit"))?;
    }
    let id = submit().await?;
    ensure!(!id.is_empty(), "missing message ID");
    receipt("accepted", &id)
}
