//! Process shutdown signals for the interactive terminal.
//!
//! Closing the window sends SIGHUP and `kill` sends SIGTERM. Keep the UI in
//! charge of terminal restoration: record the request, stop the session's
//! running work, let the normal view loop return, then give the caller a
//! bounded chance to settle before the RPC runtime disposes the session.
use kiana_session::AgentSession;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

static REQUESTED: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
static LISTENING: AtomicBool = AtomicBool::new(false);
static CHANNEL: OnceLock<watch::Sender<bool>> = OnceLock::new();

fn sender() -> &'static watch::Sender<bool> {
    CHANNEL.get_or_init(|| {
        let (sender, _) = watch::channel(false);
        sender
    })
}

/// Install the SIGHUP/SIGTERM listener once for this process.
pub(crate) fn install() {
    let _ = sender();
    #[cfg(unix)]
    if !LISTENING.swap(true, Ordering::SeqCst) {
        tokio::task::spawn_local(async {
            use tokio::signal::unix::{SignalKind, signal};
            let (Ok(mut hup), Ok(mut term)) = (
                signal(SignalKind::hangup()),
                signal(SignalKind::terminate()),
            ) else {
                return;
            };
            tokio::select! {
                _ = hup.recv() => {}
                _ = term.recv() => {}
            }
            request();
        });
    }
}

/// Whether the user closed the window or sent SIGTERM.
pub(crate) fn requested() -> bool {
    REQUESTED.load(Ordering::SeqCst)
}

fn request() {
    REQUESTED.store(true, Ordering::SeqCst);
    let _ = sender().send(true);
}

fn subscribe() -> watch::Receiver<bool> {
    sender().subscribe()
}

/// Stop this session's running turn and bash commands as soon as a shutdown
/// signal arrives. The task ends after the first request or when `stop` is
/// cancelled.
pub(crate) fn watch(session: &AgentSession, stop: CancellationToken) {
    let session = session.clone();
    let mut receiver = subscribe();
    tokio::task::spawn_local(async move {
        if !*receiver.borrow() {
            tokio::select! {
                () = stop.cancelled() => return,
                _ = receiver.changed() => {}
            }
            if !*receiver.borrow() {
                return;
            }
        }
        session.request_abort();
        session.abort_bash();
    });
}

/// Give interrupted work a bounded window to stop before shutdown disposes
/// the runtime. Do nothing for ordinary exits.
pub(crate) async fn settle(session: &AgentSession) {
    if !requested() {
        return;
    }
    session.request_abort();
    session.abort_bash();
    let idle = async {
        session.wait_for_idle().await;
        while session.is_bash_running() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    let _ = tokio::time::timeout(Duration::from_millis(750), idle).await;
}
