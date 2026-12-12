//! Only manifest blobs and immutable local images enter the scanner.
#![forbid(unsafe_code)]
mod domains;
mod infrastructure;
use anyhow::{Context, Result, bail, ensure};
use domains::{
    images::{image, running, scan_image},
    report::sha256,
    sources::sources,
};
use infrastructure::{root, write_file};
use serde_json::Value as Json;
use std::{collections::BTreeSet, env, fs, path::Path};

fn generate(target: &Path, args: &[String]) -> Result<()> {
    let parent = target.parent().context("missing output parent")?;
    let parent = if parent.as_os_str().is_empty() {
        env::current_dir()?
    } else {
        parent.canonicalize()?
    };
    ensure!(
        !parent.starts_with(root()?) && target.symlink_metadata().is_err(),
        "choose a new private directory outside the checkout"
    );
    let temp = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(parent)?;
    let mut sums = String::new();
    let mut emit = |name: String, doc: Json| -> Result<()> {
        let mut content = serde_json::to_vec_pretty(&doc)?;
        content.push(b'\n');
        write_file(temp.path(), &name, &content)?;
        sums.push_str(&format!("{}  {name}\n", sha256(&content)));
        Ok(())
    };
    match args {
        [mode] if mode == "source" => emit("core-infra-source.cdx.json".into(), sources()?)?,
        [mode, file, id, platform, tags @ ..] if mode == "import" => {
            let raw = serde_json::from_slice(&fs::read(file)?)?;
            let (name, doc) = image(raw, id, platform, tags)?;
            emit(name, doc)?;
        }
        [mode, refs @ ..]
            if (mode == "running" && refs.is_empty()) || (mode == "image" && !refs.is_empty()) =>
        {
            let snapshot = if mode == "running" {
                Some(running()?)
            } else {
                None
            };
            let ids: BTreeSet<String> = if let Some(ref live) = snapshot {
                live.values().cloned().collect()
            } else {
                let mut cmd = vec!["image", "inspect", "--format", "{{.Id}}", "--"];
                cmd.extend(refs.iter().map(String::as_str));
                let output = domains::images::docker(&cmd)?;
                ensure!(
                    output.lines().count() == refs.len(),
                    "incomplete image list"
                );
                output.lines().map(str::to_owned).collect()
            };
            for id in ids {
                let (name, doc) = scan_image(&id)?;
                emit(name, doc)?;
            }
            if let Some(before) = snapshot {
                ensure!(before == running()?, "containers changed during scan");
            }
        }
        _ => bail!("expected source, running, image REF... or import FILE ID PLATFORM [TAG...]"),
    }
    write_file(temp.path(), "SHA256SUMS", sums.as_bytes())?;
    ensure!(target.symlink_metadata().is_err(), "output exists");
    fs::rename(temp.path(), target)?;
    println!("Generated {} CycloneDX inventories", sums.lines().count());
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    ensure!(
        args.len() >= 3 && args[0] == "--out",
        "usage: infra-sbom --out NEW_DIRECTORY source|running|image REF...|import FILE ID PLATFORM [TAG...]"
    );
    generate(Path::new(&args[1]), &args[2..])
}
