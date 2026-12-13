#![forbid(unsafe_code)]
//! Decisions made from a deployment plan and a snapshot of its workloads.
pub mod access;
pub mod certificates;
pub mod isolation;
pub mod releases;
pub mod rollout;
pub mod routing;
#[cfg(test)]
mod tests;
