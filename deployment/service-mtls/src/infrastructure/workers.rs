//! Pin every proxy to its workload namespace and verified local image.
use super::{docker::docker, state};
use anyhow::{Context, Result, ensure};
use domains::{access::Plan, routing::Workload};
use std::{fs, path::Path};

fn image(plan: &Plan) -> String {
    format!("localhost/tomori/service-mtls:{}", plan.release.tag())
}
fn sidecar(plan: &Plan, key: &str) -> String {
    format!("{}-{key}-mtls-{}", plan.group, plan.release.tag())
}
pub fn verify_image(plan: &Plan) -> Result<()> {
    ensure!(
        docker(&["image", "inspect", "-f", "{{.Id}}", &image(plan)])? == plan.image_id,
        "image pin mismatch"
    );
    Ok(())
}
fn current(plan: &Plan, key: &str) -> Result<Option<(String, String)>> {
    let name = sidecar(plan, key);
    let escaped = name.replace('.', "[.]");
    let row = docker(&[
        "ps",
        "-a",
        "--no-trunc",
        "--filter",
        &format!("name=^/{escaped}$"),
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
pub fn remove_worker(plan: &Plan, key: &str) -> Result<()> {
    if let Some((id, _)) = current(plan, key)? {
        docker(&["rm", "-f", &id])?;
    }
    Ok(())
}
pub fn start(dir: &Path, plan: &Plan, key: &str, c: &Workload) -> Result<()> {
    let name = sidecar(plan, key);
    let bytes = serde_json::to_vec(&c.routes)?;
    let routes = state::routes_file(dir, key);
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
        &image(plan),
        "proxy",
    ])?;
    Ok(())
}

pub fn verify(plan: &Plan, key: &str, node: &Workload) -> Result<()> {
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
    Ok(())
}
pub fn authenticate(plan: &Plan, key: &str) -> Result<()> {
    let result = docker(&["exec", &sidecar(plan, key), "/service-mtls", "probe"])
        .with_context(|| format!("authenticate {key}"))?;
    ensure!(result == "ready", "mutual authentication failed for {key}");
    Ok(())
}
