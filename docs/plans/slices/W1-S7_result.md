已完成 W1-S7 结构拆分。`client.rs` 现由模块入口、8 个生产子模块和 1 个测试模块组成，最长文件 584 行。原有公开路径、签名和业务逻辑均保留。中文报告包含行数表、重导出清单和六条验收命令的完整原始输出。[W1-S7_result.md](/home/ctyun/code/kiana/docs/plans/slices/W1-S7_result.md)

- 全目标编译无警告，格式检查通过。
- 严格 Clippy 因 `PromptRole::from_str` 的既有 lint 报错。补跑时仅放行该项 lint，检查通过。
- Nextest 原样运行 314 项，299 项通过。15 项 OAuth 回调测试因沙箱拒绝本地套接字而失败，仍待主控本机复验。仅筛除这 15 项后补跑，299 项全部通过。