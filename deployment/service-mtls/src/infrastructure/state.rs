//! Store private plans and the last authenticated deployment snapshot.
use anyhow::{Context, Result, ensure};
use domains::{access::Plan, routing::Fleet};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub fn lock(dir: &Path) -> Result<fs::File> {
    ensure!(
        fs::metadata(dir)?.permissions().mode() & 0o077 == 0,
        "private root required"
    );
    let lock = fs::File::open(dir)?;
    lock.try_lock().context("operation already in progress")?;
    Ok(lock)
}
pub fn read(dir: &Path) -> Result<Plan> {
    let plan: Plan = serde_json::from_slice(&fs::read(dir.join("plan.json"))?)?;
    plan.validate()?;
    Ok(plan)
}
pub fn matches(dir: &Path, fleet: &Fleet) -> Result<bool> {
    let last = match fs::read(dir.join("inventory.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    Ok(last == serde_json::to_vec(fleet)?)
}
pub fn save(dir: &Path, fleet: &Fleet) -> Result<()> {
    let temp = dir.join("inventory.tmp");
    fs::write(&temp, serde_json::to_vec(fleet)?)?;
    fs::rename(temp, dir.join("inventory.json"))?;
    Ok(())
}
pub fn routes_file(dir: &Path, node: &str) -> PathBuf {
    dir.join(node).join("routes.json")
}
