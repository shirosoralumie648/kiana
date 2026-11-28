# Kiana Integration Hardening — 第三轮纠偏实施记录

- 基线：`2928e75`（分支 `v1.1-baseline`），实施分支 `integration-hardening`
- 状态：**实现完成度与认证状态分开记录。** `FIXED` 只表示源码改动与定向测试存在；
  `VERIFIED` 还需要真实产品 E2E 与独立 Reviewer。没有 `VERIFIED` 的条目不得进入
  Gate PASS。
- 本文件是执行账本，不是交付声明。未执行的验证写 `UNVERIFIED`。

## 0. 基线与方法

| 项 | 值 |
|---|---|
| 评审基线 commit | `2928e75` |
| 实际 HEAD（开始时） | `2928e75` |
| 工作区状态 | clean |
| 实施分支 | `integration-hardening`（本地，不 push） |
| 构建盘 | `/data/cargo-target`，开始时剩余 19G |
| 资源约束 | 16 核 / 32GB；Cargo jobs=4，nextest threads≤4；未并行全量构建 |

验证方法：

1. **源码核查**：入口 → 权限/状态判定 → 持久化，给出 `file:line` 调用链。
2. **独立反证**：5 个只读核查组 + 5 个独立反证 Agent（Workflow
   `kiana-hardening-verify`），逐条尝试推翻结论。反证结果见 §5。
3. **产品验证**：真实 `kiana` 二进制 + 本地确定性 OpenAI-compatible mock provider；
   进程内测试不替代产品 E2E。
4. **Gate**：只有绑定当前 `HEAD` tree、由受控 CI 执行器产生、并附哈希证据的记录
   才可能认证 PASS。本地 JSON 只是一份声明。

## 1. 问题状态总表

| ID | 评审结论 | 源码核实 | 实现 | 产品验证 | 独立审查 |
|---|---|---|---|---|---|
| SEC-01 | Extension/MCP 授权可绕过 | 成立：默认策略 Allow、子代理嵌套调用回父表、`base_tools_override` 伪装内建、`create*Tool` 绕过工具池 | **FIXED（SEC-01-05/06/07）**：扩展工具默认 Ask；网络工具归 Network；Allow 不能覆盖危险/动态 shell；override 非内建；子代理 `ctx.executeTool`/`ctx.tools[i].execute`/`create*Tool` 全部落到发起者 dispatcher；交互/RPC user_bash 前置检查 | **VERIFIED（E2E-C、E2E-NESTED）**；定向 23 passed；全量见 §3.1 / G0 | 本轮独立 Review（见 `INDEPENDENT-REVIEW.md` §6） |
| SEC-02 | Shell 动态资源访问无边界 | 成立：`$VAR` 不进入 `analysis_incomplete`，Allow/「总是允许」可放行；默认无沙箱 | **FIXED**：动态展开 → incomplete；Allow/Approved 失效；测试 3 条 | 未做隔离/审批 E2E | 待复核 |
| CTX-01 | 零 Run Work 丢失 Header | 成立 | **FIXED**：header 读取 + `source=user_data` 附件 | **VERIFIED（E2E-A）** | 反证未推翻 |
| CTX-02 | 恢复附件未按 Work Scope 隔离 | 成立（read_state 会话级、skills/deltas 全 branch、plan 会话级、pending 单槽） | **FIXED**：按 scoped entries 过滤 + pending 归属；Memory 仍未隔离 | 未做强制压缩产品 E2E | 反证未推翻 |
| CTX-03 | 低信任内容提升为 system | 成立（recovery + hook 都是 System） | **FIXED**：两者改 user，附 source/trust | 未做注入 E2E | 反证未推翻 |
| WORK-01 | Fork 身份/runs 未重绑 | 成立（runs 保留旧 work_id/owner） | **FIXED**：fork 时重绑并清 resume anchor；fork_reference/import 仍未实现 | 未做 fork 产品 E2E | 反证为 partially |
| VER-01 | `/work accept` 无证据直接 Accepted | 成立 | **FIXED**：统一 Verification Gate + `UserAcceptedUnverified` | **VERIFIED（E2E-D）** | 反证未推翻 |
| VER-02 | `/work verify` 缺失 | 成立 | **FIXED**：CLI/SDK/RPC 同一语义 | **VERIFIED（E2E-D，CLI）** | 反证未推翻 |
| APR-01 | Worker Ask 未接产品审批入口 | 成立（默认 Headless、无 Interactive 生产者、RPC 无通道） | **PARTIAL**：RPC `work.approvals/approve/deny` 已接通；默认 task 仍 Headless | 未做审批产品 E2E | 反证 refuted 了「RPC 无通道」 |
| APR-02 | 执行前后持久化/重启对账缺失 | 成立 | **PARTIAL**：dispatch/result/outcome_unknown + 全绑定重校验 + `NeedsManualReconciliation`；跨存储窗口仍在 | 单测通过；SIGKILL E2E 未执行 | 待复核 |
| GATE | PASS 未绑定当前 tree；CI 不跑测试 | 成立 | **FIXED**：checker 绑定 HEAD、本地 PASS 降级、CI 编译+定向测试+产品 E2E | 本地 checker 通过；CI 未执行 | 反证确认 |
| DEFAULT | 核心能力依赖隐藏开关 | 成立（`KIANA_CONTINUITY`） | **UNCHANGED**：默认仍关闭；settings `continuity` 是产品开关 | 未改默认 | 反证确认 |
| LICENSE | 根许可缺失 | 成立 | **FIXED**：`LICENSE` + `NOTICE` + README 章节 | 文档检查 | — |

