//! Host-side operations are kept separate from the unprivileged TCP workers.
use crate::policy::{self, Fleet, Plan, Workload};
use crate::{bridge, guard};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

pub const IMAGE: &str = "localhost/tomori/service-mtls:2026.12.13-tcp";

fn docker(args: &[&str]) -> Result<String> {
    let result = Command::new("docker").args(args).output()?;
    ensure!(result.status.success(), "Docker {} failed", args[0]);
    Ok(String::from_utf8(result.stdout)?.trim().to_string())
}

fn sidecar(plan: &Plan, key: &str) -> String {
    format!("{}-{key}-mtls-2026.12.13-tcp", plan.group)
}

fn lookup(selector: &str) -> Result<Workload> {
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

fn inventory(plan: &Plan, partial: bool) -> Result<Fleet> {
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
    policy::wire(plan, &mut fleet, partial)?;
    Ok(fleet)
}

fn nft(
    plan: &Plan,
    c: &Workload,
    args: &[&str],
    input: Option<&str>,
) -> Result<std::process::Output> {
    let owner = fs::read_link(format!("/proc/{}/ns/net", c.pid))?;
    ensure!(
        owner != fs::read_link("/proc/self/ns/net")?,
        "refusing to change the host namespace"
    );
    let mut cmd = Command::new("/usr/bin/nsenter");
    if plan.rootless {
        cmd.arg("-U");
    }
    cmd.args(["-t", &c.pid.to_string(), "-n", "--", "/usr/sbin/nft"])
        .args(args);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(text) = input {
        child
            .stdin
            .take()
            .context("nft input")?
            .write_all(text.as_bytes())?
    }
    Ok(child.wait_with_output()?)
}
fn installed(plan: &Plan, c: &Workload) -> Result<bool> {
    let result = nft(plan, c, &["list", "tables"], None)?;
    ensure!(result.status.success(), "namespace inspection failed");
    Ok(String::from_utf8(result.stdout)?
        .lines()
        .any(|l| l == format!("table inet {}", plan.table())))
}
fn rules_ready(plan: &Plan, c: &Workload) -> Result<bool> {
    if !installed(plan, c)? {
        return Ok(false);
    }
    let result = nft(
        plan,
        c,
        &["-n", "list", "table", "inet", &plan.table()],
        None,
    )?;
    ensure!(result.status.success(), "could not read installed filters");
    let live = String::from_utf8(result.stdout)?;
    let expected = policy::rules(plan, c);
    Ok(expected
        .lines()
        .filter(|r| r.contains(" counter "))
        .all(|r| {
            let (prefix, action) = r.trim().split_once(" counter ").expect("counter rule");
            let prefix = prefix.replace("ct state != established", "ct state != ");
            live.lines()
                .any(|row| row.trim().starts_with(&prefix) && row.trim().ends_with(action))
        }))
}
fn update(plan: &Plan, c: &Workload, mode: &str) -> Result<()> {
    let mut rules = String::new();
    if installed(plan, c)? {
        rules = format!("delete table inet {}\n", plan.table());
    }
    if mode != "remove" {
        rules.push_str(&policy::rules(plan, c));
    }
    if !rules.is_empty() {
        let args = if mode == "dry" {
            &["--check", "-f", "-"][..]
        } else {
            &["-f", "-"][..]
        };
        let result = nft(plan, c, args, Some(&rules))?;
        ensure!(result.status.success(), "could not {mode} namespace rules");
    }
    Ok(())
}
fn extend_guard(
    plan: &Plan,
    key: &str,
    c: &Workload,
    fleet: Option<&Fleet>,
    dry: bool,
) -> Result<()> {
    let Some(table) = plan.guards.get(key) else {
        return Ok(());
    };
    let result = nft(plan, c, &["-a", "list", "table", "inet", table], None)?;
    ensure!(result.status.success(), "missing managed filter");
    let listing = String::from_utf8(result.stdout)?;
    let mut changes = guard::remove(plan, table, &listing)?;
    if let Some(fleet) = fleet {
        changes.push_str(&guard::additions(plan, table, key, fleet)?);
    }
    if !changes.is_empty() {
        let args = if dry {
            &["-c", "-f", "-"][..]
        } else {
            &["-f", "-"][..]
        };
        ensure!(
            nft(plan, c, args, Some(&changes))?.status.success(),
            "guard transaction failed"
        );
    }
    Ok(())
}
fn current(plan: &Plan, key: &str) -> Result<Option<(String, String)>> {
    let name = sidecar(plan, key);
    let row = docker(&[
        "ps",
        "-a",
        "--no-trunc",
        "--filter",
        &format!("name=^/{name}$"),
        "--format",
        "{{.ID}}",
    ])?;
    if row.is_empty() {
        return Ok(None);
    }
    let fields = docker(&[
        "container",
        "inspect",
        "-f",
        r#"{{index .Config.Labels "io.tomori.mtls"}} {{.HostConfig.NetworkMode}} {{.Image}} {{.State.Running}}"#,
        &row,
    ])?;
    let (label, rest) = fields.split_once(' ').context("bad worker label")?;
    ensure!(
        label == plan.group,
        "refusing to replace an unrelated container"
    );
    Ok(Some((row, rest.into())))
}
fn remove_worker(plan: &Plan, key: &str) -> Result<()> {
    if let Some((id, _)) = current(plan, key)? {
        docker(&["rm", "-f", &id])?;
    }
    Ok(())
}
fn start(dir: &Path, plan: &Plan, key: &str, c: &Workload) -> Result<()> {
    let name = sidecar(plan, key);
    let bytes = serde_json::to_vec(&c.routes)?;
    let routes = policy::routes_file(dir, key);
    if let Some((id, tag)) = current(plan, key)? {
        if tag == format!("container:{} {} true", c.id, plan.image_id)
            && fs::read(&routes).ok().as_ref() == Some(&bytes)
        {
            let ns = docker(&["container", "inspect", "-f", "{{.State.Pid}}", &id])?;
            if fs::read_link(format!("/proc/{ns}/ns/net"))?
                == fs::read_link(format!("/proc/{}/ns/net", c.pid))?
            {
                return Ok(());
            }
        }
        remove_worker(plan, key)?;
    }
    let temp = routes.with_extension("tmp");
    fs::write(&temp, bytes)?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&temp, fs::Permissions::from_mode(0o444))?;
    fs::rename(temp, routes)?;
    let volume = format!(
        "type=bind,source={},target=/policy,readonly",
        dir.join(key).display()
    );
    docker(&[
        "run",
        "-d",
        "--pull",
        "never",
        "--network",
        &format!("container:{}", c.id),
        "--name",
        &name,
        "--label",
        &format!("io.tomori.mtls={}", plan.group),
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges",
        "--read-only",
        "--user",
        "65532:65532",
        "--log-driver",
        "none",
        "--memory",
        "96m",
        "--pids-limit",
        "32",
        "--restart",
        "on-failure",
        "--mount",
        &volume,
        IMAGE,
        "proxy",
    ])?;
    Ok(())
}

