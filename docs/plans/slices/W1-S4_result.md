已完成 W1-S4 的骨架清理。按任务书列出的路径逐一核对，实际删除 32 个 Rust 文件，其中 5 个目录入口仅声明空子模块。`kiana-chord` 保留 14 个顶层模块。

任务书指定的 8 条验收命令全部通过，日志中无警告。默认配置通过 232 项测试，`sqlite-node` 配置通过 262 项，doctest 成功退出并运行 0 项。

补充文档构建发现 `index.rs` 中有 8 条失效链接。该文件超出本次编辑范围，问题已记录。完整删除清单和原始验收输出见 [W1-S4_result.md](/home/ctyun/code/kiana/docs/plans/slices/W1-S4_result.md)。