**结论：** 10 项 P1 中，8 项有源码修复，3 项有真实二进制产品证据（CTX-01、
VER-01、VER-02）；SEC-01 复核后部分不成立；APR-01/02 与 DEFAULT 仍是部分完成。
不得把本表读成「全部 Fixed = 全部已验证」。

## 2. 修复详情

### SEC-01：Extension / MCP 授权

- dispatch 链路核实：主循环、`ctx.tools[i].execute`、`create*Tool().execute`、
  `ctx.executeTool`、`execute_bash`/RPC、subagent worker 都经过
  `PermissionEngine`；不存在“模型工具调用完全绕过引擎”的产品入口。
- 真实缺口在**默认策略**：`Workspace` 模式把 `ActionKind::Other` 直接 Allow，
  而非 MCP 扩展工具与 `web_fetch`/`web_search` 都落在这个分类。修复：
  - `crates/kiana-permissions/src/request.rs`：`web_fetch`/`web_search` 映射为
    `ActionKind::Network`（同名伪装只会更严）；
  - `crates/kiana-permissions/src/policy.rs`：`ActionKind::Other` 只放行
    `request.builtin`；扩展/SDK 工具默认 Ask；
  - `allow_rule_blocked`：Allow 型 `Tool`/`CommandPrefix`/`PathPrefix`/
    `ExactCommand`/`Wildcard`/`Approved` 规则不能覆盖 `analysis_incomplete`、
    网络、危险命令、内联解释器脚本与不可信 shell 分析。
- 测试：`crates/kiana-permissions/tests/extension_authz.rs`（4 条）与
  `dynamic_shell_access.rs`（5 条）。
- 扩展 `user_bash` 返回 `Result` 时曾经跳过权限；RPC `bash` 与交互式 `!cmd`
  都在发出事件前调用 `bash_permission_refusal`，`execute_bash` 在执行前对
  `shellCommandPrefix + command` 再检查一次（`rpc_mode.rs` /
  `bash_compact.rs` / `agent_session.rs`）。
- **SEC-01-05（已完成）**：`base_tools_override` 的工具名进入
  `custom_tool_names`，`tool_is_builtin` 不再按名字授予内建特权；
  `base_tools_override_authz` 覆盖 override `read` 被拒绝、内建 `read` 正常。
