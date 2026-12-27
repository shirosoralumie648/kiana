//! Block the view loop until input, an RPC packet, a tab change or a timer.
//!
//! Subscribe before polling: anything published after the subscription wakes
//! the wait, while anything already drained by the poll leaves nothing behind.
use std::time::Instant;
use tokio::sync::watch;

pub(crate) struct Wakes {
    terminal: watch::Receiver<u64>,
    rpc: Option<watch::Receiver<u64>>,
    link: Option<watch::Receiver<u64>>,
    signals: Option<watch::Receiver<u64>>,
}

impl Wakes {
    pub(crate) fn new(
        terminal: watch::Receiver<u64>,
        rpc: Option<watch::Receiver<u64>>,
        link: Option<watch::Receiver<u64>>,
    ) -> Self {
        Self {
            terminal,
            rpc,
            link,
            signals: Some(super::signals::subscribe_wake()),
        }
    }

    pub(crate) async fn wait(&mut self) {
        let terminal = changed(&mut self.terminal);
        let rpc = optional(self.rpc.as_mut());
        let link = optional(self.link.as_mut());
        let signals = optional(self.signals.as_mut());
        tokio::select! {
            () = terminal => {}
            () = rpc => {}
            () = link => {}
            () = signals => {}
        }
    }

    pub(crate) async fn wait_until(&mut self, deadline: Option<Instant>) {
        let Some(deadline) = deadline else {
            return self.wait().await;
        };
        let sleep = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline));
        tokio::pin!(sleep);
        tokio::select! {
            () = &mut sleep => {}
            () = self.wait() => {}
        }
    }
}

/// 取两个截止时间里更早的那个。
pub(crate) fn earliest(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

async fn changed(receiver: &mut watch::Receiver<u64>) {
    if receiver.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn optional(receiver: Option<&mut watch::Receiver<u64>>) {
    match receiver {
        Some(receiver) => changed(receiver).await,
        None => std::future::pending::<()>().await,
    }
}
