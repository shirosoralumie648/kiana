/// Query a tmux client property with a bounded timeout.
#[expect(
    clippy::disallowed_methods,
    reason = "tmux 能力查询保留固定参数与输出解析语义"
)]
pub fn query_tmux(format: &str) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const TIMEOUT: Duration = Duration::from_millis(250);
    let mut child = Command::new("tmux")
        .args(["display-message", "-p", format])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    // 读线程 + channel：`recv_timeout` 让「等 stdout EOF」也能被 250 ms 截止时间打断。
    // Node 的 `execSync(..., { timeout: 250 })` 由 `spawnSync` 实现，超时一到就 kill 子进程并
    // 抛 ETIMEDOUT——**不等**管道关闭；若后台孙进程仍握着继承来的 stdout（例如 `sh -c 'x &'`），
    // 直接 `join()` 会一直阻塞到孙进程退出（实测 30 s），把 `getCapabilities()` 首调用拖死。
    let mut stdout = child.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = sender.send(buf);
    });

    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // 子进程已退出，但仍要等到 stdout EOF（或截止时间）才等于 Node 的行为。
                let remaining = deadline.saturating_duration_since(Instant::now());
                let Ok(bytes) = receiver.recv_timeout(remaining) else {
                    // 到点仍未 EOF：Node 在这里抛 ETIMEDOUT。读线程自行 detach。
                    return None;
                };
                if !status.success() {
                    return None;
                }
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
