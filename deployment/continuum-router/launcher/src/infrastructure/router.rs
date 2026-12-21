//! Adapt the version-pinned AI:GO document and exec the bundled router.
use super::files;
use routing_policy::access::{Credential, Grant, Models};
use std::env;
use std::ffi::OsString;
use std::io::{self, Error, ErrorKind};
use std::os::unix::process::CommandExt;
use std::process::Command;

const ROUTER: &str = "/opt/aigo/continuum-router.bin";
const KEYS: &str =
    "api_keys:\n  mode: blocking\n  api_keys_file: /var/lib/aigo/router-api-keys.yaml\n";
const SCRAPE: &str = r#"
metrics:
  enabled: true
  port: 9090
  path: /metrics
  auth:
    method: bearer
    bearer_token: "${ROUTER_SCRAPE_TOKEN}"
"#;

pub fn scoped_mode() -> io::Result<bool> {
    match env::var("TOMORI_SCOPED_KEYS") {
        Err(env::VarError::NotPresent) => Ok(false),
        Ok(mode) if mode == "1" => Ok(true),
        _ => Err(Error::new(
            ErrorKind::InvalidInput,
            "invalid scoped key mode",
        )),
    }
}

pub fn passthrough(args: &[OsString]) -> io::Result<()> {
    Err(Command::new(ROUTER).args(args).exec())
}

pub struct Launch {
    command: Command,
    config: String,
}

impl Launch {
    pub fn new(mut config: String, token: &str) -> io::Result<Self> {
        if !config.lines().any(|line| line.starts_with("server:"))
            || config
                .lines()
                .any(|line| line.starts_with("metrics:") || line.trim() == "...")
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "unexpected AI:GO config layout",
            ));
        }
        config.push_str(SCRAPE);
        let mut command = Command::new(ROUTER);
        command
            .args(["--config", files::RUNTIME])
            .env("ROUTER_SCRAPE_TOKEN", token);
        Ok(Self { command, config })
    }

    pub fn metrics_port(&mut self, port: u16) {
        if let Some(base) = self.config.strip_suffix(SCRAPE) {
            self.config = format!(
                "{}{}",
                base,
                SCRAPE.replace("port: 9090", &format!("port: {port}"))
            );
        }
    }

    pub fn valkey_url(&mut self, url: &str) {
        self.command.env("VALKEY_URL", url);
    }

    pub fn restrict(
        &mut self,
        grants: &[Grant<'_>],
        credentials: &[Credential<'_>],
    ) -> io::Result<()> {
        // Do not guess where to insert grants if the upstream layout changes.
        if grants.len() != credentials.len()
            || self.config.matches(KEYS).count() != 1
            || self
                .config
                .lines()
                .filter(|s| s.trim_start().starts_with("api_keys:"))
                .count()
                != 1
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "unexpected AI:GO key configuration",
            ));
        }
        let mut entries = String::new();
        for (grant, credential) in grants.iter().zip(credentials) {
            let name = grant.name();
            let id = credential.id();
            let backend = grant.backend();
            let variable = format!("TOMORI_INFERENCE_{name}");
            self.command.env(&variable, credential.token());
            // Only validated references enter the YAML; each key has exactly one backend.
            entries.push_str(&format!(
                r#"    - key: "${{{variable}}}"
      id: "{id}"
      user_id: "{id}"
      organization_id: "scoped"
      name: "{name}"
      enabled: true
      scopes: [read, write]
      allowed_backends: ["{backend}"]
"#
            ));
            if let Models::Only(models) = grant.models() {
                entries.push_str("      allowed_models:\n");
                for model in models {
                    entries.push_str(&format!("        - \"{model}\"\n"));
                }
            }
        }
        if !entries.is_empty() {
            self.config = self
                .config
                .replacen(KEYS, &format!("{KEYS}  api_keys:\n{entries}"), 1);
        }
        Ok(())
    }

    pub fn config(&self) -> &str {
        &self.config
    }

    pub fn exec(mut self) -> io::Result<()> {
        Err(self.command.exec())
    }
}
