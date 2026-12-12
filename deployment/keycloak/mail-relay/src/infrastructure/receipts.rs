use anyhow::{Context, Result};

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

pub fn atomic(path: &Path, content: &[u8], mode: u32) -> Result<()> {
    let parent = path.parent().context("missing parent")?;
    let mut salt = [0; 16];
    openssl::rand::rand_bytes(&mut salt)?;
    let temp = parent.join(format!(".pending-{:032x}", u128::from_ne_bytes(salt)));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temp)?;
    let result = (|| -> Result<()> {
        f.write_all(content)?;
        f.sync_all()?;
        fs::rename(&temp, path)?;
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
