//! Validate namespace membership and the permitted direction of each connection.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddrV4};

use crate::releases::Release;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub group: String,
    #[serde(default)]
    pub release: Release,
    pub image_id: String,
    #[serde(default)]
    pub rootless: bool,
    #[serde(default)]
    pub optional: BTreeSet<String>,
    #[serde(default)]
    pub one_off: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub guards: BTreeMap<String, String>,
    pub nodes: BTreeMap<String, String>,
    pub links: Vec<Link>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostProbe {
    pub gateway: Ipv4Addr,
    pub port: u16,
}

impl HostProbe {
    pub fn verify(self, gateway: Ipv4Addr, bindings: &[SocketAddrV4]) -> Result<()> {
        ensure!(
            self.gateway == gateway
                && bindings.len() == 1
                && bindings[0].ip() == &Ipv4Addr::LOCALHOST,
            "the host probe requires a single loopback publication and the configured bridge gateway"
        );
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub name: String,
    pub clients: Vec<String>,
    pub server: String,
    pub network: String,
    #[serde(default)]
    pub backend_source_network: Option<String>,
    #[serde(default)]
    pub host_probe: Option<HostProbe>,
    pub port: u16,
    pub secure: u16,
}

fn valid_bridge(network: &str) -> bool {
    !network.is_empty()
        && !network.starts_with('-')
        && network
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 38
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

impl Plan {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            valid(&self.group) && !self.links.is_empty() && !self.nodes.is_empty(),
            "invalid group"
        );
        ensure!(
            self.image_id
                .strip_prefix("sha256:")
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())),
            "pin the image ID"
        );
        self.validate_nodes()?;
        self.validate_links()
    }
    fn validate_nodes(&self) -> Result<()> {
        ensure!(
            self.optional.iter().all(|k| self.nodes.contains_key(k)),
            "unknown optional client"
        );
        for (role, command) in &self.one_off {
            ensure!(
                self.optional.contains(role)
                    && self.nodes[role]
                        .split_once('/')
                        .is_some_and(|(project, service)| {
                            !project.is_empty() && !service.is_empty() && !service.contains('/')
                        })
                    && command
                        .first()
                        .is_some_and(|executable| !executable.is_empty()),
                "a one-off client needs an optional Compose role and an exact command"
            );
        }
        ensure!(
            self.guards.iter().all(
                |(n, t)| self.nodes.contains_key(n) && matches!(t.as_str(), "netguard" | "cpm")
            ),
            "unknown namespace guard"
        );
        for (name, target) in &self.nodes {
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
        Ok(())
    }
    fn validate_peers(&self, link: &Link) -> Result<()> {
        ensure!(
            self.nodes.contains_key(&link.server)
                && !self.optional.contains(&link.server)
                && !link.clients.is_empty(),
            "missing server or clients"
        );
        let mut clients = BTreeSet::new();
        for client in &link.clients {
            ensure!(
                link.name.len() + client.len() <= 58
                    && self.nodes.contains_key(client)
                    && client != &link.server
                    && clients.insert(client),
                "unknown or repeated peer"
            );
        }
        Ok(())
    }
    fn validate_links(&self) -> Result<()> {
        let mut names = BTreeSet::new();
        let mut ports = BTreeSet::new();
        for link in &self.links {
            ensure!(valid_bridge(&link.network), "invalid bridge name");
            if let Some(source) = &link.backend_source_network {
                ensure!(
                    matches!(self.release, Release::SourceBinding)
                        && valid_bridge(source)
                        && *source != link.network,
                    "the backend source requires a separate network and a compatible proxy"
                );
            }
            ensure!(
                valid(&link.name) && names.insert(&link.name),
                "duplicate or invalid link"
            );
            ensure!(
                (1024..32768).contains(&link.secure) && link.port > 0 && ports.insert(link.secure),
                "duplicate or invalid TLS port"
            );
            if let Some(probe) = link.host_probe {
                ensure!(
                    probe.gateway.is_private()
                        && (1024..32768).contains(&probe.port)
                        && ports.insert(probe.port),
                    "invalid probe gateway or overlapping port"
                );
            }
            self.validate_peers(link)?;
        }
        ensure!(
            self.links.iter().all(|link| !ports.contains(&link.port)),
            "overlapping application and TLS ports"
        );
        Ok(())
    }

    // A maintenance command may share a service name but must never inherit its regular identity.
    pub fn accepts_command(&self, role: &str, one_off_command: Option<&[String]>) -> bool {
        self.one_off.get(role).map(Vec::as_slice) == one_off_command
    }

    pub fn table(&self) -> String {
        format!("service_mtls_{}", self.group.replace('-', "_"))
    }
}
