# W11-S1 结果报告

PM v2 M2a `MemoAgent` 和 M2b `DecisionGate` 已实现。五条指定验收命令均已执行，四条通过。严格 Clippy 受切片范围外的 17 条既有诊断阻塞。Nextest 共执行 23 个测试，23 个通过，0 个跳过。

## 实现与边界

- `PmV2FeatureGate` 按 `Off → M0Only → M1WorkbenchClm → M2aMemo → M2bConformalGate` 递进。默认仍为 `M0Only`，原三个档位的硬化、工作台和角色查询行为保留。M2a 增加 Memo，M2b 在 M2a 上增加 DecisionGate。
- `MemoAgent` 汇合对话归档、长期记忆、Work 账本、观察与信任四类宿主检索结果。红线逐条最多保留前三行，覆盖 CRLF 和 Unicode 换行。指针必须提供非空 ID、内容描述、触发词及正的预计展开成本。展开同时受调用方预算和 800 token 硬上限约束，采用每 UTF-8 字节计一个 token 的保守上界，并在合法字符边界截断。
- Memo 使用宿主提供的原始和当前文件指纹。指纹不同时用 `[EVICTED_STALE]` 替换事实原文并标记 `EvictedStale`。缺少可比较指纹的版本绑定事实标记为 `Unverified`。事实的 `UntrustedExternal` 原样透传，关联到已撤出或外部事实的同 ID 工作台提案被过滤。稳定 JSON 通过 `kiana_json::js_object::stringify` 输出。
- `DecisionGate` 接收紧凑的事件、项目列表、工作台指标和近期轮次，处理路由、记忆召回、工作台 Epoch、异常检测四组类型化结果。显式 `/work` 交给宿主命令处理器。对推断出的写作用域变更，只有具备原生校准权限的 Jev 且有限共形预测集合恰好一个合格候选时，才返回 `AutoSwitch`、`[当前项目: …]` 回显和 `WorkSwitched` Epoch 请求。空集、多候选、冷启动、非法候选和未校准的 FastLlm 走 `AbstainWithHints`，提示通过 `<gate-hints>` 交给主 PM。非空记忆召回和非正常异常提示在有效置信度至少 `0.75` 时放行。
- 在线校准窗保存显式观测标签的 `1 - score`，按有限样本分位点计算预测集。`alpha` 上限为 `0.01`，取 `0.01` 时至少需要 99 个有效显式观测才能得到有限分位点。显式确认和纠正可更新滚动窗，沉默删失保持窗内容和长度原样。

Jev 和 FastLlm 通过注入的类型化推断接入。真实服务请求、Flash 请求参数和 Work 写入由宿主负责。Memo 同样由宿主提供检索结果及文件指纹。`alpha` 是共形校准的名义目标，真实服务延迟及线上误切率待宿主接入后按设计进行配对实测。

| 生产模块 | 文件行数 | 最长函数 | 任务上限（文件 / 函数） |
| --- | ---: | ---: | ---: |
| [memo.rs](../../../crates/kiana-session/src/work_pm_v2/memo.rs) | 250 | 26 | 420 / 90 |
| [decision_gate.rs](../../../crates/kiana-session/src/work_pm_v2/decision_gate.rs) | 480 | 38 | 480 / 90 |

行数由仓库 `check_architecture.py` 的 Rust 源码分析器独立复核。源代码变更集中在 `work_pm_v2/` 和指定集成测试，沿用现有依赖。Git 仅用于只读检查。`Cargo.toml`、`Cargo.lock` 和 `crates/kiana-session/Cargo.toml` 在验收前后的 SHA-256 一致。新增模块通过禁用 API 扫描。

## 指定验收

