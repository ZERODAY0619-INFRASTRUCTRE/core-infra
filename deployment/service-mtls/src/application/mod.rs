//! Run one operator action under the deployment lock.
mod deployment;
mod rollback;
use crate::infrastructure::{certificates, firewall::bridge, state, transport};
use anyhow::Result;
use domains::rollout::Operation;
use std::path::Path;

pub async fn proxy(probe: bool) -> Result<()> {
    transport::run(Path::new("/policy"), probe).await?;
    println!("ready");
    Ok(())
}
pub fn control(operation: Operation, dir: &Path) -> Result<()> {
    let dir = dir.canonicalize()?;
    let _lock = state::lock(&dir)?;
    let plan = state::read(&dir)?;
    match operation {
        Operation::Issue => certificates::generate(&dir, &plan),
        Operation::RestoreGuard => bridge::restore(&dir, &plan),
        Operation::Rollback => rollback::restore(&plan),
        Operation::Deploy(mode) => deployment::run(mode, &dir, &plan),
    }
}