- **SEC-01-06（已完成）**：子代理执行工具期间安装 `NESTED_TOOL_SCOPE`；
  `ctx.executeTool`、`ctx.tools[i].execute`、`create*Tool().execute` 都在最终
  执行边界优先使用发起者的 `NestedToolDispatcher`（子代理工具池 +
  `tools`/`disallowedTools` + 子代理权限上下文）。task-local 在
  `spawn_local` 派生点捕获并恢复（`SessionThreadToolExecute`、
  `JsCallback::call_async_send`、`start_execute_tool`、
  `virtual_modules::start_tool_execute`）。
- **SEC-01-07（已完成）**：交互式 `!cmd` 与 RPC `bash` 的 user_bash 前检查。
- 子代理认证：子 Agent 继承父 `getApiKey` 解析器，并复用会话构造时的原始流函数
  （ModelRuntime 鉴权），修复真实 provider 下 `No API key for provider` 与
  鉴权旁路。
- 产品证据：`E2E-C`（RPC 审批 Allow/Reject）与 `E2E-NESTED`（子代理内
  `ctx.executeTool` + `createBashTool` 双路拒绝）见 §3。

### SEC-02：动态 Shell 访问

- `crates/kiana-permissions/src/shell.rs`：新增 `has_dynamic_expansion`：未转义的
  `$VAR`/`${VAR}`/`$1`/`$'…'`/`$(` 以及 `xargs`/`eval`/`exec` 词级检测。
- `crates/kiana-permissions/src/request.rs:140`：动态展开置
  `analysis_incomplete = true`。
- `crates/kiana-permissions/src/policy.rs`：Allow 型 `Tool` 规则与 `Approved`
  （「总是允许」）规则在 `analysis_incomplete` 时不再匹配；默认模式回落到 Ask，
  headless 子代理层把 Ask 转 Deny。
- 测试：`crates/kiana-permissions/tests/dynamic_shell_access.rs`（5 条）：
  `cat $KUBECONFIG`、`${...}`、`$(...)`、反引号、`xargs`、`eval`、`bash -c`、
  `python script.py`、`python -c`、`perl -e`、`find -exec`、`node -e` 均 Ask；
  静态命令仍可用 Allow；单引号内 `$` 不误报；Allow 规则不能覆盖网络/危险命令。
- **残余风险**：`KIANA_SANDBOX_POLICY` 未设置时 bash 仍无进程级沙箱；动态访问现在
  每次都要求审批，但这不等于文件系统隔离。默认启用沙箱需要同时解决 bwrap 在 CI/
  容器中的可用性与 read 隔离（bwrap 只读绑定 `/` 仍能读 `~/.ssh`），本轮未做。

### CTX-01：零 Run Work Header

- `crates/kiana-session/src/work_context.rs`：新增 `work_header_attachment` 与
  `work_context_attachment_with_header`，包含 objective、constraints、acceptance、
  `source="user_data"`；保留旧函数兼容。
- `crates/kiana-session/src/agent_session.rs::attach_active_work_context`：先读
  `load_work` header，再读当前 Run；零 Run 时只注入 header。
- 测试：`crates/kiana-session/tests/work_zero_run_header.rs`；E2E-A
  （`crates/kiana-coding-agent/tests/product_e2e.rs`）捕获真实 provider 请求。

### CTX-02：压缩恢复隔离

- 压缩恢复输入：`scoped_recovery_entries` 按 `include` 过滤；`skills`/`deltas`
  只来自 scoped entries；`filter_snapshots_to_entries` 只保留本作用域工具调用触碰
  过的文件；Work 作用域下 plan 正文不注入。
- `PendingRecoveryAttachment` 记录 `work_id`/`work_uid`；`attach_recovery_context`
  只在归属匹配时消费，A 手动压缩后切 B 不会把 A 的附件带过去。
- **未完成**：Memory（`memory_wiring`）仍只有 project/user scope，没有 Work
  scope；需要在下一轮给 manifest/recall 增加 Work 归属。

### CTX-03：信任边界

- `attach_recovery_context` 与 `attach_hook_contexts` 从 `Message::System` 改为
  `Message::User`。
- `build_recovery_attachment` 头部增加
  `source="tool_outputs_and_file_excerpts" trust="untrusted"`；
  `queue_hook_context` 增加 `source="extension" trust="untrusted"`。
