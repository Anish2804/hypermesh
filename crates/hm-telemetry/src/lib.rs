//! `hm-telemetry`: logs and Prometheus metrics, set up the same way in every service.

use std::net::SocketAddr;

use metrics_exporter_prometheus::{BuildError, PrometheusBuilder};
use tracing_subscriber::EnvFilter;

/// Buckets of all histograms, in seconds.
const BUCKETS: [f64; 14] = [
    0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 15.0, 60.0,
];

/// Starting the metrics endpoint failed.
#[derive(Debug, thiserror::Error)]
#[error("metrics endpoint: {0}")]
pub struct TelemetryError(#[from] BuildError);

/// Logs to stderr, filtered by `RUST_LOG` (default `info`). With an address, serves the metrics
/// there. Call it once, inside the Tokio runtime.
pub fn init(metrics: Option<SocketAddr>) -> Result<(), TelemetryError> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    if let Some(address) = metrics {
        PrometheusBuilder::new()
            .set_buckets(&BUCKETS)?
            .with_http_listener(address)
            .install()?;
    }
    Ok(())
}
