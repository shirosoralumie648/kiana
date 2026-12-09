# W21-S1 `kiana-desktop-core` 整改结果

本切片落实 `PM-05`、`PM-06` 和 `PM-07`，五项验收均通过。[任务说明](W21-S1_task.md) · [crate 评审](../../../reports/crate-pm-audit/kiana-desktop-core.md) · [主 PRD §9.2、§15.4](../../specs/KIANA_MASTER_PRD_v2.md)

| 条目 | 实现 |
| --- | --- |
| `PM-05` | 主动取消映射为非错误的 `UiState::Empty` 和 `operation_cancelled`。已验签的同版本更新返回 `UpdateStageStatus::AlreadyUpToDate`，安装为空操作。默认未启用远控时返回 `remote_dispatch_disabled`。超长帧以 `E_LINE_TOO_LONG` 说明 8 MiB 限制，并且省略重同步动作和重试倒计时。 |
| `PM-06` | 桌面 Sidecar 使用 1、2、4、8 秒的指数退避，共 15 秒。连接持续正常 15 秒后恢复完整重试预算，已发现的退出或断连优先于稳定计时。测试模拟唤醒后连续四次不可用，以及五次稳定运行后分别断连。 |
| `PM-07` | 超长 stderr 行按 UTF-8 字符边界保留首尾摘要并标注截断。遇到跨越截断区的凭据时省略无法安全脱敏的摘要。总日志按完整记录淘汰，仍受 16 KiB 上限约束。脱敏保留中文分隔标点，移除代理 URL 中的账号和密码，同时保留主机及端口。 |

`SidecarConfig::restart_backoff` 的固定长度为四项。唤醒恢复由测试宿主模拟。Tauri 壳的取消适配器返回 `E_NOT_INITIALIZED`，同版本验签响应提供既有版本元数据。本切片验证核心 crate 的状态映射。

## 验收

每条 Cargo 命令使用 `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2`。

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-desktop-core -- --check` | `0` | 通过。 |
| `cargo clippy --locked -p kiana-desktop-core --all-targets -- -D warnings` | `0` | 零警告。 |
| `cargo nextest run --locked -p kiana-desktop-core --test-threads 4` | `0` | 60 项通过，0 失败，0 跳过。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `0` | 全工作区架构棘轮和 Serde 检查通过。 |
| `python3 scripts/check_cpo_redlines.py --check` | `0` | 全工作区核对通过，新增违规为 0。 |

用相同的扫描函数复核 `crates/kiana-desktop-core/src` 下 14 个 Rust 文件，架构棘轮、Serde 和 CPO 实际违规均为 0。运行前后，根目录的 `Cargo.toml`、`Cargo.lock`、`.config/arch-ratchet.json` 与 crate 的 `Cargo.toml` 哈希一致。写入范围为本 crate 的源码和测试以及本报告。