- 工具结果继续使用原生 `ToolResult` 类型；反证组确认该路径不成立（见 §5）。

### WP10：项目指令

- `InstructionsConfig::default().require_trust` 为 `true`。项目未受信时默认跳过项目和按需子目录指令，managed、user 与已启用的 additional 层独立加载。导入以 realpath 校验目标是否位于允许根内。
- 根指令保留未转义快照与系统提示视图。预算、导入和读取诊断可在 `/context all` 查看。交互资源面板用 `[Instruction issues]` 展示根指令诊断。
- 成功读取子目录文件后生成的指令 overlay 只进入模型请求副本，跨 run 留在会话内存，资源重载后清除。子代理继承根指令的系统提示快照，`omitClaudeMd: true` 时省略该快照。
- `/init` 展开模型提示并遵循现有工具权限。`/context` 在文本 print 模式由本地命令处理。
- 本次以临时 settings 文件核对 AC37。schema 接受完整 `instructions` 块，重载前后 `Settings::raw("instructions")` 和文件字节保持一致，删除后原始配置块消失。当前 `Settings::known_keys()` 有 77 项，`instructions` 通过扩展键读取。

### WORK-01：Fork 身份

- `WorkOp::Fork`（`work_store.rs`）在复制 header 后遍历 `runs`，重绑
  `work_id`/`parent_session_id`，清除 `resumed_from`/`background_task_id`/`pid`。
- 测试更新：`fork_copy_allocates_a_new_uid_and_keeps_runs` 断言每条 Run 属于新
  Work/新 owner、无 resume anchor。
- **未实现**：`fork_reference`、Work import。`reference_only` 仍只被写 false。

### VER-01 / VER-02：统一 Verification Gate

- `crates/kiana-session/src/subagent/verify.rs`：`WorkVerdict`、
  `WorkAcceptanceDecision`。
- `AgentSession::verify_work`：
  1. 只接受 `Submitted`；
  2. 使用 header 冻结的 `acceptance_criteria` 与 sha256；
  3. 取最新终态 Run；失败 Run → `Rejected`；
  4. `verify_work` 重算证据 digest；至少一条 Verified、无 Mismatch；
  5. `git -C <workdir> rev-parse HEAD` + dirty 标记绑定 workspace revision；
  6. `evaluate_acceptance` 重新判定 criteria；
  7. 写 `kiana.work.verification` 审计后才改状态；`Unverified` 保持 `Submitted`。
- `AgentSession::force_accept_work`：写 `kiana.work.user_acceptance`（operator、
  time、work/run、criteria hash、revision、reason）并置
  `UserAcceptedUnverified`，**不是** `Accepted`。
- `/work verify <id>`、`/work accept <id>`（默认走 Gate；`--force --reason`
  才覆盖）、`/work reject <id>`；RPC `work.verify/accept/reject`；SDK 导出类型。
- 测试：`crates/kiana-session/tests/verify_gate.rs`（4 条负例/正例）；E2E-D。

### APR-01 / APR-02：审批闭环

- RPC facade + `work.approvals` / `work.approve` / `work.deny`（`rpc_mode.rs`）。
- 批准后执行前重校验：`argsDigest`、`resourceScope`、`policyVersion`、
  `profileHash`、`permissionMode`；并重新调用 `PermissionEngine`，Deny 优先。
- 执行阶段记录 `kiana.approval.execution`：`dispatch`、`result`、
  `outcome_unknown`。执行前写 dispatch，失败 fail-closed；执行后写 result。
- `recover_work`：批准且 dispatch 无 result（或已有 result 但 Run 未终结）→ 写
  `outcome_unknown`，Work 置 `NeedsManualReconciliation`，不自动重放。
- 测试：`crates/kiana-session/tests/approval_recovery.rs`；现有
  `approval_broker.rs` 6 条仍通过（串行）。
