use crate::application::schedule::PrefillGate;
use crate::infrastructure::{exporter, http, metrics};
use routing_policy::settings;
use std::io;
use tokio::task::JoinSet;

pub async fn serve(config: settings::Settings) -> io::Result<()> {
    let port = std::env::var("ADAPTIVE_EXPORTER_PORT")
        .ok()
        .map(|value| value.parse::<u16>().map_err(io::Error::other))
        .transpose()?;
    if port.is_some_and(|port| {
        port == 0
            || port == config.server.metrics
            || config
                .routes
                .iter()
                .any(|r| r.listener == port || r.target == port)
    }) {
        return Err(io::Error::other("invalid exporter port"));
    }
    let (snapshots, token) = metrics::start(&config)?;
    let mut exports = Vec::new();
    let mut tasks = JoinSet::new();
    for (route, state) in config.routes.into_iter().zip(snapshots) {
        let counters = std::sync::Arc::default();
        let gate = PrefillGate::new(
            config.server.prefill_bytes_budget,
            config.server.aging_seconds,
            state.clone(),
        );
        gate.start_dispatcher();
        exports.push(exporter::Backend {
            name: route.name,
            pressure: state.clone(),
            gate: Some(gate.clone()),
            counters: std::sync::Arc::clone(&counters),
        });
        tasks.spawn(http::listen(
            route.listener,
            route.target,
            state,
            gate,
            config.server,
            counters,
        ));
    }
    if let Some(port) = port {
        tasks.spawn(exporter::serve(port, token, exports));
    }
    tasks
        .join_next()
        .await
        .ok_or_else(|| io::Error::other("no routes"))?
        .map_err(io::Error::other)?
}
