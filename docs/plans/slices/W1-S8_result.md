已完成 W1-S8。原 `vm.rs` 按职责拆为 10 个文件，最长 524 行。原公开路径、VM 初始化顺序、错误文案和拆分前的本地修复均已保留。

任务书指定的 7 条验收命令全部通过。Nextest 339 项全部通过，rustfmt 差异数为 0，严格 Clippy 检查通过。补充的无默认特性编译和文档构建也已通过。

模块行数、重导出清单、修复核对及完整命令输出已写入 [W1-S8_result.md](/home/ctyun/code/kiana/docs/plans/slices/W1-S8_result.md)。