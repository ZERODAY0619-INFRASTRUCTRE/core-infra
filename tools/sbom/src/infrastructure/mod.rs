use anyhow::{Context, Result, ensure};
use serde_json::Value as Json;
use std::{
    env, fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) fn run(command: &mut Command) -> Result<String> {
    let output = command.output()?;
    ensure!(
        output.status.success(),
        "{:?} failed ({})",
        command.get_program(),
        output.status
    );
    Ok(String::from_utf8(output.stdout)?)
}
pub(crate) fn root() -> Result<PathBuf> {
    Ok(Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?)
}
pub(crate) fn command_scan(home: &Path, source: &str, name: &str, version: &str) -> Result<Json> {
    let mut cmd = Command::new("syft");
    cmd.env_clear()
        .env("PATH", env::var_os("PATH").context("PATH missing")?)
        .current_dir(home)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("TMPDIR", home)
        .env("SYFT_CHECK_FOR_APP_UPDATE", "false")
        .env("SYFT_JAVA_USE_NETWORK", "false")
        .env("SYFT_GOLANG_USE_PACKAGES_LIB", "false")
        .env("SYFT_FILE_METADATA_SELECTION", "none")
        .env("SYFT_JAVASCRIPT_INCLUDE_DEV_DEPENDENCIES", "true");
    for k in ["JAVASCRIPT", "PYTHON", "GOLANG"] {
        cmd.env(format!("SYFT_{k}_SEARCH_REMOTE_LICENSES"), "false");
    }
    let result = run(cmd.args([
        "scan",
        source,
        "--source-name",
        name,
        "--source-version",
        version,
        "--parallelism",
        "1",
        "-o",
        "cyclonedx-json@1.6",
    ]))?;
    Ok(serde_json::from_str(&result)?)
}
pub(crate) fn write_file(dir: &Path, name: &str, content: &[u8]) -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(dir.join(name))?;
    f.write_all(content)?;
    f.sync_all()?;
    Ok(())
}
