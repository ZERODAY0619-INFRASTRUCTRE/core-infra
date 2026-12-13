//! Apply transactions to one private network namespace.
use super::guard;
use anyhow::{Context, Result, ensure};
use domains::{
    access::Plan,
    isolation::{PendingConnection, Protection, protections},
    routing::{Fleet, Workload},
};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[derive(PartialEq, Debug)]
pub enum Change {
    Validate,
    Install,
    Remove,
}
fn enter(plan: &Plan, c: &Workload) -> Result<Command> {
    let owner = fs::read_link(format!("/proc/{}/ns/net", c.pid))?;
    ensure!(
        owner != fs::read_link("/proc/self/ns/net")?,
        "refusing to change the host namespace"
    );
    let mut cmd = Command::new("/usr/bin/nsenter");
    if plan.rootless {
        cmd.arg("-U");
    }
    cmd.args(["-t", &c.pid.to_string(), "-n", "--"]);
    Ok(cmd)
}

// Only forget a direct, unanswered SYN. A translated flow has a different reply source.
pub fn retry_pending(plan: &Plan, node: &Workload, pending: PendingConnection) -> Result<()> {
    let destination = pending.destination.to_string();
    let result = enter(plan, node)?
        .env("LC_ALL", "C")
        .args([
            "/usr/sbin/conntrack",
            "-D",
            "-p",
            "tcp",
            "--state",
            "SYN_SENT",
            "--orig-src",
            &pending.source.to_string(),
            "--orig-dst",
            &destination,
            "--reply-src",
            &destination,
            "--dport",
            &pending.port.to_string(),
        ])
        .output()?;
    let no_match = result.status.code() == Some(1)
        && String::from_utf8_lossy(&result.stderr)
            .trim()
            .ends_with(": 0 flow entries have been deleted.");
    ensure!(
        result.status.success() || no_match,
        "failed to retry pending one-off connection"
    );
    Ok(())
}

fn nft(
    plan: &Plan,
    c: &Workload,
    args: &[&str],
    input: Option<&str>,
) -> Result<std::process::Output> {
    let mut cmd = enter(plan, c)?;
    cmd.arg("/usr/sbin/nft").args(args);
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
pub fn rules_ready(plan: &Plan, c: &Workload) -> Result<bool> {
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
    let expected = rules(plan, c);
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
pub fn update(plan: &Plan, c: &Workload, mode: Change) -> Result<()> {
    let mut transaction = String::new();
    if installed(plan, c)? {
        transaction = format!("delete table inet {}\n", plan.table());
    }
    if mode != Change::Remove {
        transaction.push_str(&rules(plan, c));
    }
    if !transaction.is_empty() {
        let args = if mode == Change::Validate {
            &["--check", "-f", "-"][..]
        } else {
            &["-f", "-"][..]
        };
        let result = nft(plan, c, args, Some(&transaction))?;
        ensure!(
            result.status.success(),
            "could not apply namespace rules ({mode:?})"
        );
    }
    Ok(())
}
pub fn extend_guard(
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
pub fn rules(plan: &Plan, service: &Workload) -> String {
    let mut local_checks = String::new();
    let mut outgoing = String::new();
    let mut incoming = String::new();
    let mut guard = String::new();
    for rule in protections(plan, service) {
        match rule {
            Protection::RequireTunnel { port, host_probe } => {
                if let Some(probe) = host_probe {
                    // Redirect the host's local check to the path filter, never to the backend.
                    let source = probe.gateway;
                    let check = probe.port;
                    local_checks.push_str(&format!(
                        "  ip saddr {source} tcp dport {port} counter redirect to :{check}\n"
                    ));
                    incoming.push_str(&format!(
                        "  tcp dport {check} ip saddr != {source} counter reject with tcp reset\n"
                    ));
                    incoming.push_str(&format!("  tcp dport {check} ct original proto-dst != {port} counter reject with tcp reset\n"));
                }
                incoming.push_str(&format!("  iifname != \"lo\" tcp dport {port} ct state != established counter reject with tcp reset\n"));
            }
            Protection::SendToProxy {
                destination,
                port,
                local_port,
            } => {
                outgoing.push_str(&format!(
                    "  ip daddr {destination} tcp dport {port} counter redirect to :{local_port}\n"
                ));
                guard.push_str(&format!("  ip daddr {destination} tcp dport {port} ct state != established counter reject with tcp reset\n"));
            }
        }
    }
    if !local_checks.is_empty() {
        local_checks = format!(
            " chain host_health {{ type nat hook prerouting priority -105; policy accept;\n{local_checks} }}\n"
        );
    }
    format!(
        "table inet {} {{\n{local_checks} chain redirect_clients {{ type nat hook output priority -105; policy accept;\n{outgoing} }}\n chain protect_output {{ type filter hook output priority 5; policy accept;\n{guard} }}\n chain protect_input {{ type filter hook input priority 5; policy accept;\n{incoming} }}\n}}\n",
        plan.table()
    )
}
