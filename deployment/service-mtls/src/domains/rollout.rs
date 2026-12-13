//! A check must never change routes. A reconciliation must keep existing protection on failure.
use anyhow::{Result, bail};
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Issue,
    RestoreGuard,
    Rollback,
    Deploy(Deployment),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deployment {
    Stage,
    Activate,
    Check,
    Reconcile,
}

impl FromStr for Operation {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self> {
        Ok(match value {
            "issue" => Self::Issue,
            "guard" => Self::RestoreGuard,
            "rollback" => Self::Rollback,
            "stage" => Self::Deploy(Deployment::Stage),
            "activate" => Self::Deploy(Deployment::Activate),
            "check" => Self::Deploy(Deployment::Check),
            "reconcile" => Self::Deploy(Deployment::Reconcile),
            _ => bail!("unknown operation"),
        })
    }
}
impl Deployment {
    pub fn allow_missing(self) -> bool {
        self == Self::Reconcile
    }
    pub fn prepare_workers(self) -> bool {
        self != Self::Check
    }
    pub fn preserve_routes(self, rules_ready: bool, inventory_matches: bool) -> bool {
        self == Self::Reconcile && rules_ready && inventory_matches
    }
    pub fn undo_new_routes(self, already_active: bool) -> bool {
        self == Self::Activate && !already_active
    }
}
