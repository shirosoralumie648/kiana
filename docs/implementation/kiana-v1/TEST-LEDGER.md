# Kiana v1 — Test Ledger

> **提交绑定说明（2026-11-11）**：`#2`–`#70` 运行于 V1 未提交工作树（指纹
> `c8aadf53…`），其内容已原样保存于检查点 `f902564`。自 V1.1 起，每条记录必须
> 绑定 commit/tree，并由 `gate-records/` 与 `scripts/check_gate_records.py` 校验。
> `#2`–`#70` 不构成 Gate PASS。

> 记录每条实际执行的构建/测试命令、退出码、耗时与关键输出。未执行的命令不得写入“通过”。

## 2026-11-10 基线核验

| # | 命令 | 退出码 | 结果 | 备注 |
|---:|---|---:|---|---|
| 1 | `git rev-parse HEAD` | 0 | `912471064eb65f99c6391d63cd0e09578148f8d3` | 与审计基线一致 |
| 2 | `git status --porcelain=v1 -uall` | 0 | 4 个未跟踪 Spec 文件 | 工作树无源码改动 |
| 3 | `sha256sum --quiet -c reports/architecture-audit/.audit-data/source-baseline.sha256` | 0 | 无输出（全部匹配） | 源码无漂移 |
| 4 | `rustc --version` / `cargo --version` / `cargo nextest --version` | 0 | 1.99.1 / 1.99.1 / 0.9.151 | 与审计环境一致 |
| 5 | `df -h .` / `du -sh target` | 0 | 可用 45G；target 56G | 全量 gate 前需确认 |

## 本轮实现测试（2026-11-10，I-01/I-02/I-04/I-05）

> 全部使用 `CARGO_BUILD_JOBS=4`，nextest `--test-threads 4`。耗时未逐项记录处记 `—`。

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 1 | I-01 | `cargo check -p kiana-core -p kiana-session-core` | 0 | — | 编译通过 |
| 2 | I-01 | `cargo nextest run -p kiana-session-core --test session_manager_file_operations` | 0 | 35/0/0 | loader 不写盘语义 + append 修复末尾换行 |
| 3 | I-01 | `cargo nextest run -p kiana-session-core --test session_manager_migration --test session_manager_save_entry --test session_manager_tree_traversal --test session_manager_build_context --test session_manager_context_edit --test session_manager_recovery --test session_manager_info_timestamp` | 0 | 83/0/0 | 同一轮聚合运行；回归无破坏 |
| 4 | I-01 | `cargo nextest run -p kiana-session-core --test session_atomic_write --test session_writer_lease` | 0 | 7/0/0 | 含真实子进程跨进程 Busy、失败 rewrite 字节不变、stale temp 回收、删除文件不复活 |
| 5 | I-02 | `cargo check -p kiana-session` | 0 | — | 编译通过 |
| 6 | I-02 | `cargo nextest run -p kiana-session --test execution` | 0 | 10/0/0 | claim liveness（pid+starttime）、legacy claim 接管、clean shutdown 不耗 attempt |
| 7 | I-02 | `cargo nextest run -p kiana-session --test recovery_ordering` | 0 | 1/0/0 | execution refusal 时拒绝 apply/续跑，会话文件字节不变 |
| 8 | I-02 | `cargo nextest run -p kiana-session --test replay_marker` | 0 | 1/0/0 | 预置 intent 不抑制重放；成功 replay 后标记只写一次 |
| 9 | I-02 | `cargo nextest run -p kiana-session --test continuity_wiring --test memory_wiring_integration --test context_report_wiring` | 0 | 18/0/0 | 聚合运行，含 memory 与 context report 回归 |
| 10 | I-04 | `cargo nextest run -p kiana-session --test memory_wiring_integration` | 0 | 3/0/0 | provider 请求副本含 memory overlay；跨 tool turn 恰好 1 份；未持久化 |
| 11 | I-04 | `cargo nextest run -p kiana-session --test request_policy_wiring` | 0 | 3/0/0 | 自定义 stream_fn 也经 session wrapper 应用 policy；内置路径不双应用 |
| 12 | I-05 | `cargo check -p kiana-rpc-print` | 0 | — | 编译通过 |
| 13 | I-05 | `cargo check -p kiana-coding-agent` | 0 | — | 编译通过 |
| 14 | I-05 | `cargo nextest run -p kiana-rpc-print --lib` | 0 | 51/0/0 | 首次运行 `durable_events_replay_from_log_and_sequence_continues` 240s 超时；根因为 `with_limits_and_log` 在 `if let` 条件内持锁导致 `restore_log` 自死锁，改为显式作用域后 11/11、全量 51/51 |
| 15 | I-05 | `cargo nextest run -p kiana-coding-agent --test args --test sdk_surface`（第一次） | 101 | 未执行 | 构建阶段 `No space left on device`（`/data` 0 可用），非测试失败 |
| 16 | I-05 | `cargo nextest run -p kiana-coding-agent --test args --test sdk_surface`（磁盘恢复后重跑） | 0 | 119/0/0 | args 118 + sdk_surface 1；`--serve` 默认关闭、权限参数解析回归通过 |

