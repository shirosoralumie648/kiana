/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod common;

mod conformance;
mod content_capture;
mod cursor_pages;
mod exporter_config;
mod js_edges;
mod js_sort;
mod memory_bounds;
mod memory_edges;
mod memory_snapshots;
mod metrics;
mod no_serde_json_write;
mod offline;
mod otlp_export;
mod otlp_failure;
mod otlp_json_stability;
mod otlp_privacy;
mod otlp_protobuf_wire;
mod privacy_pipelines;
mod product_events;
mod propagation;
mod queue_bounds;
mod render;
mod resource_attributes;
mod reviewer_fixes;
mod schema_golden;
mod serde_shape;
mod store;
mod telemetry;
