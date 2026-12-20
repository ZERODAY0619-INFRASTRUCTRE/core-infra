use crate::application::launch::load_access;
use crate::infrastructure::router::Launch;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::sync::atomic::{AtomicUsize, Ordering};

const CONFIG: &str = "server:\n  workers: 1\napi_keys:\n  mode: blocking\n  api_keys_file: /var/lib/aigo/router-api-keys.yaml\n";
struct Fixture(std::path::PathBuf);

impl Fixture {
    fn new() -> Self {
        static INDEX: AtomicUsize = AtomicUsize::new(0);
        let index = INDEX.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("scoped-{}-{index}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: &str, value: &str) {
        let mut file = fs::OpenOptions::new()
            .mode(0o400)
            .write(true)
            .create_new(true)
            .open(self.0.join(name))
            .unwrap();
        file.write_all(value.as_bytes()).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn key(byte: &str) -> String {
    format!("ck_{}\nsk-{}\n", byte.repeat(12), byte.repeat(32))
}

#[test]
fn preserves_existing_keys_and_metrics_without_printing_credentials() {
    let f = Fixture::new();
    f.write("grants", "A local *\nB cloud test/model-1 sample.v2\n");
    f.write("A.key", &key("aa"));
    f.write("B.key", &key("bb"));
    let mut process = Launch::new(CONFIG.to_owned(), "private-metrics").unwrap();
    assert!(process.config().starts_with(CONFIG));
    load_access(&mut process, &f.0).unwrap();
    let c = process.config();
    assert!(c.starts_with(CONFIG));
    assert!(c.contains("allowed_backends: [\"local\"]"));
    assert!(c.contains("allowed_backends: [\"cloud\"]"));
    assert_eq!(c.matches("allowed_models:").count(), 1);
    assert!(c.contains("        - \"test/model-1\"\n        - \"sample.v2\""));
    assert!(c.contains("${TOMORI_INFERENCE_A}"));
    assert!(c.contains("${ROUTER_SCRAPE_TOKEN}"));
    assert!(c.contains("method: bearer"));
    assert!(!c.contains("sk-") && !c.contains("private-metrics"));
    assert!(load_access(&mut process, &f.0).is_err());
}

#[test]
fn rejects_drifted_or_insecure_layout() {
    let f = Fixture::new();
    f.write("grants", "A local *");
    f.write("A.key", &key("ac"));
    for config in [
        CONFIG.replace("blocking", "permissive"),
        CONFIG.repeat(2),
        CONFIG.replace("api_keys_file", "missing"),
    ] {
        let mut process = Launch::new(config, "metrics").unwrap();
        assert!(load_access(&mut process, &f.0).is_err());
    }
    for config in ["", "server: {}\nmetrics: {}", "server: {}\n..."] {
        assert!(Launch::new(config.to_owned(), "metrics").is_err());
    }
}

#[test]
fn missing_or_public_credentials_abort_before_publication() {
    let f = Fixture::new();
    f.write("grants", "A x *");
    let mut process = Launch::new(CONFIG.to_owned(), "metrics").unwrap();
    assert!(load_access(&mut process, &f.0).is_err());
    f.write("A.key", &key("ab"));
    fs::set_permissions(f.0.join("A.key"), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(load_access(&mut process, &f.0).is_err());
    assert!(!process.config().contains("TOMORI_INFERENCE"));
}
