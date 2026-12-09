#![cfg(target_os = "linux")]

use std::path::Path;
use std::time::Duration;

use kiana_ext_api::tool_result::BashExecOptions;
use kiana_tools::bash::create_local_bash_operations;

fn is_running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rsplit_once(')')?
                .1
                .split_whitespace()
                .next()
                .map(str::to_owned)
        })
        .is_some_and(|state| state != "Z" && state != "X")
}

async fn read_pids(path: &Path) -> (u32, u32) {
    loop {
        if let Ok(text) = tokio::fs::read_to_string(path).await
            && text.ends_with('\n')
            && let Some((shell, child)) = text.trim_end().split_once(' ')
        {
            return (
                shell.parse().expect("shell PID"),
                child.parse().expect("child PID"),
            );
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn dropping_shell_future_kills_shell_and_process_group() {
    let workspace = tempfile::tempdir().expect("temp dir");
    let marker = workspace.path().join("pids");
    let operations = create_local_bash_operations(None);
    let mut exec = operations.exec(
        "sleep 30 & printf '%s %s\n' \"$$\" \"$!\" > pids; wait",
        workspace.path().to_str().expect("utf-8 cwd"),
        BashExecOptions {
            on_data: &|_| {},
            signal: None,
            timeout: None,
            env: None,
            login: false,
        },
    );
    let (shell, child) = tokio::select! {
        result = &mut exec => panic!("process tree exited before the future was dropped: {result:?}"),
        pids = tokio::time::timeout(Duration::from_secs(5), read_pids(&marker)) => {
            pids.expect("shell and subprocess started")
        },
    };
    assert!(is_running(shell) && is_running(child));
    drop(exec);

    tokio::time::timeout(Duration::from_secs(5), async {
        // The direct child is reaped through Tokio. Container init may leave a terminated
        // grandchild as a zombie, which no longer runs or owns the command's resources.
        while kiana_core::process::pid_exists(shell) || is_running(child) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("drop must terminate the process group and reap Bash");
}
