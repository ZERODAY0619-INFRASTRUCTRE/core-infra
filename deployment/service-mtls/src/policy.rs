//! Convert one private deployment plan into a fixed set of per-namespace tunnels.
use crate::{identity, transport::Endpoint};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::{Ipv4Addr, SocketAddrV4},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub group: String,
    pub image_id: String,
    #[serde(default)]
    pub rootless: bool,
    #[serde(default)]
    pub optional: BTreeSet<String>,
    #[serde(default)]
    pub guards: BTreeMap<String, String>,
    pub nodes: BTreeMap<String, String>,
    pub links: Vec<Link>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub name: String,
    pub clients: Vec<String>,
    pub server: String,
    pub network: String,
    pub port: u16,
    pub secure: u16,
}

pub fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 38
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

impl Plan {
    pub fn read(dir: &Path) -> Result<Self> {
        ensure!(
            fs::metadata(dir)?.permissions().mode() & 0o077 == 0,
            "private root required"
        );
        let plan: Self = serde_json::from_slice(&fs::read(dir.join("plan.json"))?)?;
        ensure!(
            valid(&plan.group) && !plan.links.is_empty() && !plan.nodes.is_empty(),
            "invalid group"
        );
        ensure!(
            plan.image_id
                .strip_prefix("sha256:")
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())),
            "pin the image ID"
        );
        ensure!(
            plan.optional.iter().all(|k| plan.nodes.contains_key(k)),
            "unknown optional client"
        );
        ensure!(
            plan.guards.iter().all(
                |(n, t)| plan.nodes.contains_key(n) && matches!(t.as_str(), "netguard" | "cpm")
            ),
            "unknown namespace guard"
        );
        let mut names = BTreeSet::new();
        let mut ports = BTreeSet::new();
        for (name, target) in &plan.nodes {
            ensure!(
                valid(name)
                    && !target.starts_with('-')
                    && !target.is_empty()
                    && target
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-/".contains(&c)),
                "invalid node"
            );
        }
        for l in &plan.links {
            ensure!(
                !l.network.is_empty()
                    && !l.network.starts_with('-')
                    && l.network
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                "invalid bridge name"
            );
            ensure!(
                valid(&l.name) && names.insert(&l.name),
                "duplicate or invalid link"
            );
            ensure!(
                (1024..32768).contains(&l.secure) && l.port > 0 && ports.insert(l.secure),
                "duplicate or invalid TLS port"
            );
            ensure!(
                plan.nodes.contains_key(&l.server)
                    && !plan.optional.contains(&l.server)
                    && !l.clients.is_empty(),
                "missing server or clients"
            );
            let mut clients = BTreeSet::new();
            for c in &l.clients {
                ensure!(
                    l.name.len() + c.len() <= 58
                        && plan.nodes.contains_key(c)
                        && c != &l.server
                        && clients.insert(c),
                    "unknown or repeated peer"
                );
            }
        }
        ensure!(
            plan.links.iter().all(|l| !ports.contains(&l.port)),
            "overlapping application and TLS ports"
        );
        Ok(plan)
    }

    pub fn table(&self) -> String {
        format!("service_mtls_{}", self.group.replace('-', "_"))
    }
    pub fn generate(&self, dir: &Path) -> Result<()> {
        for id in self.nodes.keys() {
            let p = dir.join(id);
            fs::create_dir(&p)?;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755))?;
        }
        for l in &self.links {
            let server = dir.join(&l.server);
            let s = format!("{}-receiver", l.name);
            identity::issue(&server, &s, true)?;
            for client in &l.clients {
                let p = dir.join(client);
                let c = format!("{}.from.{client}", l.name);
                identity::issue(&p, &c, false)?;
                for (from, to, file) in [(&server, &p, &s), (&p, &server, &c)] {
                    let file = format!("{file}.crt");
                    fs::copy(from.join(&file), to.join(file))?;
                }
            }
        }
        // The enclosing directory is private. Only the owning namespace receives this subdirectory.
        for id in self.nodes.keys() {
            for item in fs::read_dir(dir.join(id))? {
                fs::set_permissions(item?.path(), fs::Permissions::from_mode(0o444))?;
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub struct Workload {
    pub id: String,
    pub pid: u32,
    pub addresses: BTreeMap<String, Ipv4Addr>,
    pub routes: Vec<Endpoint>,
}
pub type Fleet = BTreeMap<String, Workload>;

pub fn wire(plan: &Plan, fleet: &mut Fleet, partial: bool) -> Result<()> {
    let mut destinations = BTreeSet::new();
    for link in &plan.links {
        let Some(receiver) = fleet.get_mut(&link.server) else {
            ensure!(partial, "missing receiver");
            continue;
        };
        let ip = *receiver
            .addresses
            .get(&link.network)
            .context("receiver network missing")?;
        ensure!(
            !ip.is_loopback() && !ip.is_unspecified() && destinations.insert((ip, link.port)),
            "ambiguous destination"
        );
        let name = format!("{}-receiver", link.name);
        let address = SocketAddrV4::new(ip, link.secure);
        receiver.routes.push(Endpoint {
            listen: address,
            destination: SocketAddrV4::new(ip, link.port),
            server: true,
            identity: name.clone(),
            trust: link
                .clients
                .iter()
                .map(|s| format!("{}.from.{s}", link.name))
                .collect(),
        });
        for client in &link.clients {
            let Some(node) = fleet.get_mut(client) else {
                ensure!(partial || plan.optional.contains(client), "missing client");
                continue;
            };
            ensure!(
                node.addresses.contains_key(&link.network),
                "client does not share network for {}",
                link.name
            );
            node.routes.push(Endpoint {
                listen: SocketAddrV4::new(Ipv4Addr::LOCALHOST, link.secure),
                destination: address,
                server: false,
                identity: format!("{}.from.{client}", link.name),
                trust: vec![name.clone()],
            });
        }
    }
    if partial {
        fleet.retain(|_, v| !v.routes.is_empty())
    }
    ensure!(
        !fleet.is_empty() && fleet.values().all(|n| !n.routes.is_empty()),
        "unused workload"
    );
    Ok(())
}

pub fn routes_file(dir: &Path, node: &str) -> PathBuf {
    dir.join(node).join("routes.json")
}

pub fn rules(plan: &Plan, service: &Workload) -> String {
    let mut outgoing = String::new();
    let mut incoming = String::new();
    let mut guard = String::new();
    for r in &service.routes {
        if r.server {
            let dest = r.destination;
            // Keep existing streams intact while refusing all new nonlocal plaintext connections.
            incoming.push_str(&format!("  iifname != \"lo\" tcp dport {} ct state != established counter reject with tcp reset\n",dest.port()));
        } else {
            let original = plan
                .links
                .iter()
                .find(|l| l.secure == r.listen.port())
                .expect("resolved endpoints");
            let ip = r.destination.ip();
            let port = original.port;
            let local = r.listen.port();
            outgoing.push_str(&format!(
                "  ip daddr {ip} tcp dport {port} counter redirect to :{local}\n"
            ));
            guard.push_str(&format!("  ip daddr {ip} tcp dport {port} ct state != established counter reject with tcp reset\n"));
        }
    }
    format!(
        "table inet {} {{\n chain redirect_clients {{ type nat hook output priority -105; policy accept;\n{outgoing} }}\n chain protect_output {{ type filter hook output priority 5; policy accept;\n{guard} }}\n chain protect_input {{ type filter hook input priority 5; policy accept;\n{incoming} }}\n}}\n",
        plan.table()
    )
}