- **未完成**：
  - `task` 工具仍固定 `WorkApproval::Headless`，没有 CLI/TUI 的 Interactive
    生产者；默认 Worker Ask 仍降级 Deny。
  - 审批跨存储写入顺序存在崩溃窗口（`begin_approval` 先 CAS 再写 request；
    `decide_approval` 先置 Running 再写 decision）；本轮未改事务顺序。
  - 重启后「已批准未执行」仍不自动继续，只进入人工对账。
  - 主会话（非 Work）Ask 仍走原有 UI/headless deny，不进入 Broker。
  - E2E-C/E 未执行。

### GATE / CI

- `scripts/check_gate_records.py`：
  - PASS 必须绑定当前 `HEAD` commit/tree；旧提交记录标 `STALE`，Gate 降级为
    `UNVERIFIED`；
  - 工作树 dirty 时 PASS 无效（忽略 `target/`、`gate-records/`、`evidence/`
    下的未跟踪产物）；
  - 本地 `certification.kind=local` 的 PASS 一律降级；只有 `kind=ci` 且 workflow/
    run_id/repository 非空才可能认证；
  - PASS 还要求 command、toolchain、environment、证据哈希、reviewer 字段。
- `scripts/write_gate_record.py`：自动绑定 commit/tree，CI 模式读取 `GITHUB_*`。
- `.github/workflows/gate-check.yml`：新增 `verify` job，真实运行
  `cargo check --workspace --all-targets`、`cargo nextest run -p kiana-permissions
  -p kiana-session --profile ci`、`cargo test -p kiana-coding-agent --test
  product_e2e`，再写 CI 记录并重跑 checker。
- `gate-claims.json`：原「complete」包降级为 `implemented`；旧 G0 PASS 记录保留为
  历史，但不再认证当前 HEAD。
- **本地没有真实 GitHub Actions 运行**，CI 状态保持 `UNVERIFIED`。

### LICENSE

- 新增根 `LICENSE`（MIT）与 `NOTICE`（Pi / oh-my-pi 的 MIT 署名）；
  README 增加 License 章节。`reference_project/` 仍不随仓库分发。

## 3. 产品 E2E（真实二进制）

文件：`crates/kiana-coding-agent/tests/product_e2e.rs`。驱动方式：

- `env!("CARGO_BIN_EXE_kiana")`；
- 本地 `std::net::TcpListener` mock OpenAI-compatible provider（SSE，保存完整请求体）；
- 临时 `HOME`/`KIANA_CODING_AGENT_DIR`/`KIANA_CONTINUITY_DIR`；预创建 v3 会话
  header 以复用同一会话与 Work 账本；
- 命令、退出码、请求数、会话文件数在测试输出中记录。

已执行（2026-11-11，本机）：

```text
cargo test -p kiana-coding-agent --test product_e2e -- --test-threads=1 --nocapture
E2E-A ... exit=0 requests=1
  request_sha256=3664355e9d160e69340c762225e2c708bcb24d8eb31f5ae4bb2ec890d95cafed
  session_sha256=05f13edf3def3396ab9dacd4c7153b8e8598a3672594019616159a34d2ed667e
E2E-B ... requests=3
  request_sha256=f5bcb14766f7b209c340aa31eadcb08817761a68d60b386a75b467a13baf8209
  session_sha256=ec3d70ff285f8fd33f2e9e7c7db3e27e726c2fecc92a6a8bb8bdaa8202384fab
E2E-D ... verify_exit=0 accept_exit=1 override_exit=0
  session_sha256=adc0cc92213fd3175c9147c83f402359fe9b3dfd8f4ae8cb39bd099014200ad7
3 passed
```

- **E2E-A**：`/work create ship the release --accept tests_passed:cargo test`
  → `/work list` → `/work use 1` → 真实 prompt；捕获请求含 objective、
  acceptance 与 `source="user_data"`。
- **E2E-B**：A→B→A；B 请求不含 A canary，A 的第三次请求不含 B secret。
- **E2E-D**：零 Run → submit → verify=`unverified`；裸 accept 失败；
  `--force --reason` 产生 `user_accepted_unverified` 且会话 JSONL 有审计条目。