pub fn run(action: &str, dir: &Path, plan: &Plan) -> Result<()> {
    if action == "issue" {
        return plan.generate(dir);
    }
    if action == "rollback" {
        bridge::apply(plan, None, false)?;
        let mut errors = 0;
        for (key, selector) in &plan.nodes {
            let result = match lookup(selector) {
                Ok(c) => update(plan, &c, "remove")
                    .and_then(|_| extend_guard(plan, key, &c, None, false)),
                Err(_) if plan.optional.contains(key) => continue,
                Err(e) => Err(e),
            };
            match result {
                Ok(()) => println!("restored {key}"),
                Err(_) => {
                    errors += 1;
                    eprintln!("could not restore {key}")
                }
            }
        }
        ensure!(
            errors == 0,
            "restore every namespace before removing any workers"
        );
        for key in plan.nodes.keys() {
            remove_worker(plan, key)?;
        }
        return Ok(());
    }
    ensure!(
        matches!(action, "stage" | "activate" | "check" | "reconcile"),
        "unknown action"
    );
    ensure!(
        docker(&["image", "inspect", "-f", "{{.Id}}", IMAGE])? == plan.image_id,
        "image pin mismatch"
    );
    let partial = action == "reconcile";
    let fleet = inventory(plan, partial)?;
    let bridges = bridge::resolve(plan)?;
    bridge::apply(plan, Some(&bridges), true)?;
    let mut ready = true;
    for (key, node) in &fleet {
        if action != "check" {
            update(plan, node, "dry").with_context(|| format!("rule check {key}"))?;
            extend_guard(plan, key, node, Some(&fleet), true)
                .with_context(|| format!("guard check {key}"))?;
            start(dir, plan, key, node).with_context(|| format!("start {key}"))?;
        }
        ready &= rules_ready(plan, node)?;
    }

    for (key, node) in &fleet {
        let (id, tag) = current(plan, key)?.context("missing proxy")?;
        ensure!(
            tag == format!("container:{} {} true", node.id, plan.image_id),
            "unexpected proxy image or network"
        );
        let pid = docker(&["container", "inspect", "-f", "{{.State.Pid}}", &id])?;
        ensure!(
            fs::read_link(format!("/proc/{pid}/ns/net"))?
                == fs::read_link(format!("/proc/{}/ns/net", node.pid))?,
            "detached proxy"
        );
    }
    if action != "check" {
        for (key, node) in &fleet {
            extend_guard(plan, key, node, Some(&fleet), false)
                .with_context(|| format!("guard {key}"))?;
        }
    }
    // Start every listener before testing a pair. A caller may also own a receiver.
    let mut connections = 0;
    for (key, node) in &fleet {
        let name = sidecar(plan, key);
        let response = docker(&["exec", &name, "/service-mtls", "probe"])
            .with_context(|| format!("authenticate {key}"))?;
        ensure!(
            response == "ready",
            "mutual authentication failed for {key}"
        );
        connections += node.routes.iter().filter(|r| !r.server).count();
    }
    println!(
        "authenticated {connections} paths across {} namespaces",
        fleet.len()
    );
    if action == "stage" {
        return Ok(());
    }
    if action == "check" {
        bridge::check(plan, &bridges)?;
        ensure!(ready, "missing namespace rules");
        ensure!(
            fs::read(dir.join("inventory.json"))? == serde_json::to_vec(&fleet)?,
            "namespace inventory changed"
        );
        return Ok(());
    }
    let check = inventory(plan, partial)?;
    ensure!(
        serde_json::to_vec(&fleet)? == serde_json::to_vec(&check)?,
        "inventory changed while staging"
    );
    if action == "reconcile"
        && ready
        && fs::read(dir.join("inventory.json")).ok() == Some(serde_json::to_vec(&fleet)?)
    {
        if bridge::check(plan, &bridges).is_ok() {
            return Ok(());
        }
        return bridge::enforce(dir, plan, &bridges);
    }
    for (key, node) in &fleet {
        if update(plan, node, "install").is_err() {
            if !ready && action == "activate" {
                for target in fleet.values() {
                    update(plan, target, "remove")?
                }
            }
            bail!("failed to activate {key}");
        }
    }
    bridge::enforce(dir, plan, &bridges)?;
    fs::write(dir.join("inventory.json"), serde_json::to_vec(&fleet)?)?;
    println!("active");
    Ok(())
}
