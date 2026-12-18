# ADR-017 沙箱平台支持与降级

- 状态：Accepted（阶段 A 默认裁定，2026-11-28）
- 范围：WP08 的平台后端、Seatbelt 临时目录与会话降级事件

## macOS 采用 Seatbelt

Kiana 用固定路径 `/usr/bin/sandbox-exec` 启动 Seatbelt。profile 对可写根应用允许规则，
并在其中保留 `.git`、`.kiana` 以及配置的只读子路径保护。显式选择的后端不可用时，
命令会被拒绝。会话和 Doctor 使用同一解析器报告后端与错误原因。

四份 SBPL 策略源自 Codex 的
`reference_project/codex/codex-rs/sandboxing/src/seatbelt_{base_policy,preferences_policy,read_only_platform_defaults,network_policy}.sbpl`，
按 Apache-2.0 许可使用。Kiana 在各文件头保留来源与许可声明。

## Windows 使用 WSL2

Kiana v1 没有原生 Windows 沙箱。需要 OS 隔离时，Windows 原生运行会拒绝执行，
Doctor 给出 WSL2 指引。在 WSL2 中运行 Linux 版 Kiana 可使用 Linux 后端。
显式选择 `--no-sandbox` 可以关闭 OS 隔离，权限层的约束继续生效。

## Seatbelt 使用共享 scratch

Seatbelt 允许写入共享的 `/private/tmp` 和 `/private/var/tmp`。这保留了工具对系统临时目录
的预期。其他进程仍可访问共享目录中其权限允许访问的文件，进程退出也不会自动清理它们。
相比 bubblewrap 的私有 tmpfs，这一选择提供的临时目录隔离较弱。私有 scratch 与
`TMPDIR` 注入留待后续版本。

## Linux 自动降级的可见性

自动选择仅在 bubblewrap 不可用且 Landlock 可用时降级。命令继续执行，进程打印一次
stderr 警告。Landlock 无法在可写根中保护只读子路径，也不覆盖 UDP、ICMP 和 Unix socket。

显式配置了 `sandbox.*` 或沙箱 CLI 参数的会话在降级时广播 `sandbox_degraded`。会话记住
上一次广播的负载，仅在负载变化时再次广播。未显式配置的会话只收到 stderr 警告。事件
属于运行时通知，会话 JSONL 格式保持原样。

[沙箱实现与配置参考](../reference/sandbox.md)
