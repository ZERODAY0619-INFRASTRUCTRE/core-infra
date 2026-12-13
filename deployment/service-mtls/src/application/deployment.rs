//! Apply only the inventory whose listeners completed mutual authentication.
use crate::infrastructure::{
    docker,
    firewall::{
        bridge,
        namespace::{self, Change},
    },
    state, workers,
};
use anyhow::{Context, Result, bail, ensure};
use domains::{
    access::Plan,
    isolation::pending_connections,
    rollout::Deployment,
    routing::{self, Fleet},
};
use std::path::Path;

fn resolve(plan: &Plan, mode: Deployment) -> Result<Fleet> {
    let mut fleet = docker::inventory(plan, mode.allow_missing())?;
    routing::wire(plan, &mut fleet, mode.allow_missing())?;
    Ok(fleet)
}

fn prepare(dir: &Path, plan: &Plan, fleet: &Fleet) -> Result<()> {
    for (name, node) in fleet {
        namespace::update(plan, node, Change::Validate)
            .with_context(|| format!("rule check {name}"))?;
        namespace::extend_guard(plan, name, node, Some(fleet), true)
            .with_context(|| format!("guard check {name}"))?;
    }
    for (name, node) in fleet {
        workers::start(dir, plan, name, node).with_context(|| format!("start {name}"))?;
    }
    Ok(())
}

fn authenticate(plan: &Plan, fleet: &Fleet, mode: Deployment) -> Result<()> {
    for (name, node) in fleet {
        workers::verify(plan, name, node)?;
    }
    if mode.prepare_workers() {
        for (name, node) in fleet {
            namespace::extend_guard(plan, name, node, Some(fleet), false)
                .with_context(|| format!("guard {name}"))?;
        }
    }
    for name in fleet.keys() {
        workers::authenticate(plan, name)?;
    }
    let count = fleet
        .values()
        .flat_map(|n| &n.routes)
        .filter(|r| !r.server)
        .count();
    println!(
        "authenticated {count} paths across {} namespaces",
        fleet.len()
    );
    Ok(())
}
fn install(plan: &Plan, fleet: &Fleet, undo: bool) -> Result<()> {
    for (name, node) in fleet {
        if namespace::update(plan, node, Change::Install).is_err() {
            if undo {
                for target in fleet.values() {
                    namespace::update(plan, target, Change::Remove)?;
                }
            }
            bail!("failed to activate {name}");
        }
    }
    Ok(())
}
pub fn run(mode: Deployment, dir: &Path, plan: &Plan) -> Result<()> {
    workers::verify_image(plan)?;
    let fleet = resolve(plan, mode)?;
    let bridges = bridge::resolve(plan)?;
    bridge::apply(plan, Some(&bridges), true)?;
    if mode.prepare_workers() {
        prepare(dir, plan, &fleet)?;
    }
    authenticate(plan, &fleet, mode)?;
    if mode == Deployment::Stage {
        return Ok(());
    }
    let mut ready = true;
    for node in fleet.values() {
        ready &= namespace::rules_ready(plan, node)?;
    }
    let unchanged = state::matches(dir, &fleet)?;
    if mode == Deployment::Check {
        bridge::check(plan, &bridges)?;
        ensure!(ready, "missing namespace rules");
        ensure!(unchanged, "namespace inventory changed");
        return Ok(());
    }
    ensure!(
        fleet == resolve(plan, mode)?,
        "inventory changed while staging"
    );
    if mode == Deployment::Reconcile {
        for role in plan
            .one_off
            .keys()
            .filter(|role| !fleet.contains_key(*role))
        {
            workers::remove_worker(plan, role)?;
        }
    }
    if mode.preserve_routes(ready, unchanged) {
        if bridge::check(plan, &bridges).is_ok() {
            return Ok(());
        }
        return bridge::enforce(dir, plan, &bridges);
    }
    install(plan, &fleet, mode.undo_new_routes(ready))?;
    bridge::enforce(dir, plan, &bridges)?;
    for role in plan.one_off.keys() {
        for pending in pending_connections(plan, &fleet, role) {
            namespace::retry_pending(plan, &fleet[role], pending)?;
        }
    }
    state::save(dir, &fleet)?;
    println!("active");
    Ok(())
}
