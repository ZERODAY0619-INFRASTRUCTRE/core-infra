use crate::{
    config::{Settings, digest, same},
    domains::verification::{Action, Kind},
    infrastructure::{cloudflare, receipts::atomic},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub async fn deliver(settings: &Settings, recipient: &str, action: &Action) -> Result<()> {
    once(settings, action, || {
        cloudflare::submit(settings, recipient, action)
    })
    .await
}

// Each relay serves one approved subject. Persist only timestamps, including uncertain attempts.
pub(super) fn reserve_recovery(state: &Path, now: u64) -> Result<bool> {
    let directory = File::open(state)?;
    directory.try_lock()?;
    let path = state.join("recovery-window.json");
    let mut times: Vec<u64> = if path.try_exists()? {
        serde_json::from_slice(&fs::read(&path)?)?
    } else {
        Vec::new()
    };
    times.retain(|t| now.saturating_sub(*t) < 3600);
    if times.len() >= 5 || times.iter().any(|t| now.saturating_sub(*t) < 60) {
        return Ok(false);
    }
    times.push(now);
    atomic(&path, &serde_json::to_vec(&times)?, 0o600)?;
    Ok(true)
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
pub async fn once<F, Fut>(cfg: &Settings, action: &Action, submit: F) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<String>>,
{
    let fingerprint = digest(&action.key);
    let first = cfg.state.join("delivery.json");
    let commissioning = !cfg.policy.try_exists()?;
    ensure!(
        !commissioning || action.kind == Kind::VerifyEmail,
        "recovery requires an established delivery policy"
    );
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
    if action.kind == Kind::ResetPassword
        && !reserve_recovery(
            &cfg.state,
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        )?
    {
        // Suppress repeat requests without inviting the SMTP client to retry.
        return Ok(());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_window_survives_restart_and_clock_changes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path();
        assert!(reserve_recovery(state, 1000)?);
        assert!(!reserve_recovery(state, 900)?);
        assert!(!reserve_recovery(state, 1059)?);
        for t in [1060, 1120, 1180, 1240] {
            assert!(reserve_recovery(state, t)?);
        }
        assert!(!reserve_recovery(state, 4599)?);
        assert!(reserve_recovery(state, 4600)?);
        fs::write(state.join("recovery-window.json"), b"broken")?;
        assert!(reserve_recovery(state, 8200).is_err());
        Ok(())
    }
}
