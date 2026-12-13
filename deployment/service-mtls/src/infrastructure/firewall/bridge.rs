//! Protect the Docker bridge even when a workload namespace is being replaced.
use anyhow::{Context, Result, ensure};
use domains::access::Plan;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
    process::Command,
    process::Stdio,
};

pub type Ports = BTreeMap<String, BTreeSet<u16>>;

pub fn resolve(plan: &Plan) -> Result<Ports> {
    let mut result = Ports::new();
    for link in &plan.links {
        let r = Command::new("docker")
            .args([
                "network",
                "inspect",
                "-f",
                r#"{{.Driver}} {{.Id}} {{index .Options "com.docker.network.bridge.name"}}"#,
                &link.network,
            ])
            .output()?;
        ensure!(r.status.success(), "missing private network");
        let output = String::from_utf8(r.stdout)?;
        let mut cols = output.split_whitespace();
        ensure!(cols.next() == Some("bridge"), "expected Docker bridge");
        let id = cols.next().context("network id")?;
        ensure!(
            id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid network"
        );
        let bridge = match cols.next() {
            Some(n) if !n.starts_with('<') => n.to_owned(),
            _ => format!("br-{}", &id[..12]),
        };
        result.entry(bridge).or_default().insert(link.port);
    }
    Ok(result)
}

fn nft(plan: &Plan) -> Result<Command> {
    let mut c = if plan.rootless {
        let path = std::env::var_os("XDG_RUNTIME_DIR").context("missing rootless runtime")?;
        let pid = fs::read_to_string(Path::new(&path).join("dockerd-rootless/child_pid"))?
            .trim()
            .parse::<u32>()?;
        ensure!(
            pid > 1
                && fs::read_link(format!("/proc/{pid}/ns/net"))?
                    != fs::read_link("/proc/self/ns/net")?,
            "rootless bridge must use a separate namespace"
        );
        let mut ns = Command::new("/usr/bin/nsenter");
        ns.args(["-U", "-t", &pid.to_string(), "-n", "--", "/usr/sbin/nft"]);
        ns
    } else {
        Command::new("/usr/sbin/nft")
    };
    c.stderr(Stdio::piped());
    Ok(c)
}

fn render(plan: &Plan, ports: &Ports) -> Result<String> {
    let mut data = format!(
        "table bridge {} {{\n chain forward {{ type filter hook forward priority 5; policy accept;\n",
        plan.table()
    );
    for (device, group) in ports {
        ensure!(
            device.starts_with("br-")
                && device.len() <= 15
                && device
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "use a dedicated Docker bridge"
        );
        for port in group {
            // Match both bridge ends so this rule never controls unrelated routed traffic.
            data.push_str(&format!("  meta ibrname \"{device}\" meta obrname \"{device}\" meta l4proto tcp tcp dport {port} tcp flags & (syn | ack) == syn counter drop\n"));
        }
    }
    data.push_str(" }\n}\n");
    Ok(data)
}

pub fn apply(plan: &Plan, ports: Option<&Ports>, dry: bool) -> Result<()> {
    let mut cmd = nft(plan)?;
    let result = cmd.args(["list", "tables"]).output()?;
    ensure!(result.status.success(), "bridge rules unavailable");
    let mut text = String::new();
    if String::from_utf8(result.stdout)?
        .lines()
        .any(|line| line == format!("table bridge {}", plan.table()))
    {
        text = format!("delete table bridge {}\n", plan.table());
    }
    if let Some(ports) = ports {
        text.push_str(&render(plan, ports)?);
    }
    if text.is_empty() {
        return Ok(());
    }
    let mut cmd = nft(plan)?;
    if dry {
        cmd.arg("-c");
    }
    let mut child = cmd.args(["-f", "-"]).stdin(Stdio::piped()).spawn()?;
    child
        .stdin
        .take()
        .context("nft input")?
        .write_all(text.as_bytes())?;
    ensure!(
        child.wait_with_output()?.status.success(),
        "bridge rule transaction failed"
    );
    Ok(())
}

pub fn restore(dir: &Path, plan: &Plan) -> Result<()> {
    let ports: Ports = serde_json::from_slice(&fs::read(dir.join("bridges.json"))?)?;
    apply(plan, Some(&ports), false)
}
pub fn enforce(dir: &Path, plan: &Plan, ports: &Ports) -> Result<()> {
    let tmp = dir.join("bridges.tmp");
    fs::write(&tmp, serde_json::to_vec(ports)?)?;
    apply(plan, Some(ports), false)?;
    fs::rename(tmp, dir.join("bridges.json"))?;
    Ok(())
}

pub fn check(plan: &Plan, ports: &Ports) -> Result<()> {
    let result = nft(plan)?
        .args(["list", "table", "bridge", &plan.table()])
        .output()?;
    ensure!(result.status.success(), "missing bridge protection");
    let text = String::from_utf8(result.stdout)?;
    for (name, values) in ports {
        for port in values {
            ensure!(
                text.lines()
                    .any(|line| line.contains(&format!("ibrname \"{name}\""))
                        && line.contains(&format!("tcp dport {port} "))
                        && line.contains("drop")),
                "missing protected bridge port"
            );
        }
    }
    Ok(())
}
