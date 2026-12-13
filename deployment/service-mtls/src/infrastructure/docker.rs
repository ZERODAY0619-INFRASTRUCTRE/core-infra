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

fn compose_owner(plan: &Plan, role: &str, project: &str, service: &str) -> Result<Option<String>> {
    let rows = docker(&[
        "ps",
        "--no-trunc",
        "--filter",
        &format!("label=com.docker.compose.project={project}"),
        "--filter",
        &format!("label=com.docker.compose.service={service}"),
        "--format",
        r#"{{.ID}} {{.Label "com.docker.compose.oneoff"}}"#,
    ])?;
    let mut owner = None;
    for row in rows.lines() {
        let (id, label) = row.split_once(' ').unwrap_or((row, ""));
        ensure!(
            id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "bad container ID"
        );
        let command = if label.trim().eq_ignore_ascii_case("true") {
            if !plan.one_off.contains_key(role) {
                continue;
            }
            let data = docker(&[
                "container",
                "inspect",
                "-f",
                r#"[{{json .Path}},{{json .Args}}]"#,
                id,
            ])?;
            let (executable, args): (String, Option<Vec<String>>) = serde_json::from_str(&data)?;
            let mut invocation = vec![executable];
            invocation.extend(args.unwrap_or_default());
            Some(invocation)
        } else {
            ensure!(
                label.trim().is_empty() || label.trim().eq_ignore_ascii_case("false"),
                "unknown Compose role"
            );
            None
        };
        if plan.accepts_command(role, command.as_deref()) {
            ensure!(
                owner.is_none(),
                "multiple running containers match one role"
            );
            owner = Some(id.to_owned());
        }
    }
    Ok(owner)
}

pub fn lookup(plan: &Plan, role: &str) -> Result<Option<Workload>> {
    let selector = &plan.nodes[role];
    let id = if let Some((project, service)) = selector.split_once('/') {
        let Some(id) = compose_owner(plan, role, project, service)? else {
            return Ok(None);
        };
        id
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
    Ok(Some(Workload {
        id,
        pid,
        addresses,
        routes: vec![],
    }))
}

fn verify_published_probes(plan: &Plan, role: &str, owner: &Workload) -> Result<()> {
    for link in plan.links.iter().filter(|link| link.server == role) {
        let Some(probe) = link.host_probe else {
            continue;
        };
        let data = docker(&[
            "container",
            "inspect",
            "-f",
            "{{json .NetworkSettings}}",
            &owner.id,
        ])?;
        let settings: Value = serde_json::from_str(&data)?;
        let gateway = settings["Networks"][&link.network]["Gateway"]
            .as_str()
            .context("missing Docker gateway")?
            .parse()?;
        let entries = settings["Ports"][format!("{}/tcp", link.port)]
            .as_array()
            .context("missing loopback publication")?;
        let mut addresses = vec![];
        for entry in entries {
            let ip = entry["HostIp"]
                .as_str()
                .context("missing bind address")?
                .parse()?;
            let port = entry["HostPort"]
                .as_str()
                .context("missing host port")?
                .parse()?;
            addresses.push(std::net::SocketAddrV4::new(ip, port));
        }
        probe.verify(gateway, &addresses)?;
    }
    Ok(())
}

pub fn inventory(plan: &Plan, partial: bool) -> Result<Fleet> {
    let mut fleet = Fleet::new();
    let mut used = BTreeSet::new();
    for name in plan.nodes.keys() {
        let Some(c) = lookup(plan, name).with_context(|| format!("resolve {name}"))? else {
            ensure!(
                partial || plan.optional.contains(name),
                "missing service {name}"
            );
            continue;
        };
        ensure!(used.insert(c.id.clone()), "duplicate network owner");
        verify_published_probes(plan, name, &c)?;
        fleet.insert(name.clone(), c);
    }

    Ok(fleet)
}
