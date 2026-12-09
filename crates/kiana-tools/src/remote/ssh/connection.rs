use std::sync::{Arc, Mutex};

use crate::remote::connection::{Connection, ConnectionCommand, ConnectionOptions, LogCallback};

use super::daemon::daemon_for_target;
use super::shell::{quote_posix, quote_powershell};
use super::{
    RemotePlatform, RemotePlatformName, RemoteShell, SshFailure, SshOperationControl, SshTarget,
    deploy_daemon_with_control, detect_platform_with_control, lock, ssh_arguments,
};

/// `ssh_connection` 与 `connect_ssh` 的选项：目标，加上要部署的二进制（默认本包提供的）。
///
/// `binary` 为 `None` 时按探测到的远端平台用 [`super::packaged_daemon`] 计算；[`ssh_connection`] 是懒
/// 启动，[`connect_ssh`] 则在返回前完成探测与部署。
///
/// TS: packages/env/src/ssh.ts#SshConnectOptions
#[derive(Clone)]
pub struct SshConnectOptions {
    /// 目标。
    pub target: SshTarget,
    /// 要部署的 daemon 二进制路径。
    ///
    /// `None` 表示用 [`super::packaged_daemon`]。
    pub binary: Option<String>,
    /// POSIX：经用户的登录 shell（`$SHELL -l`）启动 daemon。默认关闭。
    ///
    /// 只有 `Some(true)` 会启用；`None` 与 `Some(false)` 等效（见 `launch_command`）。
    pub login_shell: Option<bool>,
    /// 诊断输出。
    ///
    /// 远端平台的警告逐条以 `warning\n` 写入；同一个回调也交给构造出的 `Connection`，用于
    /// daemon 的 stderr 与握手前的 stdout 噪声。
    pub on_log: Option<LogCallback>,
    /// Progress and cancellation for probing, deployment, and the daemon handshake.
    pub control: SshOperationControl,
}

impl SshConnectOptions {
    /// 只给出目标的选项。
    ///
    /// Uses the packaged daemon and leaves progress and cancellation opt-in.
    pub fn new(target: SshTarget) -> Self {
        SshConnectOptions {
            target,
            binary: None,
            login_shell: None,
            on_log: None,
            control: SshOperationControl::default(),
        }
    }
}

/// 在 `file` 处启动 daemon 的远端命令（在 `serve` 参数之前）。
///
/// Windows：PowerShell 必须用调用运算符 `&` 才能执行带引号的路径；cmd.exe 只在路径含空格时
/// 用一对双引号包住。POSIX：默认用 [`quote_posix`] 的单引号；`login_shell` 为真时改成
/// `exec "$SHELL" -lc 'exec "$0" "$@"' '<file>'`，让 daemon 成为登录 shell 的 `$0`，后续
/// `serve` 参数原样进入 `"$@"`。
pub(super) fn launch_command(
    remote: &RemotePlatform,
    file: &str,
    login_shell: bool,
) -> Result<String, SshFailure> {
    if remote.platform == RemotePlatformName::Windows {
        if remote.shell == Some(RemoteShell::Powershell) {
            return Ok(format!("& {}", quote_powershell(file)));
        }
        if file.is_empty()
            || file
                .chars()
                .any(|c| c.is_control() || matches!(c, '"' | '%' | '!'))
        {
            return Err(SshFailure::Other("Invalid cmd executable path".to_owned()));
        }
        if file.contains([' ', '^', '&', '|', '<', '>', '(', ')']) {
            return Ok(format!("\"{file}\""));
        }
        return Ok(file.to_owned());
    }
    if login_shell {
        return Ok(format!(
            "exec \"$SHELL\" -lc 'exec \"$0\" \"$@\"' {}",
            quote_posix(file)
        ));
    }
    Ok(quote_posix(file))
}

/// SSH 连接了解到的远端系统，以及它最后一次校验过的 daemon。
///
/// `verified` 是 [`connect_ssh`] 预部署的结果：只对紧接的第一次启动有效，`connection_for` 用
/// `take()` 取走；之后的每次启动都会重新校验/部署。
struct SshState {
    remote: Option<RemotePlatform>,
    verified: Option<String>,
}

/// 一个 SSH 上的 kiana-env 连接：每次启动都探测远端系统（仅第一次）、校验或部署 daemon，然后启动它。
///
/// `connection` 可直接交给上层执行环境；`state` 跨多次启动保存已探测的平台与一次性的
/// `verified` 路径。
///
/// TS: packages/env/src/ssh.ts#sshConnection
pub struct SshConnection {
    /// 连接。
    pub connection: Arc<Connection>,
    state: Arc<Mutex<SshState>>,
}

impl SshConnection {
    /// 已探测到的远端系统（在第一次启动之前是 `None`）。
    ///
    /// 探测失败不会写入状态，所以失败后仍返回 `None`。
    pub fn remote(&self) -> Option<RemotePlatform> {
        lock(&self.state).remote.clone()
    }
}

