//! Shell network guardrails inside the sandbox: pipefail so a failed fetch is
//! never masked by the last pipeline stage, and one early offline hint when a
//! sandboxed command stalls on networking.

use std::path::Path;
use std::time::Duration;

use kiana_core::shell::kill_process_tree;
use kiana_sandbox::{NetworkPolicy, SandboxManager};
use tokio::process::Child;
use tokio_util::sync::CancellationToken;

use super::{ChildExit, wait_for_child_streaming};

pub(super) const OFFLINE_HINT: &str = "\n[沙箱] 沙箱不允许联网：命令仍在等待网络或重试。可中止后重新运行并在批准卡选择放行网站，或执行 /permissions allow npm|pypi|crates|github 或 /permissions allow-domain <域名> 放行。\n";
const OFFLINE_HINT_DELAY: Duration = Duration::from_secs(6);

/// Enable pipefail for sandboxed bash/zsh scripts so a failed first stage fails the job.
pub(super) fn with_pipefail(shell: &str, script: &str, sandboxed: bool) -> String {
    let shell_name = Path::new(shell)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    if sandboxed && matches!(shell_name, "bash" | "zsh") {
        format!("set -o pipefail\n{script}")
    } else {
        script.to_owned()
    }
}

fn watches_offline_sandbox(sandbox: Option<&SandboxManager>) -> bool {
    sandbox
        .is_some_and(|manager| matches!(manager.policy().network_policy(), NetworkPolicy::Disabled))
}

/// Wait for child exit while still honouring timeout and cancellation.
pub(super) async fn wait_for_child(
    child: &mut Child,
    on_data: &(dyn Fn(&[u8]) + Send + Sync),
    timeout_ms: Option<f64>,
    signal: Option<&CancellationToken>,
    sandbox: Option<&SandboxManager>,
) -> (std::io::Result<ChildExit>, bool, bool) {
    let pid = child.id();
    let mut timed_out = false;
    let mut abort_observed = false;
    let mut offline_hinted = false;
    let mut wait = std::pin::pin!(wait_for_child_streaming(child, on_data));
    let timeout_sleep = async {
        match timeout_ms {
            Some(timeout_ms) => {
                tokio::time::sleep(Duration::from_secs_f64(timeout_ms / 1000.0)).await
            }
            None => std::future::pending::<()>().await,
        }
    };
    let mut timeout_sleep = std::pin::pin!(timeout_sleep);
    let abort = async {
        match signal {
            Some(signal) => signal.cancelled().await,
            None => std::future::pending::<()>().await,
        }
    };
    let mut abort = std::pin::pin!(abort);
    let offline_sleep = async {
        if watches_offline_sandbox(sandbox) {
            tokio::time::sleep(OFFLINE_HINT_DELAY).await
        } else {
            std::future::pending::<()>().await
        }
    };
    let mut offline_sleep = std::pin::pin!(offline_sleep);

    let exit = loop {
        tokio::select! {
            result = wait.as_mut() => break result,
            _ = timeout_sleep.as_mut(), if !timed_out => {
                timed_out = true;
                if let Some(pid) = pid {
                    kill_process_tree(pid);
                }
            }
            _ = abort.as_mut(), if !abort_observed => {
                abort_observed = true;
                if let Some(pid) = pid {
                    kill_process_tree(pid);
                }
            }
            _ = offline_sleep.as_mut(), if !offline_hinted => {
                offline_hinted = true;
                on_data(OFFLINE_HINT.as_bytes());
            }
        }
    };
    (exit, timed_out, abort_observed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipefail_only_applies_to_sandboxed_bash_and_zsh() {
        assert_eq!(
            with_pipefail("/bin/bash", "curl https://example.com | head", true),
            "set -o pipefail\ncurl https://example.com | head"
        );
        assert_eq!(
            with_pipefail("/usr/bin/zsh", "curl x", true),
            "set -o pipefail\ncurl x"
        );
        assert_eq!(
            with_pipefail("/bin/sh", "curl x | head", true),
            "curl x | head"
        );
        assert_eq!(with_pipefail("/bin/bash", "curl x", false), "curl x");
    }

    #[test]
    fn offline_hint_contains_guidance_without_network_error_markers() {
        assert!(OFFLINE_HINT.contains("沙箱不允许联网"));
        assert!(!crate::bash::network_guard::OFFLINE_HINT.contains("curl: (7)"));
        assert_eq!(OFFLINE_HINT_DELAY.as_secs(), 6);
    }
}
