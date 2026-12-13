//! Define where a local application connection ends and where mutual TLS is required.
use crate::{
    access::{HostProbe, Plan},
    routing::{Fleet, Workload},
};
use std::net::Ipv4Addr;

#[derive(Debug, PartialEq, Eq)]
pub enum Protection {
    RequireTunnel {
        port: u16,
        host_probe: Option<HostProbe>,
    },
    SendToProxy {
        destination: Ipv4Addr,
        port: u16,
        local_port: u16,
    },
}

pub fn protections<'a>(
    plan: &'a Plan,
    workload: &'a Workload,
) -> impl Iterator<Item = Protection> + 'a {
    workload.routes.iter().map(|route| {
        if route.server {
            return Protection::RequireTunnel {
                port: route.destination.port(),
                host_probe: plan
                    .links
                    .iter()
                    .find(|link| link.secure == route.listen.port())
                    .and_then(|link| link.host_probe),
            };
        }
        let local_port = route.listen.port();
        let link = plan
            .links
            .iter()
            .find(|link| link.secure == local_port)
            .expect("resolved endpoints");
        Protection::SendToProxy {
            destination: *route.destination.ip(),
            port: link.port,
            local_port,
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Permission {
    LocalBackend {
        address: Ipv4Addr,
        port: u16,
    },
    LocalProxy {
        port: u16,
    },
    Receive {
        source: Ipv4Addr,
        destination: Ipv4Addr,
        port: u16,
    },
    Send {
        source: Ipv4Addr,
        destination: Ipv4Addr,
        port: u16,
    },
}
pub fn permissions(plan: &Plan, fleet: &Fleet, owner: &str) -> Vec<Permission> {
    let mut allowed = Vec::new();
    for link in &plan.links {
        let Some(server) = fleet.get(&link.server) else {
            continue;
        };
        let destination = server.addresses[&link.network];
        let port = link.secure;
        if owner == link.server {
            allowed.push(Permission::LocalBackend {
                address: destination,
                port: link.port,
            });
            for client in &link.clients {
                if let Some(node) = fleet.get(client) {
                    allowed.push(Permission::Receive {
                        source: node.addresses[&link.network],
                        destination,
                        port,
                    });
                }
            }
        } else if link.clients.iter().any(|client| client == owner) {
            let source = fleet[owner].addresses[&link.network];
            allowed.push(Permission::Send {
                source,
                destination,
                port,
            });
            allowed.push(Permission::LocalProxy { port });
        }
    }
    allowed
}

#[derive(Debug, PartialEq, Eq)]
pub struct PendingConnection {
    pub source: Ipv4Addr,
    pub destination: Ipv4Addr,
    pub port: u16,
}

// A short-lived client can start its first connection before its proxy joins the namespace.
pub fn pending_connections(plan: &Plan, fleet: &Fleet, role: &str) -> Vec<PendingConnection> {
    if !plan.one_off.contains_key(role) {
        return vec![];
    }
    let Some(client) = fleet.get(role) else {
        return vec![];
    };
    plan.links
        .iter()
        .filter(|link| link.clients.iter().any(|c| c == role))
        .filter_map(|link| {
            Some(PendingConnection {
                source: *client.addresses.get(&link.network)?,
                destination: *fleet.get(&link.server)?.addresses.get(&link.network)?,
                port: link.port,
            })
        })
        .collect()
}