- **E2E-C（审批执行）**：已执行（2026-11-12）。`kiana-rpc` + mock provider，
  default 模式下 bash 触发权限 select；`Allow once` 后执行、`Reject` + 原因输入
  后零副作用。证据：`allow_file=true deny_file=false requests=4`。
  注意：这是主会话 Ask→RPC 审批；`task` Worker 仍固定 Headless。
- **E2E-NESTED（子代理嵌套工具）**：已执行（2026-11-12）。restricted 子代理的
  JS 工具分别尝试 `ctx.executeTool("write")` 与 `createBashTool(cwd).execute`，
  两者都被 `disallowedTools` 拒绝且不产生文件；拒绝信息回显到父会话。
- **E2E-E（SIGKILL 对账，WP10-AC35）** 已执行并通过（2026-11-29，宿主 L2）：用例
  `sigkill_after_nested_injection_recovers` 与 `instruction_overlays_are_never_persisted`
  均通过，验证 SIGKILL 后的 JSONL 完整性以及重启后按需子目录 overlay 不重放。

同轮宿主 L2 验证 WP10-AC26 与 WP10-AC36 全部通过：

| 编号 | `product_e2e` 用例 | 宿主 L2 结果 |
| --- | --- | --- |
| WP10-AC26 | `init_end_to_end_writes_and_respects_deny` | 通过 |
| WP10-AC35 | `sigkill_after_nested_injection_recovers` | 通过 |
| WP10-AC36 | `print_mode_context_and_init_paths` | 通过 |

真实 `kiana` 二进制的离线文本 print 冒烟另有 4 项通过。受信项目列出 `AGENTS.md`，
未受信项目的 `/context all` 显示跳过诊断，`--no-context-files` 清空指令清单及诊断，
非法参数返回退出码 `1` 和 `Usage: /context [all]`。

## 3.1 回归运行记录（2026-11-11）

```text
# SEC-01 加固前：三 crate 全量
CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-permissions -p kiana-compaction \
  -p kiana-session --profile ci --test-threads=4
Summary [232.666s] 1384 tests run: 1384 passed, 7 skipped

# SEC-01 加固后：会话全量（扩展工具默认 Ask）
CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-session --profile ci --test-threads=4
Summary [219.866s] 1005 tests run: 1005 passed, 5 skipped

cargo test -p kiana-permissions
217 passed, 1 ignored

cargo test -p kiana-rpc-print --test rpc_dispatch_parity
66 passed
```

```text
cargo test -p kiana-coding-agent --test product_e2e -- --test-threads=1 --nocapture
3 passed (24.00s)
```

```text
cargo test -p kiana-session --test approval_broker -- --test-threads=1
4 passed
```

### G0 全量（2026-11-12，SEC-01 后，干净 tree）

```text
KIANA_ENV_DAEMON=/data/cargo-target/debug/kiana-env CARGO_BUILD_JOBS=4   cargo build -p kiana-env
  cargo check --workspace --all-targets
  cargo nextest run --workspace --profile ci --test-threads 4
  cargo test -p kiana-coding-agent --test product_e2e -- --test-threads=2
Summary [1343.697s] 13769 tests run: 13769 passed (2 flaky), 394 skipped
flaky: kiana-extensions::extensions_loader
       api_js_exposes_the_full_kiana_surface,
       discovers_and_loads_direct_ts_files（各复跑 3 次全过）
product_e2e: 6 passed（A/B/C/D + E2E-NESTED + 默认权限）
```

证据：`docs/implementation/kiana-v1/evidence/LOCAL/20261111T212901Z-*`；Gate 记录
`gate-records/G0/20261111T215531Z-e1b90d8.json`（绑定 `e1b90d8/acdb6f2`，
`certification.kind=local`）。

## 4. Gate 状态

- **本地判定**：G0 PASS（13769/0/394，2 flaky 已复跑确认）。
- **认证状态**：UNVERIFIED。记录是 `certification.kind=local`，checker 明确打印
  `LOCAL: PASS was not produced by a controlled CI executor; gate is not certified`。
- G1–G4：因 G0 未认证派生 `BLOCKED`。
- CI `verify` job 未执行；未写入任何 `certification.kind=ci`。

## 5. 独立审查与反证结果

