//! WP21 control-plane connections, domain projection, and event fanout.

pub mod dispatcher;
pub(crate) mod edit_preview;
pub mod fanout;
pub mod legacy_projection;
pub mod live_adapter;
pub mod traits;
mod turns;

pub use dispatcher::{Connection, V3Dispatcher};
pub use live_adapter::LiveAdapter;
pub use traits::{AcceptanceSink, ApprovalSink, ForegroundSource, WorkCommandSink};