## 本轮实现测试（2026-11-10，I-03 Stage 1 安全地板）

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 17 | I-03 | `cargo check -p kiana-permissions -p kiana-tools -p kiana-session -p kiana-resources` | 0 | — | 编译通过 |
| 18 | I-03 | `cargo nextest run -p kiana-permissions --lib -E 'test(sensitive)'` | 0 | 5/0/0（新测试） | home 凭据目录、符号链接、`.env` 内外、`auth.json`、bypass |
| 19 | I-03 | `cargo nextest run -p kiana-permissions --test read_boundary` | 0 | 3/0/0 | 工作区外 `.env` 写入/shell 读取拒绝；区内放行；bypass 跳过 |
| 20 | I-03 | `cargo nextest run -p kiana-permissions` | 0 | 196/0/0 | 修复新测试的路径排序断言后全量通过 |
| 21 | I-03 | `cargo nextest run -p kiana-permissions -p kiana-resources` | 1 | 760/1/0 | 唯一失败为新增 `apply_patch_is_a_write_with_preparsed_paths` 的断言顺序（路径已排序）；已修复并在 #20 重跑；resources 全部通过 |
| 22 | I-03 | `cargo nextest run -p kiana-tools --test env_scrub` | 0 | 2/0/0 | 真实子进程注入敏感变量；普通变量与 `PATH` 保留 |
| 23 | I-03 | `cargo nextest run -p kiana-tools --test bash -E 'test(scrubs_sensitive)'` | 0 | 2/0/0 | 真实 bash 工具 spawn hook 中敏感变量已剥离 |
| 24 | I-03 | `cargo nextest run -p kiana-tools --test bash --test execution_policy_gate` | 0 | 43/0/0 | 环境与写策略回归 |
| 25 | I-03 | `cargo nextest run -p kiana-session --test mcp_annotations_permissions --test permissions_integration` | 0 | 22/0/0 | readOnlyHint 不再放行；其余权限语义不变 |
| 26 | I-03 | `cargo nextest run -p kiana-session --test security_floor` | 0 | 3/0/0 | 默认会话（无 engine）拒绝并审计；apply_patch 写策略；bypass opt-out |
| 27 | I-03 | `cargo nextest run -p kiana-session --test porting_e2e --test hooks_wiring --test loop_guard_wiring` | 0 | 33/0/0 | 工具路径回归 |
| 28 | I-03 | `cargo nextest run -p kiana-session --test memory_wiring_integration --test request_policy_wiring --test replay_marker --test subagent_runner --test subagent_stages` | 0 | 41/0/0 | 子代理权限/阶段路径回归 |
| 29 | I-03 | `cargo nextest run -p kiana-session --test subagent_work --test subagent_work_durable --test subagent_work_background` | 0 | 33/0/0 | Work/durable/background 回归 |
| 30 | I-03 | `cargo fmt --check -p kiana-permissions -p kiana-tools -p kiana-session -p kiana-resources` | 0 | — | 手动修正格式后通过 |
| 31 | I-03 | `cargo clippy -p kiana-permissions -p kiana-tools -p kiana-session --all-targets` | 0 | — | 仅有仓库既有警告；新代码无新增警告 |
| 32 | I-05 | `cargo nextest run -p kiana-coding-agent --test cli_smoke --test-threads 4` | 0 | 13/0/0 | 含新增 `--serve` 产品 E2E：真实二进制监听、`/healthz`、`/events/latest`、SIGINT 后 0 退出 |
| 33 | G0 全量 | `cargo build -p kiana-env && cargo nextest run --workspace --profile ci --test-threads 4` | 100 | 13638/1/394（3 flaky） | 耗时 1285.8s。唯一失败 `agent_session_prompt_extra::persistence_failure_rejects_the_prompt`：writer lease 锁文件 EACCES 未走 Node 文案；已修复。3 个 flaky 为 `agent_session_prompt` 的扩展命令/多工具/流式空闲用例，重试第 2 次通过 |
| 34 | I-01 | `cargo nextest run -p kiana-session-core --test-threads 4` | 0 | 272/0/0 | 租约错误映射修复后回归 |
| 35 | I-01 | `cargo nextest run -p kiana-session --test agent_session_prompt_extra --test-threads 4` | 0 | 13/0/0 | 全量回归唯一失败用例修复后通过 |


