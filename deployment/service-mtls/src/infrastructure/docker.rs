//! Resolve the identity and network owner of each Docker workload.
use anyhow::{Context, Result, ensure};
use domains::{
    access::Plan,
    routing::{Fleet, Workload},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
};
pub fn docker(args: &[&str]) -> Result<String> {
    let result = Command::new("docker").args(args).output()?;
    ensure!(result.status.success(), "Docker {} failed", args[0]);
    Ok(String::from_utf8(result.stdout)?.trim().to_string())
}

pub fn lookup(selector: &str) -> Result<Workload> {
    let id = if let Some((project, service)) = selector.split_once('/') {
        let rows = docker(&[
            "ps",
            "-q",
            "--no-trunc",
            "--filter",
            &format!("label=com.docker.compose.project={project}"),
            "--filter",
            &format!("label=com.docker.compose.service={service}"),
        ])?;
        ensure!(rows.len() == 64, "expected one running service");
        rows
    } else {
        selector.to_owned()
    };
    let fields =
        r#"{{.Id}} {{.State.Pid}} {{.HostConfig.NetworkMode}} {{json .NetworkSettings.Networks}}"#;
    let record = docker(&["container", "inspect", "-f", fields, &id])?;
    let mut row = record.splitn(4, ' ');
    let id = row.next().context("no ID")?.to_string();
    let pid = row.next().context("no pid")?.parse()?;
    let mode = row.next().context("no mode")?;
    ensure!(
        pid > 1 && !matches!(mode, "host" | "none") && !mode.starts_with("container:"),
        "select the isolated namespace owner"
    );
    let networks: BTreeMap<String, Value> =
        serde_json::from_str(row.next().context("no networks")?)?;
    let addresses = networks
        .into_iter()
        .filter_map(|(n, v)| Some((n, v["IPAddress"].as_str()?.parse().ok()?)))
        .collect();
    Ok(Workload {
        id,
        pid,
        addresses,
        routes: vec![],
    })
}

pub fn inventory(plan: &Plan, partial: bool) -> Result<Fleet> {
    let mut fleet = Fleet::new();
    let mut used = BTreeSet::new();
    for (name, selector) in &plan.nodes {
        let c = match lookup(selector) {
            Ok(c) => c,
            Err(_) if partial || plan.optional.contains(name) => continue,
            Err(e) => return Err(e.context(format!("resolve {name}"))),
        };
        ensure!(used.insert(c.id.clone()), "duplicate network owner");
        fleet.insert(name.clone(), c);
    }

    Ok(fleet)
}
