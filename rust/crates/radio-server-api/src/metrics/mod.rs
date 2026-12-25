//! Export Prometheus (ADR-0052) : pour l'instant son seul format ; les releves viendront avec les stations.

mod prometheus_exposition;

pub use prometheus_exposition::PrometheusExposition;
