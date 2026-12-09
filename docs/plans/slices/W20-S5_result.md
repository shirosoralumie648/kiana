# W20-S5 验收结果

2026-12-03。任务书指定的五项验收命令均退出 `0`，包括 Windows MSVC 交叉编译检查。Nextest 共运行 142 项测试，全部通过。

## 整改结果

- **MEM-02 中文与中英混排记忆**。`feedback` 和 `project` 正文可混用 `原因`、`为什么`、`Why`、`如何应用`、`适用场景` 和 `How to apply`，支持全角与半角冒号、Markdown 列表及强调格式。非 ASCII 标题使用安全的 ASCII 词干和稳定的 8 位 SHA-256 摘要后缀，已占用的 ID 在存储锁内继续分配可用后缀。纯中文标题例如“数据库迁移测试规范”得到 `memory-8fc9d2d0`。召回按每个 CJK 字符约 1.75 token 估算，ASCII 按字母、数字、空白和标点分桶。首条超预算时按 UTF-8 字符边界缩短，并复核最终渲染文本的预算。中文检索去除常见口语停用词，保留否定词。
- **MEM-06 错误与管理文案**。索引和主题文件错误仅在有备份时显示备份路径。超额错误使用 KiB 和 MiB，明确列出拟提交大小、限制和超额量。抽取占锁、停用和退避提示给出相对时间或操作办法。必填正文错误附有中英文标签示例，审计记录提供相对时间的人读格式，同时保留原有结构化时间字段供程序读取。
- **MEM-07 索引留存顺序与类型标记**。`MEMORY.md` 先排当前有效的条目，再按加权活动时间、新旧顺序和稳定 ID 排序。活动时间优先取已有的更新时间或创建时间，无显式时间时取主题落盘后的文件修改时间。带 Git 或文件证据的条目获得一小时排序加权。索引仍受 200 行和 25,000 字节的上限约束，增加 `[user]`、`[project]`、`[feedback]`、`[reference]` 类型标记和截断后的查询提示。旧版无类型标记的索引行可读取。
- **MEM-08 召回可读性与脱敏回执**。库内的召回和快照摘要仅中和 `<memory-context>` 和 `<memory-summary>` 的边界标签，保留代码里的泛型、重定向、`&` 和引号。写入可在提交前预览脱敏，普通写入、批准编辑和遗忘返回实际替换次数、规则类别和提示，可通过 `kiana memory audit --json` 查验。Patch 还会在锁内复检拼接后的正文。后台抽取会在结果中给出脱敏提示，已有脱敏占位符原样保留。

## 验收记录

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-memory -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-memory --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-memory --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-memory --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

| 检查 | 最终退出码 | 结果 |
| --- | ---: | --- |
| 格式 | `0` | 通过 |
| Windows MSVC 交叉编译 | `0` | 通过 |
| 严格 Clippy | `0` | 无警告 |
| Nextest | `0` | 16 个测试二进制，142 项通过，0 项失败，0 项跳过 |
| 全仓架构检查 | `0` | Ratchet 和 Serde 均通过，扫描 2,122 个源码文件 |

首次完整测试以 `100` 退出，发现自动补写时间戳会改变旧条目的跨设备同步冲突裁决。索引排序现于主题落盘后读取文件修改时间，原有同步冲突测试及新增旧条目排序回归均已通过。执行初期的全仓架构检查曾因并行工作中的范围外文件超限而退出 `1`，最终执行通过。

## 适用范围

变更只涉及 `crates/kiana-memory/**` 和本报告。根目录清单、`Cargo.lock` 和本 crate 清单的校验值与执行前一致。Git 仅用于只读检查。生产和 wire 路径通过 Serde 检查。

`kiana-session` 的交互工具当前仍使用自己的成功文案，终端即时提示尚未消费库返回的结构化脱敏回执。该层的列表单位、审计文本和单独注入的摘要也由其自身格式化。以上入口均在任务书的可修改范围之外。

依据 [切片任务书](W20-S5_task.md)、[记忆审计](../../../reports/crate-pm-audit/kiana-memory.md) 和 [主 PRD §6.4、§15.4](../../specs/KIANA_MASTER_PRD_v2.md)。
