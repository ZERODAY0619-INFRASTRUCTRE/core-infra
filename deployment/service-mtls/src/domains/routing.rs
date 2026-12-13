//! Resolve fixed peers without talking to Docker or opening sockets.
use crate::access::Plan;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{Ipv4Addr, SocketAddrV4},
};
#[derive(Deserialize, Serialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub listen: SocketAddrV4,
    pub destination: SocketAddrV4,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_source: Option<Ipv4Addr>,
    pub server: bool,
    pub identity: String,
    pub trust: Vec<String>,
}

impl Endpoint {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.listen.ip().is_loopback() != self.server,
            "invalid listener scope"
        );
        ensure!(
            !self.destination.ip().is_unspecified()
                && self.listen.port() != 0
                && self.destination.port() != 0,
            "invalid destination"
        );
        if let Some(source) = self.backend_source {
            ensure!(
                self.server
                    && source.is_private()
                    && source != *self.destination.ip()
                    && self.destination.ip() == self.listen.ip(),
                "invalid local backend source"
            );
        }
        ensure!(
            !self.trust.is_empty() && (self.server || self.trust.len() == 1),
            "missing or ambiguous peer"
        );
        Ok(())
    }
}

#[derive(Serialize, PartialEq, Clone)]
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
        let name = link.server_identity();
        let address = SocketAddrV4::new(ip, link.secure);
        let backend_source = link
            .backend_source_network
            .as_ref()
            .map(|net| {
                receiver
                    .addresses
                    .get(net)
                    .copied()
                    .context("missing local backend network")
            })
            .transpose()?;
        let endpoint = Endpoint {
            backend_source,
            listen: address,
            destination: SocketAddrV4::new(ip, link.port),
            server: true,
            identity: name.clone(),
            trust: link
                .clients
                .iter()
                .map(|s| link.client_identity(s))
                .collect(),
        };
        endpoint.validate()?;
        receiver.routes.push(endpoint);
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
                backend_source: None,
                server: false,
                identity: link.client_identity(client),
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
