#![forbid(unsafe_code)]
mod bridge;
mod engine;
mod guard;
mod identity;
mod policy;
#[cfg(test)]
mod tests;
mod transport;

use anyhow::{Context, Result};
use std::path::Path;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let action = args
        .next()
        .context("expected issue, stage, activate, check, reconcile, guard or rollback")?;
    if matches!(action.as_str(), "proxy" | "probe") {
        transport::run(Path::new("/policy"), action == "probe").await?;
        println!("ready");
        return Ok(());
    }
    let dir = Path::new(
        &args
            .next()
            .context("supply the private deployment directory")?,
    )
    .canonicalize()?;
    let plan = policy::Plan::read(&dir)?;
    let lock = std::fs::File::open(&dir)?;
    lock.try_lock().context("operation already in progress")?;
    if action == "guard" {
        return bridge::restore(&dir, &plan);
    }
    engine::run(&action, &dir, &plan)
}
