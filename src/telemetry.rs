//! OpenTelemetry wiring for the HUD server.
//!
//! Exports distributed traces over OTLP/HTTP so a rider's ride can be
//! tracked in real time in any OpenTelemetry-compatible backend (Jaeger,
//! Grafana Tempo, Honeycomb, etc.) while they are riding.
//!
//! Configure the collector's address with the standard OpenTelemetry
//! environment variables before starting `hud-server`:
//!
//! ```bash
//! OTEL_EXPORTER_OTLP_ENDPOINT=http://<collector-ip>:4318 \
//! OTEL_SERVICE_NAME=cloud-surf-hud \
//! HUD_BIND_HOST=0.0.0.0 \
//! cargo run -- hud-server 8787
//! ```
//!
//! If `OTEL_EXPORTER_OTLP_ENDPOINT` is not set, the server still logs to
//! stderr through `tracing` but skips OpenTelemetry export entirely, so
//! running without a collector configured is always safe.

use opentelemetry::{global, KeyValue};
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::{trace as sdktrace, Resource};
use std::env;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

/// Holds the OpenTelemetry trace provider alive for the life of the
/// process and flushes pending spans when dropped.
pub struct TelemetryGuard {
    tracer_provider: Option<sdktrace::TracerProvider>,
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        if let Some(provider) = self.tracer_provider.take() {
            if let Err(error) = provider.shutdown() {
                eprintln!("Telemetry shutdown error: {error}");
            }
        }
    }
}

/// Initialize tracing and, if a collector endpoint is configured, an
/// OpenTelemetry OTLP exporter tagged with this application instance's
/// bind address so rides from multiple riders or devices are distinguishable.
pub fn init(bind_host: &str, app_port: &str) -> TelemetryGuard {
    let instance_id = format!("{bind_host}:{app_port}");

    let Ok(endpoint) = env::var("OTEL_EXPORTER_OTLP_ENDPOINT") else {
        let _ = tracing_subscriber::registry()
            .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
            .with(tracing_subscriber::fmt::layer())
            .try_init();
        eprintln!(
            "OpenTelemetry export disabled: set OTEL_EXPORTER_OTLP_ENDPOINT=http://<collector-ip>:4318 to enable it"
        );
        return TelemetryGuard {
            tracer_provider: None,
        };
    };

    let service_name = env::var("OTEL_SERVICE_NAME").unwrap_or_else(|_| "cloud-surf-hud".to_owned());

    let exporter = match opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .with_endpoint(format!("{}/v1/traces", endpoint.trim_end_matches('/')))
        .build()
    {
        Ok(exporter) => exporter,
        Err(error) => {
            let _ = tracing_subscriber::registry()
                .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
                .with(tracing_subscriber::fmt::layer())
                .try_init();
            eprintln!("Failed to build OTLP exporter, continuing without OpenTelemetry: {error}");
            return TelemetryGuard {
                tracer_provider: None,
            };
        }
    };

    let resource = Resource::new(vec![
        KeyValue::new("service.name", service_name),
        KeyValue::new("service.instance.id", instance_id.clone()),
        KeyValue::new("host.ip", bind_host.to_owned()),
    ]);

    let provider = sdktrace::TracerProvider::builder()
        .with_batch_exporter(exporter, opentelemetry_sdk::runtime::Tokio)
        .with_resource(resource)
        .build();

    global::set_tracer_provider(provider.clone());
    let tracer = opentelemetry::trace::TracerProvider::tracer(&provider, "cloud_surf");

    let telemetry_layer = tracing_opentelemetry::layer().with_tracer(tracer);

    let init_result = tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(tracing_subscriber::fmt::layer())
        .with(telemetry_layer)
        .try_init();

    if let Err(error) = init_result {
        eprintln!("Tracing subscriber was already initialized: {error}");
    }

    eprintln!("OpenTelemetry traces exporting to {endpoint} (instance {instance_id})");

    TelemetryGuard {
        tracer_provider: Some(provider),
    }
}
