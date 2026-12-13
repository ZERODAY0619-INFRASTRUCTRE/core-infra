//! Run from the repository root with a disposable directory as the only argument.
#![forbid(unsafe_code)]
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::Command;

fn check(command: &mut Command, label: &str) {
    let output = command.output().expect("validation tool is unavailable");
    assert!(
        output.status.success(),
        "{label}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    println!("ok {label}");
}

fn settings(example: &str, work: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(example)
        .unwrap()
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| {
            let (name, default) = line.split_once('=').expect("invalid setting");
            let number = match name {
                "SSO_DB_SUBNET" => 2,
                _ => 1,
            };
            let data = if !default.is_empty() {
                default.to_string()
            } else if name.ends_with("_SUBNET") {
                format!("192.0.{number}.0/24")
            } else if name.ends_with("_PORT") {
                "15443".into()
            } else if name.ends_with("_GID") {
                "101".into()
            } else if name.ends_with("_BIND")
                || name.ends_with("_ADDRESS")
                || name.ends_with("_GATEWAY")
                || name.ends_with("_PEER")
            {
                "127.0.0.1".into()
            } else if name.ends_with("_DIR")
                || name.ends_with("_FILE")
                || matches!(name, "STATIC_ROOT" | "RELAY_CA_BUNDLE")
            {
                work.display().to_string()
            } else if name.starts_with("COLLECTOR_") {
                "collector.example.invalid:8080".into()
            } else {
                "example.invalid".into()
            };
            (name.to_owned(), data)
        })
        .collect()
}

fn check_origin_authority() {
    let edge = fs::read_to_string("deployment/caddy/monitorss/edge.Caddyfile").unwrap();
    let origin = fs::read_to_string("deployment/caddy/monitorss/origin.Caddyfile").unwrap();
    let transport = edge
        .split_once("(origin) {")
        .unwrap()
        .1
        .split_once("\n}")
        .unwrap()
        .0;
    assert!(transport.contains("header_up Host {$ORIGIN_TLS_NAME}"));
    assert!(transport.contains("tls_server_name {$ORIGIN_TLS_NAME}"));
    assert!(origin.contains("header_up Host {$FEED_HOST}"));
    assert!(origin.contains("mode require_and_verify"));
    assert!(!origin.contains("insecure_off"));
}

fn check_grafana_sources() {
    for (name, uid) in [
        ("prometheus", "prometheus"),
        ("korail", "korail-prometheus"),
    ] {
        let path = format!("deployment/vps/grafana/datasources/{name}.yml");
        let file = fs::read_to_string(&path).expect("missing Grafana data source");
        let values = |key: &str| {
            file.lines()
                .filter_map(|line| line.trim().strip_prefix(key))
                .map(str::trim)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            values("uid:"),
            [uid],
            "{path} must preserve its dashboard UID"
        );
        // Docker keeps the Compose alias stable across versioned container releases.
        assert_eq!(
            values("url:"),
            ["http://prometheus:9090"],
            "{path} must use the Compose service name"
        );
    }
}

fn main() {
    check_grafana_sources();
    check_origin_authority();
    let path = env::args()
        .nth(1)
        .expect("new private test directory required");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .expect("choose an unused directory");
    let work = Path::new(&path).canonicalize().unwrap();
    let cert = work.join("cert.pem");
    let key = work.join("key.pem");
    check(
        Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-nodes",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:P-384",
                "-days",
                "1",
                "-subj",
                "/CN=example.invalid",
                "-addext",
                "subjectAltName=DNS:example.invalid,IP:127.0.0.1",
                "-out",
            ])
            .arg(&cert)
            .arg("-keyout")
            .arg(&key),
        "test certificate",
    );

    for (group, configs) in [
        ("identity", &["identity/Caddyfile"][..]),
        ("edge", &["monitorss/edge.Caddyfile"]),
        ("origin", &["monitorss/origin.Caddyfile"]),
        (
            "observability",
            &[
                "observability/source.Caddyfile",
                "observability/telemetry.Caddyfile",
            ],
        ),
        ("rail-metrics", &["observability/rail-metrics.Caddyfile"]),
        ("keycloak", &[]),
        ("mail-relay", &[]),
    ] {
        let (file, example) = match group {
            "keycloak" => (
                "deployment/keycloak/compose.yaml".into(),
                "deployment/keycloak/.env.example".into(),
            ),
            "mail-relay" => (
                "deployment/keycloak/mail-relay/compose.yaml".into(),
                "deployment/keycloak/mail-relay/.env.example".into(),
            ),
            _ => (
                format!("deployment/caddy/compose.{group}.yaml"),
                format!("deployment/caddy/{group}.env.example"),
            ),
        };
        let mut vars = settings(&example, &work);
        let mut compose = Command::new("docker");
        compose
            .env_clear()
            .env("PATH", env::var_os("PATH").unwrap())
            .env("HOME", &work)
            .args(["compose", "--env-file", "/dev/null", "-f", &file]);
        if group == "keycloak" {
            compose.args(["-f", "deployment/keycloak/compose.names.yaml"]);
        }
        check(compose.envs(&vars).args(["config", "--quiet"]), group);

        // The receiver sets these paths inside the container, outside the operator's env file.
        if group == "rail-metrics" {
            for name in ["RAIL_SERVER_CERT", "RAIL_SERVER_KEY", "RAIL_CLIENT_CA"] {
                vars.insert(name.into(), String::new());
            }
        }
        for (name, value) in &mut vars {
            if name.ends_with("_CERT") || name.ends_with("_CA") {
                *value = cert.display().to_string();
            } else if name.ends_with("_KEY") {
                *value = key.display().to_string();
            }
        }
        for config in configs {
            check(
                Command::new("caddy")
                    .env_clear()
                    .env("PATH", env::var_os("PATH").unwrap())
                    .env("HOME", &work)
                    .envs(&vars)
                    .args(["validate", "--adapter", "caddyfile", "--config"])
                    .arg(Path::new("deployment/caddy").join(config)),
                config,
            );
        }
    }
}