五条命令在同一个 Bash 环境依次执行，每条命令单独记录退出码及原始标准输出和标准错误。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-session -- --check` | 0 | 通过，命令无输出 |
| `cargo check -p kiana-session --all-targets` | 0 | 通过，全部目标检查完成 |
| `cargo clippy -p kiana-session --test pm_v2_m2_memo_gate --no-deps -- -D warnings` | 101 | 失败，17 条诊断全部位于切片范围外的 `kiana-session` 库源码 |
| `cargo nextest run -p kiana-session --test pm_v2_m2_memo_gate --test pm_v2_m1_workbench --test pm_v2_m0_hardening --test-threads 4` | 0 | M2 13 个、M1 7 个、M0 3 个全部通过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 棘轮与 serde 均通过 |

新增集成测试覆盖了红线行数、指针元数据和 800 token 限制、哈希漂移正文撤出与污点透传、Jev 单候选回显、空集及多候选弃权、FastLlm 和自报校准后端的切换限制、显式纠正与沉默删失、只读置信门槛以及纯规则 `/work` 基线。


严格 Clippy 在目标集成测试之前先检查 `kiana-session` 库。诊断出现在 `agent_session`、`integrations/review`、`subagent`、`work_context.rs`、`work_d3`、`work_d4` 和 `work_ops.rs`，涉及大错误类型、枚举体积、嵌套条件、类型复杂度、参数数量、重复 `must_use` 与迭代及排序写法。修复这些库文件超出切片授权范围。

## 命令原始输出

### 格式检查

`cargo fmt -p kiana-session -- --check`，退出码 `0`。

标准输出和标准错误均为空。

### 全部目标编译检查

`cargo check -p kiana-session --all-targets`，退出码 `0`。

```text
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Checking kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 35s
```

### 严格 Clippy

`cargo clippy -p kiana-session --test pm_v2_m2_memo_gate --no-deps -- -D warnings`，退出码 `101`。

<details>
<summary>展开严格 Clippy 完整诊断</summary>

```text
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-lsp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-lsp)
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Checking kiana-headless-protocol v0.1.0 (/home/ctyun/code/kiana/crates/kiana-headless-protocol)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Checking kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
error: the `Err`-variant returned from this function is very large
   --> crates/kiana-session/src/agent_session/setup.rs:520:6
    |
520 | ) -> Result<(), kiana_ai::AiError> {
    |      ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ the `Err`-variant is at least 128 bytes
    |
    = help: try reducing the size of `kiana_ai::AiError`, for example by boxing large elements or replacing it with `Box<kiana_ai::AiError>`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#result_large_err
    = note: `-D clippy::result-large-err` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::result_large_err)]`

error: this `if` statement can be collapsed
    --> crates/kiana-session/src/agent_session/core_init.rs:1031:17
     |
1031 | /                 if model.provider != kiana_ai::providers::faux::DEFAULT_PROVIDER {
1032 | |                     if let Some(core) = lookup_core(core_id) {
1033 | |                         let digest =
1034 | |                             crate::work_context::wire_digest(&context.as_context().messages);
...    |
1040 | |                 }
     | |_________________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
     = note: `-D clippy::collapsible-if` implied by `-D warnings`
     = help: to override `-D warnings` add `#[allow(clippy::collapsible_if)]`
help: collapse nested if block
     |
1031 ~                 if model.provider != kiana_ai::providers::faux::DEFAULT_PROVIDER
1032 ~                     && let Some(core) = lookup_core(core_id) {
1033 |                         let digest =
 ...
1038 |                         );
1039 ~                     }
     |

error: very complex type used. Consider factoring parts into `type` definitions
  --> crates/kiana-session/src/agent_session/permissions_api.rs:21:10
   |
21 |       ) -> Arc<
   |  __________^
22 | |         dyn Fn(
23 | |                 &kiana_permissions::PermissionRequest,
24 | |             ) -> Option<kiana_permissions::PermissionDecision>
25 | |             + Send
26 | |             + Sync,
27 | |     > {
   | |_____^
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity
   = note: `-D clippy::type-complexity` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::type_complexity)]`

error: this function has too many arguments (8/7)
    --> crates/kiana-session/src/agent_session/recovery_protocol.rs:1281:5
     |
1281 | /     pub async fn request_retry(
1282 | |         &self,
1283 | |         uid: &str,
1284 | |         run_id: &str,
...    |
1289 | |         cancel: &CancellationToken,
1290 | |     ) -> Result<(), RecoveryError> {
     | |__________________________________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#too_many_arguments
     = note: `-D clippy::too-many-arguments` implied by `-D warnings`
     = help: to override `-D warnings` add `#[allow(clippy::too_many_arguments)]`

error: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-session/src/integrations/review/mod.rs:26:22
   |
26 |   #[async_trait(?Send)]
   |  ______________________^
