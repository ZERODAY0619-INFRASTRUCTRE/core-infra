//! Adapt only the pinned AI:GO serializer layout. Never rewrite arbitrary URLs.
use std::io;

pub fn apply(config: &str, settings: &routing_policy::settings::Settings) -> io::Result<String> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected adaptive router configuration",
        )
    };
    let mut output = String::new();
    let mut section = "";
    let mut has_url = false;
    let mut name = "";
    let mut used = std::collections::BTreeSet::new();
    let guard = settings.server.guard;
    let mut backends = 0;
    let mut intervals = 0;
    for line in config.lines() {
        if !line.starts_with([' ', '-']) && !line.is_empty() {
            section = line;
        }
        match (section, line) {
            ("backends:", s) if s.starts_with("- name: ") => {
                if backends > 0 && !has_url {
                    return Err(invalid());
                }
                name = s.strip_prefix("- name: ").ok_or_else(invalid)?;
                if !used.insert(name) {
                    return Err(invalid());
                }
                backends += 1;
                has_url = false;
            }
            ("backends:", s) if s.starts_with("  url: ") => {
                if has_url || backends == 0 {
                    return Err(invalid());
                }
                let route = settings
                    .routes
                    .iter()
                    .find(|r| r.name == name)
                    .ok_or_else(invalid)?;
                if s != format!("  url: http://127.0.0.1:{}/v1", route.target) {
                    return Err(invalid());
                }
                has_url = true;
                output.push_str(&format!("  url: http://127.0.0.1:{}/v1", route.listener));
                output.push('\n');
                continue;
            }
            ("timeouts:", "timeouts:") => {
                output.push_str(&format!(
                    "timeouts:\n  limits:\n    max_chunk_interval: {guard}s\n"
                ));
                continue;
            }
            ("timeouts:", "  limits:" | "    model_overrides:") => return Err(invalid()),
            ("timeouts:", value) if value.starts_with("      chunk_interval: ") => {
                let original = value
                    .trim()
                    .strip_prefix("chunk_interval: ")
                    .and_then(|s| s.strip_suffix('s'))
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or_else(invalid)?;
                if original == 0 || original > guard {
                    return Err(invalid());
                }
                // Allow one scheduling interval beyond the adapter's longest idle budget.
                intervals += 1;
                output.push_str(&format!("      chunk_interval: {guard}s\n"));
                continue;
            }
            _ => {}
        }
        output.push_str(line);
        output.push('\n');
    }
    if used.len() != settings.routes.len()
        || !has_url
        || intervals != 1
        || config.matches("\ntimeouts:\n").count() != 1
    {
        return Err(invalid());
    }
    Ok(output)
}

#[test]
fn routes_are_fixed_and_unknown_layouts_fail_closed() {
    let source = "server:\nbackends:\n- name: tailnet-example\n  url: http://127.0.0.1:39081/v1\n- name: baze-example\n  url: http://127.0.0.1:39086/v1\ntimeouts:\n  request:\n    streaming:\n      chunk_interval: 60s\n";
    let settings =
        routing_policy::settings::parse(include_str!("../../../adaptive.conf.example")).unwrap();
    let apply = |s: &str| self::apply(s, &settings);
    let result = apply(source).unwrap();
    assert!(result.contains(":39091/") && result.contains(":39096/"));
    assert_eq!(result.matches("195s").count(), 2);
    assert!(apply(&result).is_err());
    assert!(apply(&source.replace("39081", "12345")).is_err());
    assert!(apply(&source.replace("60s", "310s")).is_err());
}