/// 把「探测 → 校验/部署 → 启动」串成 [`ConnectionCommand::Dynamic`]。
///
/// 闭包在 `Connection` 每次尝试启动时执行：
/// 1. `state.remote` 为空时探测一次并写回（只在成功时写）；只有这次探测会把
///    `remote.warnings` 逐条写进 `on_log`（之后 `state.remote` 已有值，不再重复告警）。
/// 2. 用 `take()` 取走 `state.verified`：`connect_ssh` 预部署的路径只对紧接的第一次启动有效；
///    否则重新部署（`binary` 缺省为 [`super::packaged_daemon`]）。因此断线重连会重新
///    校验一次 daemon（见 `tests/ssh.rs` 的 “verifies the daemon again…” 用例）。
/// 3. 组装 `[ssh 程序, ssh 参数..., 启动命令]` 返回给 `Connection`；由它 spawn 子进程并追加
///    `serve --token ...`。
///
/// 返回的 future 用 `crate::remote::env::BoxError`（`Box<dyn Error + Send + Sync>`）承载
/// [`SshFailure`]；`Connection` 把启动失败统一包成 code `spawn_error` 的 `RemoteError`。
fn connection_for(options: SshConnectOptions, state: Arc<Mutex<SshState>>) -> Arc<Connection> {
    let command_options = options.clone();
    let command_state = Arc::clone(&state);
    let command = ConnectionCommand::Dynamic(Arc::new(move || {
        let options = command_options.clone();
        let state = Arc::clone(&command_state);
        Box::pin(async move {
            let remote = {
                let known = lock(&state).remote.clone();
                match known {
                    Some(remote) => remote,
                    None => {
                        let remote =
                            detect_platform_with_control(&options.target, &options.control).await?;
                        if let Some(on_log) = &options.on_log {
                            for warning in &remote.warnings {
                                on_log(&format!("{warning}\n"));
                            }
                        }
                        lock(&state).remote = Some(remote.clone());
                        remote
                    }
                }
            };
            // A deployment that just verified the binary counts for the first start.
            let verified = lock(&state).verified.take();
            let file = match verified {
                Some(file) => file,
                None => {
                    let binary = options
                        .binary
                        .clone()
                        .unwrap_or_else(|| daemon_for_target(&remote));
                    deploy_daemon_with_control(
                        &options.target,
                        &remote,
                        Some(&binary),
                        &options.control,
                    )
                    .await?
                }
            };
            let mut command = vec![
                options
                    .target
                    .ssh
                    .clone()
                    .unwrap_or_else(|| "ssh".to_owned()),
            ];
            command.extend(ssh_arguments(&options.target)?);
            command.push(launch_command(
                &remote,
                &file,
                options.login_shell == Some(true),
            )?);
            Ok::<Vec<String>, crate::remote::env::BoxError>(command)
        })
    }));
    let mut connection_options = ConnectionOptions::new(Vec::new());
    connection_options.command = command;
    connection_options.on_log = options.on_log.clone();
    Arc::new(Connection::with_ssh_startup(
        connection_options,
        options.target,
        options.control,
    ))
}

/// 到目标、但在第一个请求之前什么都不做的 `Connection`：每次启动探测远端系统（第一次时）、校验
/// 并在需要时部署 daemon，然后经 `ssh` 启动它。失败（没有网络、未信任或变更的 host key）让等待这次
/// 启动的请求以 code `spawn_error` 失败，消息是 `ssh` 的诊断输出；下一次请求重试。
/// `remote()` 返回探测到的系统（一旦知道）。
///
/// SSH initialization errors include a redacted diagnostic and a troubleshooting command.
///
/// TS: packages/env/src/ssh.ts#sshConnection
pub fn ssh_connection(options: SshConnectOptions) -> SshConnection {
    let state = Arc::new(Mutex::new(SshState {
        remote: None,
        verified: None,
    }));
    let connection = connection_for(options, Arc::clone(&state));
    SshConnection { connection, state }
}

/// 已连接并探测过的 SSH 目标。
///
/// TS: packages/env/src/ssh.ts#connectSsh
pub struct ConnectedSsh {
    /// 连接。
    ///
    /// 第一次启动直接复用 [`connect_ssh`] 已经校验过的 daemon 路径。
    pub connection: Arc<Connection>,
    /// 探测到的远端系统。
    pub remote: RemotePlatform,
}

/// 现在就探测远端系统并部署 daemon，然后返回经 `ssh` 启动它的 `Connection`。
///
/// 顺序：`detect_platform` → `deploy_daemon`（`binary` 缺省为 [`super::packaged_daemon`]）→ 逐条写
/// warnings 到 `on_log` → 构造 `Connection`，并把已校验路径放进 state，让第一次启动不再重复
/// 校验。host key 未信任时返回 [`HostKeyUnknownError`](super::HostKeyUnknownError)（需要先 [`scan_host_key`](super::scan_host_key) 再
/// [`accept_host_key`](super::accept_host_key)）。
///
/// TS: packages/env/src/ssh.ts#connectSsh
pub async fn connect_ssh(options: SshConnectOptions) -> Result<ConnectedSsh, SshFailure> {
    let remote = detect_platform_with_control(&options.target, &options.control).await?;
    let binary = options
        .binary
        .clone()
        .unwrap_or_else(|| daemon_for_target(&remote));
    let verified =
        deploy_daemon_with_control(&options.target, &remote, Some(&binary), &options.control)
            .await?;
    if let Some(on_log) = &options.on_log {
        for warning in &remote.warnings {
            on_log(&format!("{warning}\n"));
        }
    }
    let state = Arc::new(Mutex::new(SshState {
        remote: Some(remote.clone()),
        verified: Some(verified),
    }));
    Ok(ConnectedSsh {
        connection: connection_for(options, state),
        remote,
    })
}