## 本轮实现测试（2026-11-10，W-01 task 工具垂直切片）

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 36 | W-01 | `cargo check -p kiana-session -p kiana-coding-agent` | 0 | — | task 工具/委派桥/Work 字段编译通过 |
| 37 | W-01 | `cargo nextest run -p kiana-session --test task_tool` | 0 | 3/0/0 | 默认不激活；模型可委派并在父会话记录 spawn/Work hash/parentTurn；background 明确报错；子代理工具表无 task |
| 38 | W-01 | `cargo nextest run -p kiana-session --test subagent_work --test subagent_work_durable --test subagent_work_background --test subagent_stages --test subagent_runner --test task_tool` | 0 | 71/0/0 | 含 profile 漂移恢复拒绝且不关闭原记录 |
| 39 | W-01 | `cargo nextest run -p kiana-session --lib` | 0 | 321/0/0 | profile hash 单测与既有库测试 |
| 40 | W-01 | `cargo nextest run -p kiana-session --test agent_session_prompt --test agent_session_prompt_extra --test continuity_wiring --test agent_session_dynamic_tools --test permissions_integration` | 0 | 61/0/0 | 工具注册/权限/continuity 回归 |
| 41 | W-01 | `cargo nextest run -p kiana-coding-agent --test sdk_surface` | 0 | 1/0/0 | Task/Work 类型可被 SDK 使用 |
| 42 | W-01 | `cargo fmt --check -p kiana-session -p kiana-coding-agent`；`cargo clippy ... --all-targets` | 0 | — | 格式通过；无新增警告 |

## 本轮实现测试（2026-11-10，W-04 验证门禁）

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 43 | W-04 | `cargo check -p kiana-session --tests`；`cargo check -p kiana-coding-agent --tests` | 0 | — | ReviewGate/WorkEvidence/verify_work 编译通过 |
| 44 | W-04 | `cargo nextest run -p kiana-session --test subagent_stages --test-threads 4` | 0 | 20/0/0 | 新增 error 阻断、warning 需确认、info 只记录、缺省 reviewer 只读（write 调用 not found 且不落盘）；显式 owner 仍可执行 bash |
| 45 | W-04 | `cargo nextest run -p kiana-session --lib -E 'test(subagent::result) or test(subagent::work) or test(acceptance::tests)'` | 0 | 67/0/0 | 原始证据有界保存、超限只留 hash、旧 evidence/WorkResult 解码、AcceptanceReport workdir |
| 46 | W-04 | `cargo nextest run -p kiana-session --lib -E 'test(agent_definition) or test(stages)'` | 0 | 42/0/0 | reviewer 只读定义、review gate 汇总、缺省 owner 规则 |
| 47 | W-04 | `cargo nextest run -p kiana-session --test verify_work --test-threads 4` | 0 | 6/0/0 | 落盘回读通过；篡改参数 Mismatch；缺原始输出/旧证据 Unverifiable；空证据不通过；Durable 账本重开复核通过 |
| 48 | W-04 | `cargo nextest run -p kiana-coding-agent --test sdk_surface` | 0 | 1/0/0 | Verify/ReviewGate 类型与 `verify_work` 可从 SDK 使用 |
| 49 | W-04 | `cargo fmt --check -p kiana-session -p kiana-coding-agent` | 0 | — | 手工按 rustfmt 建议修正后通过 |
| 50 | W-04 | `cargo nextest run -p kiana-session --test default_tools_setting --test regression_3592_no_builtin_tools --test-threads 4` | 0 | 23/0/0 | 全量首跑发现 3 例失败：W-01 新增 `task`（default_active=false）后，内建工具清单断言缺少 `task`；已更新期望列表并重跑通过 |
| 51 | W-04 | `cargo nextest run -p kiana-session --test-threads 4` | 0 | 935/0/5 | 修复后全 crate 回归；耗时 186.6s |
| 52 | G1 全量 | `cargo build -p kiana-env && cargo nextest run --workspace --profile ci --test-threads 4` | 0 | 13660/0/394 | 耗时 1231.9s；无失败、无需 flake 重试；覆盖 W-01/W-04 全部改动 |

