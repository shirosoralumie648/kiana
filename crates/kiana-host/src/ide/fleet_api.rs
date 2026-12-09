//! Connects the local HTTP daemon to the workspace's Fleet services.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};

use kiana_server::daemon::{DaemonConfig, DaemonServer};
use kiana_server::event_feed::EventFeed;
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_runtime::AgentSessionRuntime;

/// Mount the fleet, workflow and charter API on the host's authenticated local daemon.
pub(crate) fn local_daemon<F, Fut>(
    cwd: &Path,
    session: AgentSession,
    config: DaemonConfig,
    open_space: F,
    feed: EventFeed,
) -> io::Result<DaemonServer>
where
    F: Fn(PathBuf) -> Fut + 'static,
    Fut: Future<Output = Result<AgentSessionRuntime, String>> + 'static,
{
    DaemonServer::new(feed, config).with_local_http_lsp_and_spaces(
        cwd,
        session,
        super::lsp_bridge::execute,
        open_space,
    )
}
