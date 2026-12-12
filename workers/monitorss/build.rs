use std::env;

fn setting(name: &str, default: &str, extra: &str) -> String {
    println!("cargo:rerun-if-env-changed={name}");
    let text = match env::var(name) {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => default.to_owned(),
        Err(_) => panic!("Invalid encoding for {name}"),
    };
    assert!(
        (1..=128).contains(&text.len())
            && !matches!(text.as_str(), "." | "..")
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c) || extra.contains(c)),
        "Invalid {name}"
    );
    text
}

fn main() {
    let realm = setting("PORTAL_REALM", "services", "");
    assert!(
        !realm.eq_ignore_ascii_case("master"),
        "Expected a service realm"
    );
    let marker = setting("MONITORSS_GATE_VERSION", "keycloak-v1", "");
    let editor = setting("MONITORSS_EDITOR_GROUP", "role:feeds:edit", ":");
    println!("cargo:rustc-env=PORTAL_REALM={realm}");
    println!("cargo:rustc-env=MONITORSS_GATE_VERSION={marker}");
    println!("cargo:rustc-env=MONITORSS_EDITOR_GROUP={editor}");
}
