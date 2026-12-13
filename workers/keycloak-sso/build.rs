use std::{env, fs, path::PathBuf};

fn setting(name: &str, default: &str) -> String {
    println!("cargo:rerun-if-env-changed={name}");
    match env::var(name) {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => default.into(),
        Err(_) => panic!("Invalid encoding for {name}"),
    }
}

fn identifier(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && !matches!(text, "." | "..")
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn valid_path(path: &str) -> bool {
    path.len() <= 512
        && path
            .strip_prefix('/')
            .is_some_and(|p| p.split('/').all(identifier))
}

fn main() {
    let realm = setting("PORTAL_REALM", "services");
    let client = setting("PORTAL_CLIENT_ID", "portal");
    let label = setting("PORTAL_SITE_LABEL", "TOMORI Infrastructure services");
    let check = setting("PORTAL_FEED_CHECK_PATH", "");
    let editor = setting("PORTAL_FEED_EDITOR_PATH", "");

    // These public values are inserted into HTML, JavaScript and URL paths.
    assert!(
        identifier(&realm) && !realm.eq_ignore_ascii_case("master"),
        "Invalid service realm"
    );
    assert!(identifier(&client), "Invalid portal client ID");
    assert!(
        !label.trim().is_empty()
            && label.len() <= 253
            && label
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_')),
        "Invalid site label"
    );
    assert!(
        (check.is_empty() && editor.is_empty()) || (valid_path(&check) && valid_path(&editor)),
        "Set both MonitoRSS paths or leave both unset"
    );

    println!("cargo:rustc-env=PORTAL_REALM={realm}");
    println!("cargo:rerun-if-changed=portal/index.html");
    println!("cargo:rerun-if-changed=portal/portal.js");
    println!("cargo:rerun-if-changed=portal/directory.js");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let index = fs::read_to_string("portal/index.html")
        .unwrap()
        .replace("__SITE_LABEL__", &label);
    let script = fs::read_to_string("portal/portal.js")
        .unwrap()
        .replace("__SERVICE_REALM__", &realm)
        .replace("__PORTAL_CLIENT__", &client);
    let directory = fs::read_to_string("portal/directory.js")
        .unwrap()
        .replace("__FEED_CHECK__", &check)
        .replace("__FEED_EDITOR__", &editor);
    fs::write(output.join("index.html"), index).unwrap();
    fs::write(output.join("directory.js"), directory).unwrap();
    fs::write(output.join("portal.js"), script).unwrap();
}
