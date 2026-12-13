use crate::{
    access::{Link, Plan},
    certificates::{KEY_EXCHANGE, Purpose},
    isolation::{PendingConnection, Permission, pending_connections, permissions},
    releases::Release,
    rollout::Deployment,
    routing::{Fleet, Workload, wire},
};
use std::collections::{BTreeMap, BTreeSet};

fn example() -> Plan {
    Plan {
        group: "test".into(),
        image_id: format!("sha256:{}", "a".repeat(64)),
        rootless: false,
        release: Release::RevisionOne,
        guards: BTreeMap::new(),
        optional: BTreeSet::new(),
        one_off: BTreeMap::new(),
        nodes: ["app", "jobs", "store"]
            .into_iter()
            .map(|name| (name.to_string(), format!("test/{name}")))
            .collect(),
        links: vec![Link {
            name: "database".into(),
            server: "store".into(),
            clients: vec!["app".into(), "jobs".into()],
            port: 5432,
            secure: 20443,
            network: "private".into(),
            backend_source_network: None,
            host_probe: None,
        }],
    }
}

fn owner(id: &str, index: u8) -> Workload {
    Workload {
        id: id.into(),
        pid: u32::from(index) + 100,
        addresses: BTreeMap::from([("private".into(), [192, 0, 2, index].into())]),
        routes: vec![],
    }
}

#[test]
fn trust_is_scoped_to_one_direction() {
    let plan = example();
    let certs: Vec<_> = plan.links[0].certificates().collect();
    assert_eq!(certs.len(), 3);
    assert_eq!(certs[0].purpose, Purpose::Server);
    assert_eq!(certs[0].trusted_by, ["app", "jobs"]);
    assert_eq!(certs[1].purpose, Purpose::Client);
    assert_eq!(certs[1].trusted_by, ["store"]);
    assert_ne!(certs[1].name, certs[2].name);
    assert_eq!(KEY_EXCHANGE, "X25519MLKEM768:secp521r1");
}

#[test]
fn absent_client_does_not_get_a_firewall_exception() {
    let mut plan = example();
    let mut fleet = Fleet::from([
        ("app".into(), owner("a", 1)),
        ("store".into(), owner("s", 2)),
    ]);
    assert!(wire(&plan, &mut fleet.clone(), false).is_err());
    plan.optional.insert("jobs".into());
    plan.validate().unwrap();
    wire(&plan, &mut fleet, false).unwrap();
    let rules = permissions(&plan, &fleet, "store");
    assert_eq!(rules.len(), 2);
    assert!(rules.contains(&Permission::Receive {
        source: [192, 0, 2, 1].into(),
        destination: [192, 0, 2, 2].into(),
        port: 20443
    }));
}

#[test]
fn repeated_destination_is_rejected_even_with_another_tls_port() {
    let mut plan = example();
    let mut second = example().links.remove(0);
    second.name = "different".into();
    second.secure += 1;
    plan.links.push(second);
    let mut fleet = Fleet::from([
        ("app".into(), owner("a", 1)),
        ("store".into(), owner("s", 2)),
        ("jobs".into(), owner("j", 3)),
    ]);
    assert!(wire(&plan, &mut fleet, false).is_err());
}

#[test]
fn only_first_activation_can_remove_new_filters() {
    use Deployment::*;
    assert!(Activate.undo_new_routes(false));
    for mode in [Stage, Check, Reconcile] {
        assert!(!mode.undo_new_routes(false));
    }
    assert!(!Activate.undo_new_routes(true));
    assert!(!Check.prepare_workers());
    assert!(Reconcile.preserve_routes(true, true));
    assert!(!Reconcile.preserve_routes(true, false));
    assert!(!Reconcile.preserve_routes(false, true));
}

