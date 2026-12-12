use anyhow::{Context, Result, ensure};
use serde_json::Value as Json;
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
};

use super::report::{normalize, property};
use crate::infrastructure::{command_scan, run};
pub(crate) fn docker(args: &[&str]) -> Result<String> {
    run(Command::new("docker").args(args))
}
fn image_id(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}
pub(crate) fn running() -> Result<BTreeMap<String, String>> {
    let ids = docker(&["ps", "--no-trunc", "--quiet"])?;
    let names: Vec<_> = ids.lines().collect();
    ensure!(!names.is_empty(), "no active containers");
    let mut args = vec!["container", "inspect", "--format", "{{.Image}}"];
    args.extend(&names);
    let output = docker(&args)?;
    ensure!(
        output.lines().count() == names.len() && output.lines().all(image_id),
        "incomplete image snapshot"
    );
    Ok(names
        .into_iter()
        .zip(output.lines())
        .map(|(id, img)| (id.to_owned(), img.to_owned()))
        .collect())
}
fn alias(s: &str) -> Option<&str> {
    let short = s.strip_prefix("localhost/tomori/")?;
    let (name, version) = short.split_once(':')?;
    let (number, flavor) = version.split_once('-')?;
    let valid = |v: &str| {
        v.starts_with(|c: char| c.is_ascii_lowercase())
            && v.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    };
    (valid(name)
        && valid(flavor)
        && (2..=4).contains(&number.split('.').count())
        && number
            .split('.')
            .all(|v| !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit())))
    .then_some(short)
}
pub(crate) fn image(
    raw: Json,
    id: &str,
    platform: &str,
    tags: &[String],
) -> Result<(String, Json)> {
    ensure!(image_id(id), "full Docker image ID required");
    ensure!(
        platform.starts_with("linux/")
            && platform.len() > 6
            && platform[6..]
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || v == b'_'),
        "invalid platform"
    );
    let aliases: BTreeSet<&str> = tags.iter().filter_map(|s| alias(s)).collect();
    let (name, version) = aliases
        .first()
        .and_then(|s| s.split_once(':'))
        .unwrap_or(("image", id));
    let mut props = vec![
        property("docker:image:id", id),
        property("docker:image:platform", platform),
    ];
    if !aliases.is_empty() {
        props.push(property(
            "core-infra:aliases",
            &aliases.into_iter().collect::<Vec<_>>().join(","),
        ));
    }
    Ok((
        format!("{}-{}.cdx.json", name, &id[7..23]),
        normalize(raw, "container", name, version, props)?,
    ))
}

pub(crate) fn scan_image(id: &str) -> Result<(String, Json)> {
    ensure!(image_id(id), "invalid local ID");
    let work = tempfile::tempdir()?;
    let archive = work.path().join("image.tar");
    let info = docker(&[
        "image",
        "inspect",
        "--format",
        "{{.Os}}/{{.Architecture}} {{json .RepoTags}}",
        id,
    ])?;
    let (platform, labels) = info.trim().split_once(' ').context("missing platform")?;
    let tags = serde_json::from_str::<Option<Vec<String>>>(labels)?.unwrap_or_default();
    // Use the selected Docker context to save a single immutable ID. Syft receives no daemon credentials.
    run(Command::new("docker")
        .args(["image", "save", "--output"])
        .arg(&archive)
        .arg(id))?;
    let doc = command_scan(work.path(), "docker-archive:image.tar", "image", id)?;
    image(doc, id, platform, &tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_immutable_id_and_local_release_alias() {
        assert!(image_id(&format!("sha256:{}", "ab".repeat(32))));
        assert!(!image_id("sha256:abcdef"));
        assert!(!image_id(&format!("sha256:{}", "F".repeat(64))));
        assert_eq!(
            alias("localhost/tomori/mail-relay:1.2.3-cloudflare-r1"),
            Some("mail-relay:1.2.3-cloudflare-r1")
        );
        for tag in [
            "registry.example.invalid/api:1.2-prod",
            "localhost/tomori/site/api:1.2-prod",
            "localhost/tomori/api:latest",
            "localhost/tomori/api:1..2-release",
        ] {
            assert!(alias(tag).is_none());
        }
    }
}
