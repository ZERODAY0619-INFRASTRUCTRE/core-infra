#![forbid(unsafe_code)]
mod application;
mod domains;
mod infrastructure;

use routing_policy::settings;
use std::{env, fs, io, thread};
use tokio::runtime::Builder;

fn main() -> io::Result<()> {
    let path = env::var_os("ADAPTIVE_CONFIG").unwrap_or_else(|| settings::PATH.into());
    let config = settings::parse(&fs::read_to_string(path)?)?;
    let workers = config
        .server
        .workers
        .unwrap_or_else(|| thread::available_parallelism().map_or(1, |n| n.get().min(8)));
    Builder::new_multi_thread()
        .enable_all()
        .worker_threads(workers)
        .build()?
        .block_on(application::routes::serve(config))
}

#[cfg(test)]
fn test_policy() -> routing_policy::settings::Policy {
    routing_policy::settings::parse(include_str!("../../adaptive.conf.example"))
        .unwrap()
        .server
        .policy
}
