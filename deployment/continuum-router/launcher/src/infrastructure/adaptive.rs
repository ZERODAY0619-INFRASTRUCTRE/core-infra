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
    let mut in_request = false;
    let mut timeout_block = "";
    let mut has_url = false;
    let mut name = "";
    let mut used = std::collections::BTreeSet::new();
    let guard = settings.server.guard;
    let first_byte_guard = settings.server.first_byte_guard;
    let mut backends = 0;
    let mut intervals = 0;
    let mut first_bytes = 0;
    if settings.retry.is_some() && config.lines().any(|l| l.starts_with("retry:"))
        || settings.model_aggregation.is_some()
            && config.lines().any(|l| l.starts_with("model_aggregation:"))
        || settings.response_cache.is_some()
            && config.lines().any(|l| l.starts_with("response_cache:"))
    {
        return Err(invalid());
    }
    for line in config.lines() {
        if !line.starts_with([' ', '-']) && !line.is_empty() {
            section = line;
            in_request = false;
            timeout_block = "";
        } else if section == "timeouts:" {
            if line == "  request:" {
                in_request = true;
                timeout_block = "";
            } else if line.starts_with("  ") && !line.starts_with("    ") {
                in_request = false;
                timeout_block = "";
            } else if in_request && line.starts_with("    ") && !line.starts_with("      ") {
                timeout_block = line.trim();
            }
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
                output.push_str(&format!("  url: http://127.0.0.1:{}/v1\n", route.listener));
                if route.replay_disabled {
                    output.push_str("  replay: disabled\n");
                }
                if let Some(health) = &route.health {
                    output.push_str(&format!(
                        "  health_check:\n    endpoint: {}\n    timeout: {}s\n    interval: {}s\n    warmup_check_interval: {}s\n",
                        health.endpoint, health.timeout, health.interval, health.warmup_interval
                    ));
                }
                continue;
            }
            ("backends:", s) if s.starts_with("  health_check:") || s.starts_with("  replay:") => {
                return Err(invalid());
            }
            ("timeouts:", "timeouts:") => {
                output.push_str(&format!(
                    "timeouts:\n  limits:\n    max_chunk_interval: {guard}s\n    max_first_byte_timeout: {first_byte_guard}s\n"
                ));
                continue;
            }
            ("timeouts:", "  limits:" | "    model_overrides:") => return Err(invalid()),
            ("timeouts:", value)
                if in_request
                    && timeout_block == "streaming:"
                    && value.starts_with("      first_byte: ") =>
            {
                let original = value
                    .trim()
                    .strip_prefix("first_byte: ")
                    .and_then(|s| s.strip_suffix('s'))
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or_else(invalid)?;
                if original == 0 || original > first_byte_guard {
                    return Err(invalid());
                }
                // Keep the router's streaming first-byte ceiling above the dynamic prefill budget.
                first_bytes += 1;
                output.push_str(&format!("      first_byte: {first_byte_guard}s\n"));
                continue;
            }
            ("timeouts:", value)
                if in_request
                    && timeout_block == "streaming:"
                    && value.starts_with("      chunk_interval: ") =>
            {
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
        || first_bytes != 1
        || config.matches("\ntimeouts:\n").count() != 1
    {
        return Err(invalid());
    }
    if let Some(retry) = &settings.retry {
        let codes = retry
            .status_codes
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let errors = retry
            .errors
            .iter()
            .map(|e| format!("\"{e}\""))
            .collect::<Vec<_>>()
            .join(", ");
        output.push_str(&format!(
            "retry:\n  max_attempts: {}\n  initial_delay: {}ms\n  max_delay: {}s\n  backoff_multiplier: 2.0\n  jitter: true\n  timeout: {}s\n  retryable_status_codes: [{codes}]\n  retryable_errors: [{errors}]\n",
            retry.max_attempts, retry.initial_delay_ms, retry.max_delay_seconds, retry.timeout_seconds
        ));
    }
    if let Some(model) = &settings.model_aggregation {
        output.push_str(&format!(
            "model_aggregation:\n  cache_ttl: {}s\n  allow_force_refresh: {}\n  background_refresh:\n    enabled: true\n    check_interval: {}s\n",
            model.cache_ttl_seconds, model.allow_force_refresh, model.background_refresh_seconds
        ));
    }
    if let Some(cache) = &settings.response_cache {
        match &cache.backend {
            routing_policy::settings::CacheBackend::Memory { capacity } => {
                output.push_str(&format!(
                    "response_cache:\n  enabled: true\n  backend: memory\n  capacity: {}\n  ttl: {}s\n  max_response_size: {}\n  max_stream_buffer_size: {}\n",
                    capacity, cache.ttl_seconds, cache.max_response_bytes, cache.max_stream_buffer_bytes
                ));
            }
            routing_policy::settings::CacheBackend::Redis(valkey) => {
                // Only an environment reference enters the runtime YAML; never write the secret.
                output.push_str(&format!(
                    "response_cache:\n  enabled: true\n  backend: redis\n  ttl: {}s\n  max_response_size: {}\n  max_stream_buffer_size: {}\n  redis:\n    url: \"${{VALKEY_URL}}\"\n    pool_size: {}\n    key_prefix: \"{}\"\n    connect_timeout_ms: {}\n    command_timeout_ms: {}\n    tls: {}\n    fallback_to_memory: {}\n",
                    cache.ttl_seconds,
                    cache.max_response_bytes,
                    cache.max_stream_buffer_bytes,
                    valkey.pool_size,
                    valkey.key_prefix,
                    valkey.connect_timeout_ms,
                    valkey.command_timeout_ms,
                    valkey.tls,
                    valkey.fallback_to_memory,
                ));
            }
        }
    }
    Ok(output)
}

#[test]
fn routes_are_fixed_and_unknown_layouts_fail_closed() {
    let source = "server:\nbackends:\n- name: tailnet-example\n  url: http://127.0.0.1:39081/v1\n- name: baze-example\n  url: http://127.0.0.1:39086/v1\ntimeouts:\n  request:\n    standard:\n      first_byte: 30s\n    streaming:\n      first_byte: 120s\n      chunk_interval: 60s\n    audio:\n      first_byte: 60s\n";
    let settings =
        routing_policy::settings::parse(include_str!("../../../adaptive.conf.example")).unwrap();
    let apply = |s: &str| self::apply(s, &settings);
    let result = apply(source).unwrap();
    assert!(result.contains(":39091/") && result.contains(":39096/"));
    assert!(result.contains("    max_chunk_interval: 195s\n    max_first_byte_timeout: 255s\n"));
    assert!(result.contains("    standard:\n      first_byte: 30s\n"));
    assert!(
        result.contains("    streaming:\n      first_byte: 255s\n      chunk_interval: 195s\n")
    );
    assert!(result.contains("    audio:\n      first_byte: 60s\n"));
    assert!(result.contains("  replay: disabled\n"));
    assert!(result.contains("  health_check:\n    endpoint: /v1/models\n    timeout: 5s\n"));
    assert!(result.contains("retry:\n  max_attempts: 1\n"));
    assert!(result.contains("model_aggregation:\n  cache_ttl: 300s\n"));
    assert!(result.contains("response_cache:\n  enabled: true\n  backend: memory\n"));
    assert!(apply(&result).is_err());

    let redis_settings =
        routing_policy::settings::parse(&include_str!("../../../adaptive.conf.example").replace(
            "response_cache_backend = memory",
            "response_cache_backend = redis",
        ))
        .unwrap();
    let redis_out = self::apply(source, &redis_settings).unwrap();
    assert!(redis_out.contains("  backend: redis\n"));
    assert!(redis_out.contains("    url: \"${VALKEY_URL}\"\n"));
    assert!(!redis_out.contains("rediss://"));
    assert!(apply(&source.replace("39081", "12345")).is_err());
    assert!(apply(&source.replace("chunk_interval: 60s", "chunk_interval: 310s")).is_err());
    assert!(apply(&source.replace("first_byte: 120s", "first_byte: 300s")).is_err());
    assert!(apply(&source.replace("      first_byte: 120s\n", "")).is_err());
}
