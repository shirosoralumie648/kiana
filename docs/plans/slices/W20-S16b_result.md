# W20-S16b 结果报告

依据 `reports/crate-pm-audit/kiana-env-client.md` 和《KIANA_MASTER_PRD_v2》§15.4 的 `kiana-env-client` 条目完成 Stage 0 的三项整改。

| 条目 | 实现与回归覆盖 |
| --- | --- |
| PM-05 | OpenSSH 建连和握手默认使用 10 秒超时。首次 POSIX 探测遇到超时、认证失败、主机密钥拒绝、不可达或无法解析的探测输出时，直接返回故障。仅确认 Windows 兼容环境或已登录的远端 shell 明确报告缺少 `sh` 时，才切换到 PowerShell。测试核对失败时只调用一次 SSH，并覆盖缺少 `sh` 与 Git Bash 的回退路径。 |
| PM-06 | 启动、连接、探测、上传及命令超时诊断说明原因和操作上下文，并提供可复制的排查命令。诊断不拼接原始 SSH 输出、登录用户、身份文件、远端命令参数或握手令牌。保留结构化的主机密钥错误、SSH 退出码及命令超时错误码。 |
| PM-07 | `SshConnectOptions::control`、`detect_platform_with_control` 与 `deploy_daemon_with_control` 接受进度回调与 `CancellationToken`。探测、校验、上传、daemon 启动和握手就绪会报告相应阶段。POSIX 和 Windows 上传均按块报告写入本地 SSH 进程的原始二进制字节数，部署成功仍以远端校验为准。调用方可将 Ctrl-C 转发为令牌取消。测试覆盖探测和上传期间取消以及回收 SSH 子进程，并核对立即和惰性连接的阶段顺序。 |

## 验收

所有 Cargo 调用使用 `CARGO_INCREMENTAL=0`、空的 `RUSTC_WRAPPER`、`CARGO_TARGET_DIR=/data/cargo-target` 和 `CARGO_BUILD_JOBS=2`。Clippy 和 nextest 使用 `--locked`。

| 命令 | 退出码 | 实测结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-env-client -- --check` | 0 | 格式通过。 |
| `cargo clippy --locked -p kiana-env-client --all-targets -- -D warnings` | 0 | 全部目标通过。 |
| `cargo nextest run --locked -p kiana-env-client --test-threads 4` | 0 | 158 项通过。测试使用 `TMPDIR=/dev/shm`，避开本机 `/tmp/.git` 对文件清单夹具的影响。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 全仓两项检查通过。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 全仓新增违规 0 项。 |

使用同一检查器单独核查 `kiana-env-client` 的 41 个 Rust 源文件，ratchet、serde 与严格 CPO 各为 **0 项违规**。本机缺少 `sshd`，且未配置 `KIANA_ENV_SSH_HOST`，真实 SSH 测试按现有夹具条件提前返回。Windows 路径由测试替身覆盖。

全套测试复现了 PTY 取消确认超时。客户端原有的 2 秒确认期限与 daemon 的 2 秒进程退出宽限重叠，客户端现等待最多 4 秒，为 daemon 留出清理输出和回复的时间。SSH 探测与上传仍在收到令牌取消后立刻开始终止子进程。

## 路径核对

本次写入限于 `crates/kiana-env-client/` 的源代码、测试及本报告。根 `Cargo.toml`、`Cargo.lock`、该 crate 的 `Cargo.toml`、架构 ratchet 和 CPO 基线校验值在验收前后一致。Git 仅用于只读核查。
