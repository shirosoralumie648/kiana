//! Shell network guardrails inside the sandbox: pipefail so a failed fetch is
//! never masked by the last pipeline stage, and one early offline hint when a
//! sandboxed command stalls on networking.

use std::path::Path;
use std::time::Duration;

use kiana_core::shell::kill_process_tree;
use kiana_sandbox::proxy::package_tools;
use kiana_sandbox::{NetworkPolicy, SandboxManager};
use tokio::process::Child;
use tokio_util::sync::CancellationToken;

use super::{ChildExit, wait_for_child_streaming};

pub(super) const OFFLINE_HINT: &str = "\n[沙箱] 现在不能联网。如果这条命令一直没进展，多半是在等网络：可以中止后重新运行，在批准卡里放行网站；或先执行 /permissions allow npm|pypi|crates|github、/permissions allow-domain <域名>。\n";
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

/// 只盯着可能联网的命令。编译、测试、`sleep` 跑几分钟是常事，提示它们“不能联网”
/// 会误导人，也会误导读输出的模型。
fn watches_offline_sandbox(command: &str, sandbox: Option<&SandboxManager>) -> bool {
    may_use_network(command)
        && sandbox.is_some_and(|manager| {
            matches!(manager.policy().network_policy(), NetworkPolicy::Disabled)
        })
}

fn may_use_network(command: &str) -> bool {
    command.contains("://")
        || !package_tools(command).is_empty()
        || command
            .split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '('))
            .any(|word| matches!(word, "curl" | "wget" | "ssh" | "scp" | "rsync"))
}

/// Wait for child exit while still honouring timeout and cancellation.
pub(super) async fn wait_for_child(
    child: &mut Child,
    command: &str,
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
        if watches_offline_sandbox(command, sandbox) {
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
                crate::bash_timeout::with_preview_notice(|| on_data(OFFLINE_HINT.as_bytes()));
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
        assert!(OFFLINE_HINT.contains("现在不能联网"));
        assert!(!OFFLINE_HINT.contains("curl: (7)"));
        assert_eq!(OFFLINE_HINT_DELAY.as_secs(), 6);
    }
    #[test]
    fn only_commands_that_may_use_the_network_get_the_offline_hint() {
        for local in [
            "sleep 60",
            "for i in 1 2 3; do echo $i; sleep 1; done",
            "make -j4",
        ] {
            assert!(!may_use_network(local), "{local}");
        }
        for remote in [
            "npm install",
            "cd web && pip install -r requirements.txt",
            "curl example.com",
            "python3 fetch.py https://example.com/data.json",
        ] {
            assert!(may_use_network(remote), "{remote}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn offline_hint_is_preview_only_and_not_raw_process_output() {
        use std::process::Stdio;
        use std::sync::{Arc, Mutex};

        let mut child = tokio::process::Command::new("sh")
            .arg("-c")
            .arg("printf 'start\\n'; exec sleep 30")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let raw = Arc::new(Mutex::new(Vec::new()));
        let preview = Arc::new(Mutex::new(Vec::new()));
        let sink = raw.clone();
        let callback: Option<Arc<dyn Fn(&[u8]) + Send + Sync>> = Some(Arc::new(move |bytes| {
            sink.lock().unwrap().extend_from_slice(bytes);
        }));
        let notice = tokio::sync::Notify::new();
        let update = |bytes: &[u8]| {
            preview.lock().unwrap().extend_from_slice(bytes);
            crate::bash_timeout::capture_if_accepting(&callback, bytes, true);
            if bytes == OFFLINE_HINT.as_bytes() {
                notice.notify_one();
            }
        };
        let temp = tempfile::tempdir().unwrap();
        let sandbox = SandboxManager::new(kiana_sandbox::SandboxPolicy::read_only(), temp.path());
        let cancel = CancellationToken::new();
        let wait = wait_for_child(
            &mut child,
            "curl example.com",
            &update,
            None,
            Some(&cancel),
            Some(&sandbox),
        );
        tokio::pin!(wait);
        tokio::time::timeout(Duration::from_secs(15), async {
            tokio::select! {
                _ = notice.notified() => cancel.cancel(),
                _ = &mut wait => panic!("child ended before the hint"),
            }
            wait.await.0.expect("wait succeeded");
        })
        .await
        .expect("hint and child cleanup");
        assert_eq!(*raw.lock().unwrap(), b"start\n");
        assert!(String::from_utf8_lossy(&preview.lock().unwrap()).contains(OFFLINE_HINT));
    }
}