#[test]
fn maintenance_identity_requires_the_declared_task() {
    let mut plan = example();
    let command = vec!["inspect".into(), "--revision".into()];
    plan.nodes.insert("jobs".into(), "test/app".into());
    plan.one_off.insert("jobs".into(), command.clone());
    assert!(plan.validate().is_err());
    plan.optional.insert("jobs".into());
    plan.validate().unwrap();
    assert!(plan.accepts_command("app", None));
    assert!(!plan.accepts_command("app", Some(&command)));
    assert!(!plan.accepts_command("jobs", None));
    assert!(!plan.accepts_command("jobs", Some(&command[..1])));
    assert!(plan.accepts_command("jobs", Some(&command)));
    plan.nodes.insert("jobs".into(), "name".into());
    assert!(plan.validate().is_err());
    plan.nodes.insert("jobs".into(), "test/app".into());
    plan.one_off.insert("jobs".into(), vec![]);
    assert!(plan.validate().is_err());
}

#[test]
fn retry_scope_is_the_exact_one_off_route() {
    let mut plan = example();
    plan.optional.insert("jobs".into());
    plan.one_off.insert("jobs".into(), vec!["inspect".into()]);
    let mut fleet = Fleet::from([
        ("app".into(), owner("a", 1)),
        ("store".into(), owner("s", 2)),
    ]);
    assert!(pending_connections(&plan, &fleet, "jobs").is_empty());
    fleet.insert("jobs".into(), owner("j", 3));
    assert!(pending_connections(&plan, &fleet, "app").is_empty());
    assert!(pending_connections(&plan, &fleet, "store").is_empty());
    assert_eq!(
        pending_connections(&plan, &fleet, "jobs"),
        [PendingConnection {
            source: [192, 0, 2, 3].into(),
            destination: [192, 0, 2, 2].into(),
            port: 5432,
        }]
    );
}

#[test]
fn receiver_can_only_bind_a_distinct_private_interface_it_owns() {
    let mut plan = example();
    plan.links[0].backend_source_network = Some("source".into());
    assert!(plan.validate().is_err());
    plan.release = Release::SourceBinding;
    plan.validate().unwrap();
    let mut fleet = Fleet::from([
        ("app".into(), owner("a", 1)),
        ("store".into(), owner("s", 2)),
        ("jobs".into(), owner("j", 3)),
    ]);
    assert!(wire(&plan, &mut fleet.clone(), false).is_err());
    let source = [10, 0, 0, 1].into();
    fleet
        .get_mut("store")
        .unwrap()
        .addresses
        .insert("source".into(), source);
    wire(&plan, &mut fleet, false).unwrap();
    let mut receiver = fleet["store"].routes[0].clone();
    assert_eq!(receiver.backend_source, Some(source));
    receiver.backend_source = Some(*receiver.listen.ip());
    assert!(receiver.validate().is_err());
    let mut client = fleet["app"].routes[0].clone();
    assert!(client.backend_source.is_none());
    client.backend_source = Some(source);
    assert!(client.validate().is_err());
}

#[test]
fn a_local_probe_must_never_open_a_second_application_port() {
    let mut plan = example();
    let probe = crate::access::HostProbe {
        gateway: [10, 0, 0, 1].into(),
        port: 20555,
    };
    let local = std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 5432);
    let remote = std::net::SocketAddrV4::new(std::net::Ipv4Addr::UNSPECIFIED, 5432);
    assert!(probe.verify(probe.gateway, &[local]).is_ok());
    assert!(probe.verify(probe.gateway, &[remote]).is_err());
    assert!(probe.verify(probe.gateway, &[local, remote]).is_err());
    assert!(probe.verify([10, 0, 0, 2].into(), &[local]).is_err());
    plan.links[0].host_probe = Some(probe);
    plan.validate().unwrap();
    plan.links[0].host_probe.as_mut().unwrap().port = 5432;
    assert!(plan.validate().is_err());
    plan.links[0].host_probe.as_mut().unwrap().port = 20443;
    assert!(plan.validate().is_err());
}
