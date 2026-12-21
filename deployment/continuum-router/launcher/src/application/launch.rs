//! Prepare one launch. Validate the complete policy before publishing anything.
use crate::infrastructure::{adaptive, files, router};
use routing_policy::{access, metrics};
use std::io::{self, Error, ErrorKind};
use std::path::Path;

fn policy_error(_: access::PolicyError) -> Error {
    Error::new(ErrorKind::InvalidData, "invalid scoped key or model policy")
}

pub(crate) fn load_access(process: &mut router::Launch, dir: &Path) -> io::Result<()> {
    let policy = files::read_private(&dir.join("grants"))?;
    let grants = access::grants(&policy).map_err(policy_error)?;
    let contents = grants
        .iter()
        .map(|grant| files::read_private(&dir.join(format!("{}.key", grant.name()))))
        .collect::<io::Result<Vec<_>>>()?;
    let credentials = access::credentials(&contents).map_err(policy_error)?;
    process.restrict(&grants, &credentials)
}

pub fn serve() -> io::Result<()> {
    let enabled = router::scoped_mode()?;
    let input = files::read_private(Path::new(files::METRICS))?;
    let token = metrics::token(&input)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "invalid scrape token"))?;
    let source = files::read_source()?;
    let mut metrics_port = 9090;
    let mut valkey_url = None;
    let config = match std::env::var("TOMORI_ADAPTIVE") {
        Err(std::env::VarError::NotPresent) => source,
        Ok(value) if value == "1" => {
            let settings = routing_policy::settings::parse(&std::fs::read_to_string(
                routing_policy::settings::PATH,
            )?)?;
            metrics_port = settings.server.metrics;
            if let Some(cache) = &settings.response_cache
                && let routing_policy::settings::CacheBackend::Redis(valkey) = &cache.backend
            {
                let raw = files::read_private(Path::new(files::VALKEY_PASSWORD))?;
                let secret = routing_policy::settings::valkey_secret(&raw)
                    .ok_or_else(|| Error::new(ErrorKind::InvalidData, "invalid valkey password"))?;
                let scheme = if valkey.tls { "rediss" } else { "redis" };
                valkey_url = Some(format!("{scheme}://:{secret}@localhost:{}", valkey.port));
            }
            adaptive::apply(&source, &settings)?
        }
        _ => return Err(Error::new(ErrorKind::InvalidInput, "invalid adaptive mode")),
    };
    let mut process = router::Launch::new(config, token)?;
    process.metrics_port(metrics_port);
    if let Some(url) = valkey_url.as_deref() {
        process.valkey_url(url);
    }
    if enabled {
        load_access(&mut process, Path::new(files::SCOPED))?;
    }
    files::publish(process.config())?;
    process.exec()
}