## 本轮实现测试（2026-11-10，W-02 Work 作用域上下文）

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 53 | W-02 | `cargo nextest run -p kiana-session --lib -E 'test(work_context)' --test-threads 2` | 0 | 3/0/0 | focus 标记落盘回读（重启等价）、clear/损坏 fail-closed、请求摘要稳定且敏感 |
| 54 | W-02 | `cargo nextest run -p kiana-session --test work_context_projection --test-threads 2` | 0 | 3/0/0 | A→B→A：A 请求含 alpha canary、不含 B secret、时间线保留 B；无 active Work 全量投影；Work 状态 `<work-context>` 注入；revision 摘要 == 实际请求副本 |
| 55 | W-02 | `cargo check -p kiana-session -p kiana-coding-agent --tests`；`cargo fmt --check -p kiana-session -p kiana-coding-agent` | 0 | — | 编译与格式通过 |
| 56 | W-02 | `cargo nextest run -p kiana-session --test-threads 4` | 0 | 941/0/5 | 全 crate 回归；耗时 190.4s；新增 6 个 W-02 用例，无既有测试回归 |

## 本轮实现测试（2026-11-10，W-06 `/work` 产品命令）

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 57 | W-06 | `cargo nextest run -p kiana-session --test work_command --test panel_commands --test-threads 2` | 0 | 9/0/0 | 空账本、列表、use/clear、非法 id、用法错误、无账本会话；面板命令表含 `work` |
| 58 | W-06 | `cargo nextest run -p kiana-coding-agent --test cli_smoke -E 'test(print_mode_work_command)'` | 0 | 1/0/0 | 真实产品二进制：`/work list` 退出 0 且无 provider 请求；`/work bogus` 退出 1 |
| 59 | W-06 | 手工产品入口：`/data/cargo-target/debug/kiana --print "/work"` / `"/work use 1"` | 0/1 | — | 空状态退出 0；无账本时 `use` 返回 `Work ledger is not enabled for this session.` 并退出 1 |
| 60 | W-06 | `cargo fmt --check -p kiana-session -p kiana-interactive -p kiana-coding-agent` | 0 | — | 手工修正 import 顺序后通过 |
| 61 | W-06 | `cargo nextest run -p kiana-session -p kiana-interactive -p kiana-rpc-print -p kiana-coding-agent --test-threads 4` | 0 | 2527/0/34 | 四个产品 crate 全量回归；耗时 257.8s；无失败 |

## 本轮实现测试（2026-11-10，W-03 有界后台 Worker）

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 62 | W-03 | `cargo nextest run -p kiana-session --test background_concurrency --test-threads 1` | 0 | 2/0/0 | cap=2 时 3 个 Worker 的第 3 个为 `Queued`，释放许可后才 `Running`；每个 task 恰好一条通知；崩溃 Queued 记录 sweep 恰好一次 `Interrupted` |
| 63 | W-03 | `cargo nextest run -p kiana-session --test task_tool --test background --test background_concurrency --test background_durable --test-threads 4` | 0 | 26/0/0 | task 工具后台委派返回 work/task 身份并落定 Work；旧后台行为无回归 |
| 64 | W-03 | `cargo check -p kiana-session --tests`；`cargo fmt --check -p kiana-session` | 0 | — | 编译与格式通过 |
| 65 | W-03 | `cargo nextest run -p kiana-session --test-threads 4` | 0 | 946/0/5 | 全 crate 回归；耗时 193.3s；无失败 |

