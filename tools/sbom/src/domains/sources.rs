use anyhow::{Context, Result, ensure};
use serde_json::Value as Json;
use std::{fs, path::Path, process::Command};

use super::report::{normalize, property, sha256};
use crate::infrastructure::{command_scan, root, run};
fn git(repo: &Path, args: &[&str]) -> Result<String> {
    run(Command::new("git").current_dir(repo).args(args))
}
pub(crate) fn sources() -> Result<Json> {
    let base = root()?;
    let work = tempfile::tempdir()?;
    let path = work.path().join("inputs");
    let app = "apps/caddy-proxy-manager";
    run(Command::new("python3")
        .current_dir(&base)
        .args(["scripts/app-source.py", "check"]))
    .context("prepare the pinned application first")?;
    let revision = git(&base, &["rev-parse", "HEAD"])?;
    let manifest: Json = serde_json::from_str(&git(
        &base,
        &[
            "show",
            &format!(
                "{}:patches/caddy-proxy-manager/upstream.json",
                revision.trim()
            ),
        ],
    )?)?;
    let tree = manifest["patched_tree"]
        .as_str()
        .context("missing app tree")?;
    ensure!(
        git(&base.join(app), &["rev-parse", "HEAD^{tree}"])?.trim() == tree,
        "checkout differs from committed patch series"
    );
    let mut locks = vec![];
    let mut props = vec![property("core-infra:app-tree", tree)];
    for (prefix, hash) in [("", revision.trim()), (app, tree)] {
        let repo = base.join(prefix);
        for entry in git(&repo, &["ls-tree", "-rz", hash])?.split_terminator('\0') {
            let (info, relative) = entry.split_once('\t').context("invalid tree entry")?;
            let input = Path::new(prefix).join(relative);
            let file = input
                .file_name()
                .and_then(|f| f.to_str())
                .context("bad path")?;
            let ecosystem = match file {
                "Cargo.lock" => "cargo",
                "bun.lock" => "npm",
                "go.mod" => "golang",
                "Cargo.toml" | "go.sum" | "package.json" => "",
                _ => continue,
            };
            ensure!(
                info.starts_with("100644 blob ") || info.starts_with("100755 blob "),
                "expected regular manifest"
            );
            let contents = git(
                &repo,
                &[
                    "cat-file",
                    "blob",
                    info.split_whitespace().last().context("missing blob")?,
                ],
            )?;
            let target = path.join(&input);
            fs::create_dir_all(target.parent().context("missing parent")?)?;
            fs::write(target, &contents)?;
            props.push(property(
                &format!("core-infra:sha256:{}", input.display()),
                &sha256(contents.as_bytes()),
            ));
            if !ecosystem.is_empty() {
                locks.push((format!("/{}", input.display()), format!("pkg:{ecosystem}/")));
            }
        }
    }
    let doc = command_scan(work.path(), "dir:inputs", "core-infra", revision.trim())?;
    for (location, prefix) in locks {
        ensure!(
            doc["components"]
                .as_array()
                .context("no components")?
                .iter()
                .any(|c| {
                    c["purl"].as_str().is_some_and(|s| s.starts_with(&prefix))
                        && c["properties"].as_array().into_iter().flatten().any(|p| {
                            p["name"]
                                .as_str()
                                .is_some_and(|s| s.starts_with("syft:location:"))
                                && p["value"] == location
                        })
                }),
            "Syft missed {location}"
        );
    }
    normalize(doc, "application", "core-infra", revision.trim(), props)
}
