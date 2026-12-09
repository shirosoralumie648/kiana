# W14-S7 验收报告

## 范围

已完整阅读切片任务、`reports/crate-gap-audit/kiana-memory.md` 和 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`，并核对本地 Momento `2606.00832` 原文中关于过期状态误估与实时复核的分析。实现和测试位于 `crates/kiana-memory`，交付记录为本报告。`Cargo.toml` 与 `Cargo.lock` 指工作区根目录中的文件，两者的 SHA-256 在验收前后相同。Git 操作为只读检查。

## 实现与回归覆盖

| 条目 | 实现 | 回归覆盖 |
| --- | --- | --- |
| MEM-001 | 选择器默认超时改为 2,500 ms。`RecallConfig::provider_timeout` 继续支持覆盖。本地回退按 Unicode 字母数字分词，对 CJK 使用单字和相邻双字，使用 BM25 对标题、描述、相对路径与正文排序。 | 纯中文与中英混合用例分别要求命中 2/2 相关条目，覆盖仅正文匹配及共享汉字的干扰条目。另测试单字、日文、韩文、带重音的拉丁词，以及 900 ms 的选择器响应。 |
| MEM-003 | frontmatter v2 增加创建和更新时间、事实有效期、替代关系、易变性和状态锚点。v1 默认 `Static`。普通替换和补丁保留 v2 元数据。显式有效期采用左闭右开区间，召回过滤未生效、已到期和已被替代的条目。 | 测试 v1 七字段读写字节相同、v2 全字段往返、有效期边界及替换后保留锚点和有效时间。 |
| MEM-003 / Momento | `check_state_anchors` 确定性比较 Git HEAD 和文件 SHA-256。实际召回读取工作区状态，Git 查询为只读，文件哈希限于工作区内可读的常规文件。比较不匹配或拿不到已声明的观测值时，条目设置 `requires_reverification = true`，并输出 `[STALE: anchored state changed — re-verify via <tool>]`。工作区可显式设置，标准项目记忆目录可用于自动推断。 | 分别覆盖 HEAD 不同、哈希不同、观测缺失。正常召回入口验证文件变化前后的标志和警示文本。 |
| MEM-002 | 同步路径识别依据本机绝对路径特征。入站同步与访客提议审批经 `MemoryService` 的权限门禁和审计日志提交，写入仍校验固定摘要与本机状态。同步排序优先使用 v2 记录时间，v1 使用文件修改时间。 | 覆盖普通中文斜杠、命令、API 路径和 URL，以及应拦截的 Unix、Windows、UNC 路径。覆盖拒绝及重试审计、单条同步冲突和记录时间优先级。 |
| MEM-004 | 抽取状态 v2 按会话和修改时间记录成功进度及当日失败次数。单会话读取、抽取、整合或落盘失败后继续处理同批会话。新版全局水位用于报告，v1 迁移保留固定截止点。 | 覆盖坏会话之后的健康会话写入、失败重试上限及修订重置、活跃会话延后处理和 v1 状态迁移。 |
| MEM-005 | `load_snapshot()` 保留原索引截断警告。旧警告或重渲染丢项都会设置 `truncated`。坏主题文件单独隔离，原 ID 受保护，索引重建报告跳过原因，其他条目仍可读写。 | 覆盖历史警告、较低限额导致的二次截断、超长警告和坏主题文件隔离。 |
| MEM-006 | `MemorySnapshot` 包含 `memory_summary.md` 的正文。`prompt_context()` 为静态提示词提供索引和经过转义的摘要。会话期间快照冻结，压缩后重新加载，只有摘要变化时也会报告变化。 | 覆盖摘要新增、保持不变、删除、围栏转义和索引修订号不变时的刷新。 |

## 验收命令与输出

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

六条命令均已执行，退出码均为 `0`。Rust 工具链为 `rustc 1.99.1`，nextest 为 `0.9.151`。

| 命令 | 退出码 | 实际输出摘录 |
| --- | ---: | --- |
| `cargo fmt -p kiana-memory -- --check` | 0 | 无输出 |
| `cargo check -p kiana-memory --all-targets` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 43.22s`` |
| `cargo check -p kiana-memory --target x86_64-pc-windows-msvc` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 20.12s`` |
| `cargo clippy -p kiana-memory --lib --bins --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 14.18s`` |
| `cargo nextest run -p kiana-memory --test-threads 4` | 0 | `Starting 123 tests across 14 binaries`<br>`Summary [   3.690s] 123 tests run: 123 passed, 0 skipped` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | `[PASS] ratchet (scanned_files=1882, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)`<br>`[PASS] serde (scanned_files=1882)`<br>`Architecture checks: PASS (2/2)` |

Nextest 运行 ID 为 `f21ba3a1-2070-4d75-adfd-87d28b3e57e1`。完整终端输出位于 `/tmp/kiana-w14-s7-verification/`，包括 `fmt.log`、`all-targets.log`、`windows.log`、`clippy.log`、`nextest.log` 和 `architecture.log`。Cargo 日志中的构建目录锁等待均已解除。`git diff --check` 也通过。

## 交付边界

- 中文召回率 100% 指切片回归数据中的相关条目命中率，样本包含两条纯中文目标记忆与两条中英混合目标记忆。
- `kiana-session` 仍有逐轮拼接摘要的调用代码。此次交付覆盖 `kiana-memory` 的静态快照及提示词接口，产品会话中的重复注入与 token 开销仍待会话层接线解决。
- 状态锚点检查覆盖本次召回并向调用方提供再验证标志。宿主工具权限层的动作拦截由宿主集成负责。
- v1 抽取状态只有全局水位。迁移保留既有截止点，升级前已被水位越过的会话无法从该状态找回。