Workflow `kiana-hardening-verify`（5 组核查 + 5 组反证）：

- SEC/CTX/WORKVER/APR/PLATFORM 组均给出了 confirmed/partial 的源码证据；
- 反证组确认了以下关键结论：
  - Gate checker 旧版可被旧 PASS + 手写 JSON 欺骗（已验证）；
  - CI 只跑 JSON checker（已验证）；
  - CTX-01/02/03 的 HEAD 缺陷成立（未推翻）；
  - APR-02 的持久化/绑定/重启缺口成立（未推翻）；
  - APR-01「RPC 无通道」被**推翻**：本轮新增的 `work.approvals/approve/deny`
    已接通；
  - `CTX-03-tool-results` 被**推翻**：工具结果使用原生 ToolResult，不是伪 system。
- 复核发现的额外问题已记录：`pending_recovery_attachment` 无 Work 归属（已修）、
  Memory 无 Work scope（未修）、跨存储崩溃窗口（未修）。

审查性质：只读代码审查 + 定向测试，不是产品验收签名。

## 6. 残余风险与下一轮阻断

1. **默认开关**：`continuity` 默认关闭；Work/审批/验收仍需要
   `settings.json` 的 `"continuity": {"enabled": true}` 或 `KIANA_CONTINUITY=1`。
   在默认开启前必须先解决后台任务/checkpoint 对普通会话的成本与稳定性。
2. **审批生产者**：`task` 工具仍 Headless；需要 CLI/TUI/RPC 的 Interactive
   选择与审批卡，否则 APR-01 只有 RPC 手动路径。
3. **审批跨存储事务**：begin/decide 与 Work 状态、request/decision 的写入顺序
   仍有崩溃窗口；需要事务化或重放幂等。
4. **Memory Work scope**：恢复/召回仍可能跨 Work。
5. **默认沙箱**：SEC-02 已 fail-closed 到 Ask，但进程级读隔离未默认启用。
6. **fork_reference/import**：未实现。
7. **真实模型 benchmark**：未授权，未执行；2×2 设计见
   `docs/implementation/kiana-v1/BASELINE-EVALUATION.md`，确定性 mock 只证明机制。

## 7. 可复现命令

```bash
cargo test -p kiana-permissions --test dynamic_shell_access
cargo test -p kiana-session --test work_zero_run_header
cargo test -p kiana-session --test verify_gate
cargo test -p kiana-session --test approval_recovery
cargo test -p kiana-session --test approval_broker -- --test-threads=1
cargo test -p kiana-coding-agent --test product_e2e -- --test-threads=1 --nocapture
python3 scripts/check_gate_records.py
```

## 8. 按 Commit 的交付总结

| Commit | 交付 | 已验证方式 |
|---|---|---|
| `7f9efa4` | 动态 Shell 访问 fail-closed（Allow/「总是允许」失效） | `cargo test -p kiana-permissions`（211 passed）与 `dynamic_shell_access`（3 passed） |
| `a71289b` | Gate 绑定当前 tree；本地 PASS 降级；CI 真实编译/定向测试/产品 E2E | `python3 scripts/check_gate_records.py`（当前 G0 `UNVERIFIED [STALE]`，无违规） |
| `cc930c2` | 零 Run Header、恢复隔离、信任边界、Fork 重绑、Verification Gate、审批执行对账 | `cargo nextest run -p kiana-permissions -p kiana-compaction -p kiana-session --profile ci`：1384 passed / 7 skipped；定向 6 suites passed |
| `c84b337` | RPC 审批/验证命令、SDK 导出、真实二进制 E2E A/B/D | `cargo test -p kiana-coding-agent --test product_e2e`：3 passed；请求/会话哈希见 §3 |
| `f5c7670` | 执行账本、启用文档、LICENSE/NOTICE、ADR-015 文档修正 | 文档检查；`cargo test -p kiana-coding-agent --test cli_smoke`：15 passed |

以上提交均为本地提交，未 push、未部署。Gate 认证仍为 `UNVERIFIED`：需要受控 CI
在干净 tree 上生成 `certification.kind=ci` 的记录。
