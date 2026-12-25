#[path = "support/json.rs"]
mod json;

mod api_surface;
mod cloudflare;
mod declarations;
mod deterministic;
mod execution;
mod portable;
mod prelude;
mod protocol;
mod sandbox;
mod source;
mod vm;
mod worker_lifetime;
