//! Restore every namespace before stopping any worker.
use crate::infrastructure::{
    docker,
    firewall::{
        bridge,
        namespace::{self, Change},
    },
    workers,
};
use anyhow::{Result, ensure};
use domains::access::Plan;

pub fn restore(plan: &Plan) -> Result<()> {
    bridge::apply(plan, None, false)?;
    let mut failed = false;
    for name in plan.nodes.keys() {
        let result = match docker::lookup(plan, name) {
            Ok(Some(node)) => namespace::update(plan, &node, Change::Remove)
                .and_then(|_| namespace::extend_guard(plan, name, &node, None, false)),
            Ok(None) if plan.optional.contains(name) => continue,
            Ok(None) => Err(anyhow::anyhow!("missing service")),
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => println!("restored {name}"),
            Err(_) => {
                failed = true;
                eprintln!("could not restore {name}")
            }
        }
    }
    ensure!(
        !failed,
        "restore every namespace before removing any workers"
    );
    for name in plan.nodes.keys() {
        workers::remove_worker(plan, name)?;
    }
    Ok(())
}
