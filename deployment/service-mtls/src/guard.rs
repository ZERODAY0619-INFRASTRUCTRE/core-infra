//! Extend an existing default-deny table only for explicitly paired namespaces.
use crate::policy::{Fleet, Plan};
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

pub fn remove(plan: &Plan, table: &str, listing: &str) -> Result<String> {
    let mut commands = String::new();
    let mut chain = "";
    let marker = format!("comment \"{}\"", plan.table());
    for row in listing.lines().map(str::trim) {
        if row.starts_with("chain ") {
            chain = row.split_whitespace().nth(1).unwrap_or_default();
        }
        if row.contains(&marker) {
            ensure!(matches!(chain, "input" | "output"), "unexpected rule owner");
            let handle = row
                .split_once("# handle ")
                .ok_or_else(|| anyhow::anyhow!("missing handle"))?
                .1
                .trim()
                .parse::<u64>()?;
            commands.push_str(&format!(
                "delete rule inet {table} {chain} handle {handle}\n"
            ));
        }
    }
    Ok(commands)
}

pub fn additions(plan: &Plan, table: &str, key: &str, fleet: &Fleet) -> Result<String> {
    let mut rules = BTreeSet::new();
    let mut add = |chain: &str, filter: String| {
        rules.insert(format!(
            "insert rule inet {table} {chain} {filter} ct state new accept comment \"{}\"\n",
            plan.table()
        ));
    };
    for link in &plan.links {
        let Some(server) = fleet.get(&link.server) else {
            continue;
        };
        let ip = server.addresses[&link.network];
        let port = link.secure;
        if key == link.server {
            for (chain, device) in [("input", "iifname"), ("output", "oifname")] {
                add(
                    chain,
                    format!(
                        "{device} \"lo\" ip saddr {ip} ip daddr {ip} tcp dport {}",
                        link.port
                    ),
                );
            }
            for client in &link.clients {
                if let Some(c) = fleet.get(client) {
                    let source = c.addresses[&link.network];
                    add(
                        "input",
                        format!("ip saddr {source} ip daddr {ip} tcp dport {port}"),
                    );
                }
            }
        } else if link.clients.iter().any(|c| c == key) {
            let source = fleet[key].addresses[&link.network];
            add(
                "output",
                format!("ip saddr {source} ip daddr {ip} tcp dport {port}"),
            );
            add(
                "input",
                format!("iifname \"lo\" ip daddr 127.0.0.1 tcp dport {port}"),
            );
            add(
                "output",
                format!("oifname \"lo\" ip daddr 127.0.0.1 tcp dport {port}"),
            );
        }
    }
    ensure!(!rules.is_empty(), "unused guard");
    Ok(rules.into_iter().collect())
}