27 | | pub trait ReviewSubagentRunner {
28 | |     /// 终止后返回最终答复文本。实现应在取消后结束子代理。
29 | |     async fn run(
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-session/src/integrations/review/mod.rs:26:1
   |
26 | #[async_trait(?Send)]
   | ^^^^^^^^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-session/src/integrations/review/mod.rs:26:1
   |
26 | #[async_trait(?Send)]
   | ^^^^^^^^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: `-D clippy::double-must-use` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::double_must_use)]`
   = note: this error originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

error: this `if` statement can be collapsed
   --> crates/kiana-session/src/subagent/runner.rs:519:9
    |
519 | /         if let AgentMessage::Standard(Message::ToolResult(result)) = message {
520 | |             if call_ids.contains(&result.tool_call_id) {
521 | |                 results_by_id.insert(result.tool_call_id.clone(), result.clone());
522 | |             }
523 | |         }
    | |_________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
    |
519 ~         if let AgentMessage::Standard(Message::ToolResult(result)) = message
520 ~             && call_ids.contains(&result.tool_call_id) {
521 |                 results_by_id.insert(result.tool_call_id.clone(), result.clone());
522 ~             }
    |

error: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-session/src/subagent/runtime.rs:410:21
    |
410 |     on_agent_ready: Mutex<Option<Arc<dyn Fn(kiana_agent_core::agent::WeakAgent) + Send + Sync>>>,
    |                     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

error: called `Iterator::last` on a `DoubleEndedIterator`; this will needlessly iterate the entire iterator
  --> crates/kiana-session/src/work_context.rs:77:5
   |
77 |     entries.iter().filter_map(focus_work_id).last().flatten()
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_ended_iterator_last
   = note: `-D clippy::double-ended-iterator-last` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::double_ended_iterator_last)]`
help: try
   |
77 -     entries.iter().filter_map(focus_work_id).last().flatten()
77 +     entries.iter().filter_map(focus_work_id).next_back().flatten()
   |

error: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-session/src/work_d3/verifier.rs:58:22
   |
58 |   #[async_trait(?Send)]
   |  ______________________^
