已将 `alt_screen.rs` 纯结构拆分为 13 个文件，最长 599 行。逐块比对确认业务逻辑与原有公开路径保持一致。中文结果报告已写入 [W1-S6_result.md](/home/ctyun/code/kiana/docs/plans/slices/W1-S6_result.md)，包含模块行数、重导出清单、可见性变更和全部 7 条验收命令的原始输出。

`cargo check` 通过，194 项集成测试和 164 项库测试全部通过，rustfmt 差异为 0。严格 Clippy 未通过，6 条诊断均位于任务范围外。用拆分前源码复跑，诊断内容和位置完全一致。