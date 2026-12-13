use crate::infrastructure::{
    certificates,
    firewall::{guard, namespace::rules},
    state,
};
use anyhow::Result;
use domains::{
    certificates::SERVER_NAME,
    routing::{Workload, wire},
};
use openssl::x509::X509;
use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt};

fn topology() -> serde_json::Value {
    serde_json::json!({"group":"demo","image_id":format!("sha256:{}","b".repeat(64)),
        "nodes":{"store":"demo/store","api":"demo/api","jobs":"demo/jobs"},
        "links":[{"name":"database","server":"store","clients":["api","jobs"],"network":"private","port":5432,"secure":20443}]})
}
#[test]
fn reject_ambiguous_plan_and_public_root() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("plan.json");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755))?;
    fs::write(&file, topology().to_string())?;
    assert!(read(dir.path()).is_err());
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    for (key, val) in [
        ("clients", serde_json::json!(["unknown"])),
        ("network", serde_json::json!("--bad")),
        ("name", serde_json::json!("../wrong")),
        ("secure", serde_json::json!(5432)),
        ("secure", serde_json::json!(0)),
    ] {
        let mut value = topology();
        value["links"][0][key] = val;
        fs::write(&file, value.to_string())?;
        assert!(read(dir.path()).is_err());
    }
    Ok(())
}
#[test]
fn keys_stay_with_one_workload_and_plaintext_is_denied() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    fs::write(dir.path().join("plan.json"), topology().to_string())?;
    let plan = read(dir.path())?;
    certificates::generate(dir.path(), &plan)?;
    assert!(certificates::generate(dir.path(), &plan).is_err());
    assert!(!dir.path().join("store/database.from.api.key").exists());
    assert!(!dir.path().join("api/database-receiver.key").exists());
    let cert = |s: &str| fs::read(dir.path().join(s)).unwrap();
    assert_ne!(
        cert("api/database.from.api.crt"),
        cert("jobs/database.from.jobs.crt")
    );
    assert_eq!(
        cert("store/database.from.api.crt"),
        cert("api/database.from.api.crt")
    );
    let leaf = X509::from_pem(&cert("store/database-receiver.crt"))?;
    assert_eq!(
        leaf.subject_alt_names().unwrap()[0].dnsname(),
        Some(SERVER_NAME)
    );
    let mut fleet = BTreeMap::new();
    for (i, n) in plan.nodes.keys().enumerate() {
        fleet.insert(
            n.clone(),
            Workload {
                id: n.clone(),
                pid: 3,
                addresses: BTreeMap::from([("private".into(), [192, 0, 2, i as u8 + 1].into())]),
                routes: vec![],
            },
        );
    }
    wire(&plan, &mut fleet, false)?;
    let changes = guard::additions(&plan, "cpm", "store", &fleet)?;
    assert_eq!(
        changes
            .lines()
            .filter(|r| r.contains("tcp dport 20443"))
            .count(),
        2
    );
    assert!(
        changes
            .lines()
            .all(|r| r.contains("ip saddr") && r.contains("ip daddr"))
    );
    let listing = r#"chain input {
        ct state established,related accept # handle 4
        tcp dport 20443 accept comment "service_mtls_demo" # handle 10
        tcp dport 20444 accept comment "service_mtls_other" # handle 15
    }"#;
    assert_eq!(
        guard::remove(&plan, "cpm", listing)?,
        "delete rule inet cpm input handle 10\n"
    );
    let api = &fleet["api"];
    assert!(api.routes[0].listen.ip().is_loopback());
    assert_eq!(api.routes[0].destination, fleet["store"].routes[0].listen);
    assert!(rules(&plan, api).contains("tcp dport 5432 counter redirect to :20443"));
    assert!(
        rules(&plan, &fleet["store"])
            .contains("tcp dport 5432 ct state != established counter reject")
    );
    assert!(!rules(&plan, api).contains("flush ruleset"));
    Ok(())
}

fn read(dir: &std::path::Path) -> Result<domains::access::Plan> {
    let _lock = state::lock(dir)?;
    state::read(dir)
}
