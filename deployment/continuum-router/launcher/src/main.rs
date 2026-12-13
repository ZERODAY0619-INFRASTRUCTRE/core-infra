#![forbid(unsafe_code)]

mod metrics;

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::{fs::OpenOptionsExt, process::CommandExt};
use std::process::Command;

const ROUTER: &str = "/opt/aigo/continuum-router.bin";
const SOURCE: &str = "/var/lib/aigo/router_config.yaml";
const RUNTIME: &str = "/run/aigo/router.yaml";
const SECRET: &str = "/run/secrets/metrics-token";

fn main() -> io::Result<()> {
    let mut router = Command::new(ROUTER);
    let args: Vec<_> = env::args_os().skip(1).collect();
    // Only enrich the AI:GO server invocation. Preserve maintenance commands and CLI behavior.
    if args.len() == 2 && args[0] == "--config" && args[1] == SOURCE {
        let token = fs::read_to_string(SECRET)?;
        let token = metrics::validate_token(&token)?;
        let config = metrics::with_scrape_auth(fs::read_to_string(SOURCE)?)?;

        // AI:GO rewrites its file on startup. Publish a complete private copy on tmpfs.
        let temp = format!("{RUNTIME}.{}", std::process::id());
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(config.as_bytes())?;
        drop(file);
        fs::rename(temp, RUNTIME)?;
        router
            .args(["--config", RUNTIME])
            .env("ROUTER_SCRAPE_TOKEN", token);
    } else {
        router.args(args);
    }
    Err(router.exec())
}
