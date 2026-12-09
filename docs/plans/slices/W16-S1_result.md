# W16-S1 `kiana-permissions` 实施与验收报告

验收日期为 2026 年 12 月 3 日（北京时间）。实施前已完整阅读切片任务及两份指定审计材料，核对了 Cedar、ToolFence 和 OAP 对应章节。[切片任务](W16-S1_task.md) · [权限 crate 审计](../../../reports/crate-gap-audit/kiana-permissions.md) · [前沿资料审计](../../../reports/crate-gap-audit/01-frontier-papers-and-new-repos.md)

## 权限引擎

- **PERM-001 · POSIX**。Heredoc 扫描按顺序消费多个正文，识别 `sh -s`、`bash -s` 后的位置参数和跨行管道，使会执行的正文进入限制规则与灾难性命令检查。对间接执行器、进程替换和 Zsh 展开等无法证明安全的语法，分析标记为 `Unknown`，普通 Allow、精确 Allow、会话批准和 Workspace 的默认决策均无法自动放行。`find` 输出谓词的显式目标进入写路径检查。[Heredoc 扫描](../../../crates/kiana-permissions/src/command/heredoc.rs) · [Shell 分析](../../../crates/kiana-permissions/src/shell.rs)
- **PERM-002 · PowerShell**。按 PowerShell 的引号、反引号、块注释和语句终止符分词，未闭合的块注释标记为 `Unknown`。灾难性检查与限制规则按当前命令或嵌套脚本的方言分段。解释器名称先规范化大小写和 `.exe`、`.cmd`、`.bat`、`.com` 后缀，再识别脚本参数。`Invoke-Expression`、`iex`、调用运算符及不透明的编码脚本均有防护。已知文件和网络 cmdlet 提供类型化路径或主机，原生命令按 PowerShell 解析后的参数采集读路径。[PowerShell 分词](../../../crates/kiana-permissions/src/shell/powershell.rs) · [灾难性检查](../../../crates/kiana-permissions/src/command/destructive.rs)
- **PERM-003 · ADR-005 与路径、域名**。`PermissionEngine::evaluate` 在任何规则和批准之前执行安全地板，按托管设置调整后的实际模式决定是否跳过，并继续公开 `request_floor_denial` 供外部调用。路径检查识别四种长文件选项、分离及粘连短选项。文件清单及切换目录后的相对访问无法静态确定范围时，标记分析不完整。Shell 的域名限制识别无协议 URL、`--url` 值、混合大小写和 IPv6。[引擎顺序](../../../crates/kiana-permissions/src/policy/evaluate.rs) · [读参数](../../../crates/kiana-permissions/src/command/read_arguments.rs) · [网络目标](../../../crates/kiana-permissions/src/command/network.rs) · [curl 手册](https://curl.se/docs/manpage.html)
- **PERM-004 / PERM-005 · 只读与审批**。按命令识别安全标志及其取值，区分搜索模式、glob 值和文件操作数。`grep "/api/v1" src/` 可在只读模式执行，带明确路径的可执行文件仍按已配置前缀匹配，标志检查可识别 Windows 分隔符和 `.exe`。单一可信的字面内联脚本通过 `PermissionRule::exact_argv_for` 生成可重新加载的 `Approved(ExactArgv)`，编辑脚本内容后须重新申请。持久审批仅对显式列出的低风险子命令建议前缀规则。[只读规则](../../../crates/kiana-permissions/src/read_only.rs) · [审批规则](../../../crates/kiana-permissions/src/approval.rs)

## 独立授权模块

| 模块 | 生产行 / 上限 | 实现与验证重点 |
| --- | ---: | --- |
| [`cedar_engine.rs`](../../../crates/kiana-permissions/src/cedar_engine.rs) | 154 / 320 | 用 `Principal`、`Action`、`Resource`、`Context` 求值，支持 `LeadAgent`、`Subagent`、`McpServer`、`Extension`。托管 `forbid` 独立求值并优先返回，普通 `permit` 和策略 ID 碰撞无法覆盖托管拒绝，求值错误返回拒绝。 |
| [`tool_fence.rs`](../../../crates/kiana-permissions/src/tool_fence.rs) | 267 / 320 | 每个任务使用宿主固定的工具效果和敏感键。调用校验敏感值及其 `UserAttested` 或指定工具和字段的 `ToolDerived` 来源，拒绝 `Untrusted`。预算的 `free`、`held` 在同一把锁内更新，未提交的预留可释放，核销后不能重复消费同一预留。工具输出仅能提供数据，账本没有从输出增发能力的入口。 |
| [`oap_passport.rs`](../../../crates/kiana-permissions/src/oap_passport.rs) | 260 / 260 | 护照包含代理 ID、状态和保障级别。委派不提升保障级别，祖先暂停或吊销会限制后代。签名数据绑定权限判定和调用摘要，通过 `stringify_canonical_lexical` 生成，使用 Ed25519 签名并以宿主信任公钥严格验签。 |

三个模块以 `kiana-permissions` 的公共 API 交付。生产工具分发端接入、宿主身份与参数溯源认证、签名密钥管理属于调用方范围。既有权限引擎运行路径已接入本切片的 Shell、路径、域名和审批修复。

## 回归覆盖与范围

- [`security_redteam.rs`](../../../crates/kiana-permissions/tests/security_redteam.rs) 及其子模块共 17 项集成测试。覆盖 POSIX 和 PowerShell 规则、Workspace 与会话批准、凭据地板、路径和域名、审批规则重载、Cedar `forbid` 优先及失败关闭、ToolFence 参数来源与并发预算、OAP 委派衰减和篡改拒绝。Shell 红队样例只作为解析和权限评估输入。PowerShell 测试验证 Rust 解析和决策，运行环境为 Linux，未做 Windows 真机验收。
- 修改范围为 `crates/kiana-permissions` 与本报告。根 `Cargo.toml` 和 `Cargo.lock` 已有工作区差异，两文件的实施前后 SHA-256 一致。全程仅使用只读 Git 查询，沿用 crate 中预置的依赖和架构基线。

## 验收命令与实际输出

统一环境变量为 `CARGO_INCREMENTAL=1`、`RUSTC_WRAPPER=`、`CARGO_TARGET_DIR=/data/cargo-target`、`CARGO_BUILD_JOBS=4`。

| 命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-permissions -- --check` | 0 | 标准输出与标准错误均为空。 |
| `cargo check -p kiana-permissions --all-targets` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.98s``，无警告。 |
| `cargo clippy -p kiana-permissions --lib --bins --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.32s``，无警告。 |
| `cargo nextest run -p kiana-permissions --test-threads 4` | 0 | `Summary [   1.246s] 299 tests run: 299 passed, 0 skipped`。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 最新复跑扫描 1,941 个源码文件。Serde 通过，Ratchet 报告 `kiana-compaction` 的两个文件超出基线。 |

全仓架构检查的最新复跑输出

```text
[FAIL] ratchet (scanned_files=1941, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-compaction/src/compaction/cut_point.rs: prod_lines 398 exceeds limit 381
  crates/kiana-compaction/src/compaction/cut_point.rs: max_fn_lines 128 exceeds limit 126
  crates/kiana-compaction/src/compaction/mod.rs: prod_lines 57 exceeds limit 56
  crates/kiana-compaction/src/compaction/mod.rs: inline_test_lines 325 exceeds limit 319
[PASS] serde (scanned_files=1941)
Architecture checks: FAIL (1/2)
```

验收过程中，全仓架构检查曾在扫描 1,937 个文件的工作区状态返回 `PASS (2/2)`。最新工作区的失败项全部位于本切片禁止修改的 `kiana-compaction`。对最终 `kiana-permissions/src` 的 39 个 Rust 文件运行同一脚本的 Ratchet 与 Serde 检查函数，两个错误列表均为空。`request.rs` 为 426 生产行及 141 行最长函数，`approval.rs` 为 192 生产行及 69 行最长函数，均满足既有基线。

首轮 Nextest 发现一项旧 IPv6 断言仍预期错误主机，以及一项新读路径采集把输出重定向目标误计为读路径。更新 IPv6 断言并修复读写分类后，最终 Nextest 全部通过。

原始日志位于 `/tmp/kiana-w16-s1-acceptance.9ion5G9L/`。最新全仓架构日志为 `architecture-final.log`。