## 本轮实现测试（2026-11-11，W-05 Work/checkpoint 恢复）

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 66 | W-05 | `cargo nextest run -p kiana-session --test subagent_recovery --test-threads 1` | 0 | 3/0/0 | 悬挂 toolCall 合成失败结果、孤儿结果丢弃、完整配对不变 |
| 67 | W-05 | `cargo nextest run -p kiana-session --test checkpoint --test-threads 2` | 0 | 10/0/0 | 新增失败 checkpoint 不污染 per-turn 去重；既有 restore/ledger 用例通过 |
| 68 | W-05 | `cargo nextest run -p kiana-session --test panel_commands --test work_command --test-threads 1` | 0 | 10/0/0 | `/restore` 未启用 checkpoints、用法错误、确认参数；`/work` 回归 |
| 69 | W-05 | `cargo check -p kiana-interactive --tests`；`cargo fmt --check -p kiana-session -p kiana-interactive` | 0 | — | TUI `/restore` 路由与格式通过 |
| 70 | 最终全量 | `cargo nextest run --workspace --profile ci --test-threads 4` | 0 | 13677/0/394（1 flaky） | 耗时 1284.2s；唯一 flaky 为 `kiana-durable::codemode journals_results_that_finish_together_in_one_commit`，第 2 次重试通过（已知时序用例）；覆盖 W-02/W-03/W-05/W-06 全部改动 |

## V1.1 阻断修复测试（2026-11-11）

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 71 | F-02 Context | `cargo nextest run -p kiana-session --test work_context_projection --test-threads 2` | 0 | 4/0/0 | 新增 overflow 强制压缩：A 请求含 alpha、不含 B secret；revision digest 与实际请求一致；确认写入 compaction entry |
| 72 | F-04 Verification | `cargo nextest run -p kiana-session --test task_tool --test-threads 1` | 0 | 6/0/0 | 无 criteria 拒绝；Unverified 在 RequirePassed 下使 Work 失败；后台委派成功路径保留 |
| 73 | 回归 | `cargo nextest run -p kiana-session --test-threads 4` | 0 | 954/0/5 | 全 crate 回归；耗时 186.0s |

| 74 | F-05 Background | `cargo nextest run -p kiana-session --test background_concurrency --test task_tool --test-threads 1` | 0 | 8/0/0 | Queued/未 begin 的 work-backed attempt 以 `never_started` 收口；task 回归通过 |
| 75 | V1.1 | `cargo fmt --check -p kiana-session` | 0 | — | 手工应用 rustfmt 建议后通过 |

## V1.1 P0-SECURITY（S0-A..F）测试（2026-11-11）

> #76–#84 在 `508ed93`–`b1b3c8f` 的工作树上执行；#85–#86 在独立审查修复后的工作树上
> 执行。全量 workspace 运行必须绑定最终 commit/tree；在此之前这些记录不构成 Gate PASS。

