# 源码注释审计

在仓库根目录运行下面的命令，检查 `crates/*/src/**/*.rs` 的 Rust 注释是否引用已删除的 crate。
发现引用时会输出位置并返回退出码 1。该命令不写入文件。

```sh
python3 scripts/comment_audit.py --check
```

运行 `python3 scripts/comment_audit.py` 可生成 TypeScript 移植说明的分类报告。输出中的
`report.md` 提供汇总，`scan.csv` 包含完整清单，`scan-A.csv` 和 `scan-D.csv` 提取需要复核的类别。
报告与 CSV 由当前工作树生成。

旧版迁移审计、人工审阅结果与补丁见[历史注释审计](../../archive/comment-audit/README.md)。
