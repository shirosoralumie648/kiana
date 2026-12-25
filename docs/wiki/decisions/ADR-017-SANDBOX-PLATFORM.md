# ADR-017 沙箱平台支持与降级

- 状态：Accepted（阶段 A 默认裁定，2026-11-28）
- 范围：WP08 的平台后端、Seatbelt 临时目录与会话降级事件
- 最后核对：2026-12-23（源码核对）

## macOS 采用 Seatbelt

Kiana 用固定路径 `/usr/bin/sandbox-exec` 启动 Seatbelt。profile 对可写根应用允许规则，
并在其中保留 `.git`、`.kiana` 以及配置的只读子路径保护。显式选择的后端不可用时，
命令会被拒绝。会话和 Doctor 使用同一解析器报告后端与错误原因。

四份 SBPL 策略源自 Codex 的
`reference_project/codex/codex-rs/sandboxing/src/seatbelt_{base_policy,preferences_policy,read_only_platform_defaults,network_policy}.sbpl`，
按 Apache-2.0 许可使用。Kiana 在各文件头保留来源与许可声明。

## Windows 使用 WSL2

Windows relay 通过 Job Object 监督子进程生命周期和退出状态。原生 Windows 在需要 OS 沙箱时拒绝执行，
Doctor 给出 WSL2 指引。WSL1 拒绝需要隔离的启动。WSL2 使用 Linux 后端，并限制访问宿主互操作和 WSLg
的受保护挂载。权限引擎独立执行其规则。

## Seatbelt 使用会话私有 scratch

最初方案曾开放共享的 `/private/tmp` 与 `/private/var/tmp`。当前 Seatbelt 管理器在 `/private/tmp` 懒创建
`.kiana-sandbox-XXXXXX` 会话私有目录，使用 `TMPDIR`、`TMP`、`TEMP` 告知子进程，释放时尝试移除。
共享临时根受读写与连接规则约束，适用的工作目录和授权根保有各自的规则。实现见
[私有临时目录](../../../crates/kiana-sandbox/src/seatbelt/scratch.rs)与
[Seatbelt profile](../../../crates/kiana-sandbox/src/seatbelt/profile.rs)。

## Linux 自动降级的可见性

自动选择仅在 bubblewrap 不可用且 Landlock 可用时降级。沙箱状态报告列出原后端、当前后端和
可写根内失去只读保护的子路径。Landlock 共享宿主挂载与 PID 命名空间。其网络规则覆盖 TCP，
禁网策略另有 seccomp 限制。

显式配置了 `sandbox.*` 或沙箱 CLI 参数的会话在降级时广播 `sandbox_degraded`。会话记住
上一次广播的负载，仅在负载变化时再次广播。事件属于运行时通知，会话 JSONL 格式保持原样。

[沙箱实现与配置参考](../reference/sandbox.md)
