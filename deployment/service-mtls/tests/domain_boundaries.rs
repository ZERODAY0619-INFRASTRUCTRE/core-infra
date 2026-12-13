//! Domain rules must compile independently of the host controller and proxy.
use std::{fs, path::Path};

#[test]
fn domain_has_no_runtime_dependencies() {
    let manifest = Path::new("src/domains/Cargo.toml");
    assert!(
        manifest.is_file(),
        "expected a separate domain crate in src/domains"
    );
    let source = fs::read_to_string(manifest).unwrap();
    let mut dependencies = false;
    for line in source.lines().map(str::trim) {
        if line.starts_with('[') {
            dependencies = line.ends_with("dependencies]");
        } else if dependencies && let Some((name, _)) = line.split_once('=') {
            assert!(
                matches!(name.trim(), "anyhow" | "serde"),
                "put the runtime binding for {name} in infrastructure"
            );
        }
    }
}

#[test]
fn domain_does_not_operate_on_the_host() {
    fn visit(dir: &Path) {
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            if path.is_dir() {
                visit(&path);
                continue;
            }
            if path.extension().is_none_or(|s| s != "rs") {
                continue;
            }
            let code = fs::read_to_string(&path).unwrap();
            for forbidden in [
                "std::fs",
                "std::process",
                "fs::",
                "process::",
                "std::env",
                "env::",
                "std::os::",
                "TcpStream",
                "TcpListener",
                "Command::new",
            ] {
                assert!(
                    !code.contains(forbidden),
                    "{} uses host operation {forbidden}",
                    path.display()
                );
            }
        }
    }
    assert!(Path::new("src/domains").is_dir(), "domain modules missing");
    visit(Path::new("src/domains"));
}
