#![forbid(unsafe_code)]
mod application;
mod infrastructure;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result};
use std::path::PathBuf;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args
        .next()
        .context("expected issue, stage, activate, check, reconcile, guard or rollback")?;
    match command.as_str() {
        "proxy" | "probe" => application::proxy(command == "probe").await,
        _ => {
            let dir = PathBuf::from(
                args.next()
                    .context("supply the private deployment directory")?,
            );
            application::control(command.parse()?, &dir)
        }
    }
}
