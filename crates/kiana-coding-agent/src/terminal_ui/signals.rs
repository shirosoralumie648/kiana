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
static WAKE: OnceLock<watch::Sender<u64>> = OnceLock::new();

fn sender() -> &'static watch::Sender<bool> {
    CHANNEL.get_or_init(|| {
        let (sender, _) = watch::channel(false);
        sender
    })
}

fn wake_sender() -> &'static watch::Sender<u64> {
    WAKE.get_or_init(|| watch::channel(0u64).0)
}

#[cfg(unix)]
fn bump_wake() {
    wake_sender().send_modify(|generation| *generation = generation.wrapping_add(1));
}

/// Wake the view loop on shutdown requests and terminal resize signals.
pub(crate) fn subscribe_wake() -> watch::Receiver<u64> {
    wake_sender().subscribe()
}

/// Install the SIGHUP/SIGTERM/SIGWINCH listener once for this process.
pub(crate) fn install() {
    let _ = sender();
    let _ = wake_sender();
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
        tokio::task::spawn_local(async {
            use tokio::signal::unix::{SignalKind, signal};
            let Ok(mut winch) = signal(SignalKind::window_change()) else {
                return;
            };
            while winch.recv().await.is_some() {
                bump_wake();
            }
        });
    }
}

/// Whether the user closed the window or sent SIGTERM.
pub(crate) fn requested() -> bool {
    REQUESTED.load(Ordering::SeqCst)
}

#[cfg(unix)]
fn request() {
    REQUESTED.store(true, Ordering::SeqCst);
    let _ = sender().send(true);
    bump_wake();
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
    settle_after_abort(session).await;
}

/// Abort the running turn and bash commands, then wait up to 750ms for them
/// to settle. Returns whether the work stopped in time.
pub(crate) async fn settle_after_abort(session: &AgentSession) -> bool {
    session.request_abort();
    session.abort_bash();
    let idle = async {
        session.wait_for_idle().await;
        while session.is_bash_running() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    tokio::time::timeout(Duration::from_millis(750), idle)
        .await
        .is_ok()
}