59 | | pub trait HostSuiteRunner {
60 | |     async fn run(
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-session/src/work_d3/verifier.rs:58:1
   |
58 | #[async_trait(?Send)]
   | ^^^^^^^^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-session/src/work_d3/verifier.rs:58:1
   |
58 | #[async_trait(?Send)]
   | ^^^^^^^^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: this error originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

error: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-session/src/work_d3/verifier.rs:77:22
   |
77 |   #[async_trait(?Send)]
   |  ______________________^
78 | | pub trait ConflictReproducer {
79 | |     async fn reproduce(
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-session/src/work_d3/verifier.rs:77:1
   |
77 | #[async_trait(?Send)]
   | ^^^^^^^^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-session/src/work_d3/verifier.rs:77:1
   |
77 | #[async_trait(?Send)]
   | ^^^^^^^^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: this error originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

error: large size difference between variants
   --> crates/kiana-session/src/work_d4/egress.rs:251:1
    |
251 | /  pub enum EgressDecision {
252 | |      Allowed,
253 | |      Denied(EgressReason),
    | |      -------------------- the second-largest variant contains at least 1 bytes
254 | |/     ReauthRequired {
255 | ||         original: EgressDestination,
256 | ||         next_hop: EgressDestination,
257 | ||         reason: EgressReason,
258 | ||     },
    | ||_____- the largest variant contains at least 209 bytes
259 | |  }
    | |__^ the entire enum is at least 216 bytes
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#large_enum_variant
    = note: `-D clippy::large-enum-variant` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::large_enum_variant)]`
help: consider boxing the large fields or introducing indirection in some other way to reduce the total size of the enum
    |
256 -         next_hop: EgressDestination,
256 +         next_hop: Box<EgressDestination>,
    |

error: the `Err`-variant returned from this function is very large
   --> crates/kiana-session/src/work_d4/egress.rs:308:10
    |
254 | /     ReauthRequired {
255 | |         original: EgressDestination,
256 | |         next_hop: EgressDestination,
257 | |         reason: EgressReason,
258 | |     },
    | |_____- the largest variant contains at least 209 bytes
...
308 |       ) -> Result<(EgressReceipt, T), EgressDecision> {
    |            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: try reducing the size of `work_d4::egress::EgressDecision`, for example by boxing large elements or replacing it with `Box<work_d4::egress::EgressDecision>`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#result_large_err

error: the `Err`-variant returned from this function is very large
   --> crates/kiana-session/src/work_d4/egress.rs:332:10
    |
254 | /     ReauthRequired {
255 | |         original: EgressDestination,
256 | |         next_hop: EgressDestination,
257 | |         reason: EgressReason,
258 | |     },
    | |_____- the largest variant contains at least 209 bytes
...
332 |       ) -> Result<(EgressReceipt, T), EgressDecision> {
    |            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: try reducing the size of `work_d4::egress::EgressDecision`, for example by boxing large elements or replacing it with `Box<work_d4::egress::EgressDecision>`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#result_large_err

error: the `Err`-variant returned from this function is very large
   --> crates/kiana-session/src/work_d4/egress.rs:343:10
    |
254 | /     ReauthRequired {
255 | |         original: EgressDestination,
256 | |         next_hop: EgressDestination,
257 | |         reason: EgressReason,
258 | |     },
    | |_____- the largest variant contains at least 209 bytes
...
343 |       ) -> Result<EgressReceipt, EgressDecision> {
    |            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: try reducing the size of `work_d4::egress::EgressDecision`, for example by boxing large elements or replacing it with `Box<work_d4::egress::EgressDecision>`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#result_large_err

error: the `Err`-variant returned from this function is very large
   --> crates/kiana-session/src/work_d4/egress.rs:425:10
    |
254 | /     ReauthRequired {
255 | |         original: EgressDestination,
256 | |         next_hop: EgressDestination,
257 | |         reason: EgressReason,
258 | |     },
    | |_____- the largest variant contains at least 209 bytes
...
425 |       ) -> Result<(EgressReceipt, T), EgressDecision> {
    |            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: try reducing the size of `work_d4::egress::EgressDecision`, for example by boxing large elements or replacing it with `Box<work_d4::egress::EgressDecision>`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#result_large_err

error: large size difference between variants
   --> crates/kiana-session/src/work_d4/types.rs:178:1
    |
178 | / pub enum Admission {
179 | |     Deny(DenyReason),
    | |     ---------------- the second-largest variant contains at least 32 bytes
180 | |     Ask(ApprovalId),
181 | |     Allowed(ExecutionPermit),
    | |     ------------------------ the largest variant contains at least 272 bytes
182 | | }
    | |_^ the entire enum is at least 272 bytes
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#large_enum_variant
help: consider boxing the large fields or introducing indirection in some other way to reduce the total size of the enum
    |
181 -     Allowed(ExecutionPermit),
181 +     Allowed(Box<ExecutionPermit>),
    |

error: consider using `sort_by_key`
   --> crates/kiana-session/src/work_ops.rs:813:17
    |
813 |                 pairs.sort_by(|(left, _), (right, _)| left.cmp(right));
    |                 ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
    = note: `-D clippy::unnecessary-sort-by` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::unnecessary_sort_by)]`
help: try
    |
813 -                 pairs.sort_by(|(left, _), (right, _)| left.cmp(right));
813 +                 pairs.sort_by_key(|(left, _)| *left);
    |

error: could not compile `kiana-session` (lib) due to 17 previous errors
```

</details>

### 三个集成测试目标

`cargo nextest run -p kiana-session --test pm_v2_m2_memo_gate --test pm_v2_m1_workbench --test pm_v2_m0_hardening --test-threads 4`，退出码 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
   Compiling kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
   Compiling kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
   Compiling kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
   Compiling kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
   Compiling kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
   Compiling kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `test` profile [unoptimized] target(s) in 3m 34s
────────────
 Nextest run ID 06788ae3-508a-4f80-814e-20b83880797d with nextest profile: default
    Starting 23 tests across 3 binaries
        PASS [   0.012s] ( 1/23) kiana-session::pm_v2_m1_workbench artifact_peek_reads_bounded_segments_and_verifies_the_receipt
        PASS [   0.009s] ( 2/23) kiana-session::pm_v2_m1_workbench both_peek_routes_reject_symlinks_that_leave_the_workspace
        PASS [   0.010s] ( 3/23) kiana-session::pm_v2_m1_workbench contract_prefix_is_verbatim_and_dispatch_checks_hash_revision_and_mode
        PASS [   0.009s] ( 4/23) kiana-session::pm_v2_m1_workbench peeks_reject_parent_components_absolute_paths_and_directories
        PASS [   0.009s] ( 5/23) kiana-session::pm_v2_m1_workbench roles_share_the_engine_and_expose_only_their_respective_capabilities
        PASS [   0.008s] ( 6/23) kiana-session::pm_v2_m1_workbench rolling_zone_respects_character_and_token_limits_and_retires_old_text
        PASS [   0.009s] ( 7/23) kiana-session::pm_v2_m1_workbench source_peek_is_inclusive_bounded_and_shares_the_turn_quota
        PASS [   0.008s] ( 8/23) kiana-session::pm_v2_m2_memo_gate a_custom_backend_cannot_self_authorize_an_automatic_switch
        PASS [   0.011s] ( 9/23) kiana-session::pm_v2_m2_memo_gate deterministic_baseline_recognizes_explicit_work_commands_only
        PASS [   0.010s] (10/23) kiana-session::pm_v2_m2_memo_gate drift_physically_evicts_claim_and_preserves_external_trust
        PASS [   0.011s] (11/23) kiana-session::pm_v2_m2_memo_gate fast_llm_cannot_auto_switch_even_with_a_calibrated_window_and_singleton
        PASS [   0.009s] (12/23) kiana-session::pm_v2_m2_memo_gate feature_gates_enable_one_component_at_each_step
        PASS [   0.009s] (13/23) kiana-session::pm_v2_m2_memo_gate jev_abstains_when_the_conformal_set_is_empty_or_malformed
        PASS [   0.011s] (14/23) kiana-session::pm_v2_m2_memo_gate jev_auto_switches_a_singleton_and_echoes_the_project
        PASS [   0.010s] (15/23) kiana-session::pm_v2_m2_memo_gate jev_returns_only_conformal_candidates_in_abstention_hints
        PASS [   0.009s] (16/23) kiana-session::pm_v2_m2_memo_gate memo_expansion_obeys_global_and_requested_budgets
        PASS [   0.011s] (17/23) kiana-session::pm_v2_m2_memo_gate memo_inlines_at_most_three_lines_and_keeps_pointer_metadata
        PASS [   0.009s] (18/23) kiana-session::pm_v2_m2_memo_gate memo_merges_sources_and_discards_incomplete_pointers
        PASS [   0.008s] (19/23) kiana-session::pm_v2_m2_memo_gate read_only_heads_use_the_inclusive_confidence_threshold
        PASS [   0.011s] (20/23) kiana-session::pm_v2_m2_memo_gate silence_cannot_warm_or_update_the_calibration_window
        PASS [   0.581s] (21/23) kiana-session::pm_v2_m0_hardening subagent_inherits_parent_thinking_in_the_session_spawn_path
        PASS [   0.607s] (22/23) kiana-session::pm_v2_m0_hardening explicit_thinking_precedes_role_and_parent_and_is_clamped_for_child_model
        PASS [   2.228s] (23/23) kiana-session::pm_v2_m0_hardening request_pruning_waits_for_high_water_then_reaches_low_water_in_one_batch
────────────
     Summary [   2.232s] 23 tests run: 23 passed, 0 skipped
```

### 架构棘轮与 serde 检查

`python3 scripts/check_architecture.py --check-ratchet --check-serde`，退出码 `0`。

```text
[PASS] ratchet (scanned_files=1822, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1822)
Architecture checks: PASS (2/2)
```

## 补充 Clippy 检查

`cargo clippy -p kiana-session --test pm_v2_m2_memo_gate --no-deps` 退出 0。该次执行把库的既有诊断保留为警告，从而完成对集成测试目标的检查。诊断路径核对确认 `work_pm_v2/` 和新增集成测试均无诊断。指定的严格命令仍以退出码 101 记录。

```text
warning: `kiana-session` (lib) generated 17 warnings (run `cargo clippy --fix --lib -p kiana-session -- --no-deps` to apply 4 suggestions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3m 50s
```