| # | 工作项 | 命令 | 退出码 | 通过/失败/跳过 | 备注 |
|---:|---|---|---:|---|---|
| 76 | S0-A 权限决策 | `cargo nextest run -p kiana-permissions --test security_baseline` | 0 | 12/0/0 | 区内读写/简单执行 Allow；区外读写与 curl/python -c Ask；凭据地板 Deny；注入 `kiana_permission_paths` 不能隐藏真实路径 |
| 77 | S0-A 权限回归 | `cargo nextest run -p kiana-permissions` | 0 | 204/0/0 | 既有规则/审批/shell 分析全部通过 |
| 78 | S0-A/B/C/F 会话 | `cargo nextest run -p kiana-session --test security_baseline` | 0 | 8/0/0 | 默认引擎 Workspace；区外读无 UI fail-closed；区内读成功；区外写被阻断（含注入路径）；审批后命令受 bwrap 限制无法写 `$HOME`；扩展工具显式 deny 生效；destructive MCP 工具在默认会话 Ask→Deny |
| 79 | S0-D 环境 | `cargo nextest run -p kiana-tools --test env_scrub` | 0 | 3/0/0 | `execute_bash` 子进程看不到 `ACME_API_TOKEN`；普通变量与 PATH 保留 |
| 80 | S0-E 扩展桥 | `cargo nextest run -p kiana-extensions --lib` | 0 | 62/0/0 | `ctx.tools[i].execute` 前运行会话权限钩子；返回原因即拒绝 |
| 81 | 回归 | `cargo nextest run -p kiana-session` | 0 | 954/0/5 | 全 crate 回归；耗时 94.1s |
| 82 | 聚焦回归 | `cargo nextest run -p kiana-session --test permissions_integration --test agent_session_bash_persistence --test porting_e2e --test security_floor` | 0 | 49/0/0 | 既有权限/审批/沙箱语义无回归 |
| 83 | 格式 | `cargo fmt --check -p kiana-permissions -p kiana-tools -p kiana-session -p kiana-resources -p kiana-interactive -p kiana-coding-agent -p kiana-extensions` | 0 | — | 手工按 rustfmt 建议修正 |
| 84 | S0-A 产品入口 | `cargo nextest run -p kiana-coding-agent --test cli_smoke` | 0 | 15/0/0 | `/permissions` 默认报告 `mode: workspace`；`KIANA_PERMISSIONS=off` 报告 `mode: off` |
| 85 | 审查修复 | `cargo nextest run -p kiana-permissions -p kiana-session --lib --test security_baseline --test permissions_integration --test task_tool -p kiana-coding-agent --test cli_smoke` | 0 | 732/0/4 | 子代理模式偏序、拒绝审计、读路径严格化、CLI 帮助与 golden |
| 86 | 回归 | `cargo nextest run -p kiana-session` | 0 | 964/0/5 | 审查修复后全 crate 回归；耗时 94.1s。增量包含会话安全集成测试与 2 个子代理模式单测；精确总数以 #88 全量日志为准 |
| 87 | B3/args 回归 | `cargo nextest run -p kiana-coding-agent --test args --test cli_smoke -p kiana-session --lib --test security_baseline -p kiana-permissions --test security_baseline` | 0 | 827/0/4 | CLI 帮助 golden、无效模式文案、Workspace 子代理单测与安全基线全部通过 |
| 89 | P1 工作簿 | `cargo nextest run -p kiana-session --lib work_store` | 0 | 35/0/0 | v2 多 Run、owner、fork、state、v1 迁移、重启稳定性 |
| 90 | P1 命令 | `cargo nextest run -p kiana-session --test work_command` | 0 | 4/0/0 | create/status/runs/accept/fork/close/archive 全流程 |
| 91 | P1 委派 | `cargo nextest run -p kiana-session --test task_tool` | 0 | 7/0/0 | active Work 追加 Run，WorkId/workUid 稳定 |
| 92 | P1 resume | `cargo nextest run -p kiana-session --test subagent_work_durable` | 0 | 22/0/0 | resume 复用 WorkId、多 Run 追加、旧锚点链仍受保护 |
| 93 | 回归 | `cargo nextest run -p kiana-session` | 0 | 971/0/5 | P1 全量回归；耗时 94.1s |
| 94 | P1 全量 | `CARGO_BUILD_JOBS=4 cargo nextest run --workspace --profile ci --test-threads 4` | 0 | 13713/0/394（0 flaky） | commit `5929ad1`，tree `b958e01`，工作树干净；耗时 1209.4s；日志 `evidence/G0/full-workspace-p1-5929ad1.log` |
| 88 | G0 全量 | `CARGO_BUILD_JOBS=4 cargo nextest run --workspace --profile ci --test-threads 4` | 0 | 13705/0/394（5 flaky，均重试通过） | commit `0dac36c`，tree `71c4a33`，工作树干净；耗时 1249.8s；日志 `evidence/G0/full-workspace-0dac36c.log` |
| 95 | P2 作用域不变量 | `cargo nextest run -p kiana-session --test context_invariants` | 0 | 7/0/0 | WorkFocusRequired 零请求；显式 focus Applied；legacy on/off 与新建 Work 自动关闭；delegate Work 不触发；直接 dispatch 无 attestation → Missing；transform 篡改 → Mismatch 且零请求；显式降级 Degraded |
| 96 | P2 投影回归 | `cargo nextest run -p kiana-session --test work_context_projection` | 0 | 3/0/0 | digest 断言改用最终转换链 `convert_to_llm` + `wire_digest`；A→B→A 隔离与无 active Work 不变仍通过 |
| 97 | P2 回归 | `cargo nextest run -p kiana-session` | 0 | 986/0/5 | P2 全 crate 回归；耗时 104.4s |
| 98 | P2 产品入口 | `cargo nextest run -p kiana-coding-agent --test cli_smoke` | 0 | 15/0/0 | `/work` usage golden 含 `legacy on\|off`；print 模式零模型请求不变 |
| 99 | 格式 | `cargo fmt --check -p kiana-session -p kiana-coding-agent` | 0 | — | 提交 `9c85181` 前手工按 rustfmt 建议修正 |
| 100 | P2-A checkpoint | `cargo nextest run -p kiana-session --test work_checkpoint_isolation` | 0 | 2/0/0 | A 的摘要输入不含 B secret；A checkpoint 字段/covered 完整；无全局 compaction；B 看不到 A 摘要；回 A 以自己的 checkpoint 为基线；LegacyChat 仍写全局 compaction |
| 101 | P2-A 溢出回归 | `cargo nextest run -p kiana-session --test work_context_projection` | 0 | 4/0/0 | overflow 写 checkpoint；无全局 Compaction；A 事实保留、B 不泄漏；revision digest 与实际 payload 一致 |
| 102 | P2-B/C 定向 | `cargo nextest run -p kiana-session --test stream_fn_bypass --test task_tool` | 0 | 4+8/0/0 | 构造后替换被重包装；恢复会话 wrapper 不双重包装；直接 dispatch → Missing；非 faux 委派子代理 attestation 成功 |
| 103 | P2 回归 | `cargo nextest run -p kiana-session` | 0 | 993/0/5 | P2-A/B/C 全 crate 回归；耗时 105.1s |
| 104 | 压缩/核心 | `cargo nextest run -p kiana-compaction -p kiana-session-core` | 0 | 440/0/2 | prepare 重构、scoped prepare、checkpoint 事务与既有压缩语义无回归 |
| 105 | 事件契约 | `cargo nextest run -p kiana-ext-api` | 0 | 81/0/0 | `SessionCompactEvent.workCheckpointEntryId` 可选字段向后兼容 |
| 106 | P2 全量 | `CARGO_BUILD_JOBS=4 cargo nextest run --workspace --profile ci --test-threads 4` | 0 | 13734/0/394（0 flaky） | commit `7ed9c2c`，工作树干净；耗时 1269.6s；日志 `evidence/G2/full-workspace-p2-7ed9c2c.log`（sha256 `9cad3912…`） |
| 107 | P3 Broker 集成 | `cargo nextest run -p kiana-session --test approval_broker` | 0 | 4/0/0 | 批准→同一 Run 执行一次；拒绝→同一 Run Failed 且无副作用；过期→expired 决定 + Failed；pending 从持久条目可见并可被 recover_work 保留 |
| 108 | P3 Broker 单测 | `cargo nextest run -p kiana-session --lib approval_broker` | 0 | 2/0/0 | first-request/first-decision wins；派生过期；args digest 稳定且对参数敏感（JS 数字规则） |
| 109 | P3 回归 | `cargo nextest run -p kiana-session` | 0 | 999/0/5 | 全 crate 回归；耗时 107.2s |
| 110 | P3 下游 | `cargo nextest run -p kiana-interactive -p kiana-rpc-print -p kiana-coding-agent` | 0 | 1585/0/29 | /work 用法 golden、TUI/RPC 既有契约无回归 |
| 111 | P3 全量 | `CARGO_BUILD_JOBS=4 cargo nextest run --workspace --profile ci --test-threads 4` | 0 | 13740/0/394（0 flaky） | commit `8327be6`，工作树干净；耗时 1297.0s；日志 `evidence/G3/full-workspace-p3-8327be6.log`（sha256 `7f4b3dff…`） |

## 环境事件

- 2026-11-10：`/data/cargo-target` 194G 占满 `/data`（0 可用），`debug/deps` 180G、`incremental` 12G、残留 `.tmp*` 1.3G。全量 workspace 构建/测试在清理前不可执行。
- 2026-11-10：经用户授权，删除 11-08/11-09 的 deps 产物、全部 `incremental`、残留 `*.tmp*`；`/data` 可用从 0 恢复到 81G，保留 11-10 产物。