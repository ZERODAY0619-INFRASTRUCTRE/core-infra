//! Bound secret reads and publish the private runtime configuration on tmpfs.
use std::fs::{self, OpenOptions};
use std::io::{self, Error, ErrorKind, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub const SOURCE: &str = "/var/lib/aigo/router_config.yaml";
pub const RUNTIME: &str = "/run/aigo/router.yaml";
pub const METRICS: &str = "/run/secrets/metrics-token";
pub const SCOPED: &str = "/run/continuum-scoped";
pub const VALKEY_PASSWORD: &str = "/run/secrets/valkey-password";

pub fn read_source() -> io::Result<String> {
    fs::read_to_string(SOURCE)
}

pub fn read_private(path: &Path) -> io::Result<String> {
    const MAX_BYTES: u64 = 64 * 1024;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > MAX_BYTES || meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "invalid private file type, size or permissions",
        ));
    }
    let mut data = String::new();
    fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut data)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "private file grew during read",
        ));
    }
    Ok(data)
}

pub fn publish(config: &str) -> io::Result<()> {
    let temp = format!("{RUNTIME}.{}", std::process::id());
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    file.write_all(config.as_bytes())?;
    drop(file);
    fs::rename(temp, RUNTIME)
}
