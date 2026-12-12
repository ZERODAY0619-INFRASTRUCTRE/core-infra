#![forbid(unsafe_code)]
mod config;
mod domains;
mod infrastructure;
use anyhow::{Result, ensure};
use infrastructure::smtp;
use std::{env, process::ExitCode, time::Duration};
use tokio::time::timeout;

async fn run() -> Result<()> {
    let name = config::get("RELAY_NAME")?;
    ensure!(config::host(&name), "invalid mail server name");
    ensure!(env::args().len() == 2, "expected one mode");
    match env::args().nth(1).as_deref() {
        Some("relay") => smtp::serve(name, config::Settings::read()?).await,
        Some("challenge") => infrastructure::challenge::serve(&name).await,
        Some("renew") => {
            timeout(
                Duration::from_secs(180),
                domains::certificates::renew(&name),
            )
            .await?
        }
        Some("health") => timeout(Duration::from_secs(4), smtp::health(&name)).await?,
        _ => anyhow::bail!("unknown mode"),
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if run().await.is_ok() {
        ExitCode::SUCCESS
    } else {
        eprintln!("Mail relay failed. Check the selected mode, configuration and mounted files.");
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests;
