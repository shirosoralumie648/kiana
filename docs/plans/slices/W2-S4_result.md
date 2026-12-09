# W2-S4 实施与验收结果

## 实施

- 新增 `plan_aggregate_tool_result_budget_hysteresis` 及默认高、低水位 120,000 和 40,000 token。接口和常量可从 `pruning` 及 crate 根导入，根级导出复用了现有 `compaction` 再导出链。
- 规划器按 `replacements` 投影计数，达到高水位时仍返回空清除计划。超过高水位才按最旧优先批量清除，目标为钳制后的低水位。双水位模式按文本和图片估算持久化替换的内容块，单阈值入口则以相同的高、低水位委托，保留原有计数和筛选语义。
- 现有工具保护与占位符仍会影响可回收量。启用 artifact 时，最新结果沿用带路径占位符的保守预估，边界情况下可能保留按实际路径长度计算本可清除的结果。
- 将 2,905 行的 `compaction.rs` 拆为门面和七个生产子模块，原有单测另放在 `tests.rs`。保留原有公开路径、函数实现与提示词，最长生产文件 `summary.rs` 为 538 行。新滞回规划函数 109 行。
- 新增 6 项集成回归，覆盖逐轮增长到高水位时的零编辑与历史字节一致、越过高水位后的批量回落、应用持久化替换后的多轮追加、反向水位钳制与旧入口兼容，以及低水位较紧时的两种占位符成本边界。

## 验收结论

- 行数检查、格式复验和全目标编译通过。严格 Clippy 因 5 条既有 lint 失败，普通 Clippy 回退退出 0。两处警告位于既有 `pruning.rs` 代码，三处位于 `recovery.rs`。
- 原 nextest 命令因 `/data` 空间耗尽退出 101。保留规定的四项环境设置和同一命令，将中间构建目录移至 `/tmp` 后重试，180 项通过、2 项跳过，新增的 6 项回归全部通过。
- 测试验证了高水位以内没有清除记录、artifact 写入或历史字节变化。真实模型供应商的 KV 前缀缓存命中率未测量。
- 开工和验收后的 SHA-256 一致，核对了 `src/pipeline.rs`、`tests/pipeline.rs`、仓库根 `Cargo.toml` 与 `Cargo.lock`。其中两个 `pipeline.rs` 及 `Cargo.lock` 在开工时已有本地改动。Git 命令均为只读。

## 验收命令及原始输出

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### `wc -l crates/kiana-compaction/src/compaction/*.rs crates/kiana-compaction/src/pruning.rs`

退出码 `0`。

````text
   374 crates/kiana-compaction/src/compaction/context_usage.rs
   381 crates/kiana-compaction/src/compaction/cut_point.rs
   361 crates/kiana-compaction/src/compaction/estimate.rs
   274 crates/kiana-compaction/src/compaction/execution.rs
   375 crates/kiana-compaction/src/compaction/mod.rs
   328 crates/kiana-compaction/src/compaction/preparation.rs
   244 crates/kiana-compaction/src/compaction/projection.rs
   538 crates/kiana-compaction/src/compaction/summary.rs
   100 crates/kiana-compaction/src/compaction/tests.rs
  1280 crates/kiana-compaction/src/pruning.rs
  4255 总计
````

### `cargo fmt --check -p kiana-compaction`

退出码 `0`。标准输出与标准错误均为空。

### `cargo check -p kiana-compaction --all-targets`

退出码 `0`。

````text
    Blocking waiting for file lock on build directory
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 56s
````

### `cargo clippy -p kiana-compaction --no-deps -- -D warnings || cargo clippy -p kiana-compaction --no-deps`

退出码 `0`。

````text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
error: this `if` statement can be collapsed
   --> crates/kiana-compaction/src/pruning.rs:398:17
    |
398 | /                 if let Some(path) = call.and_then(read_path_from_call) {
399 | |                     if path.starts_with("skill://")
400 | |                         || (path.contains("/skills/") && path.ends_with("SKILL.md"))
...   |
404 | |                 }
    | |_________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
    = note: `-D clippy::collapsible-if` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::collapsible_if)]`
help: collapse nested if block
    |
398 ~                 if let Some(path) = call.and_then(read_path_from_call)
399 ~                     && (path.starts_with("skill://")
400 ~                         || (path.contains("/skills/") && path.ends_with("SKILL.md")))
401 |                     {
402 |                         return true;
403 ~                     }
    |

error: this `if` can be collapsed into the outer `match`
   --> crates/kiana-compaction/src/pruning.rs:940:17
    |
940 | /                 if !known_calls.contains(&result.tool_call_id) {
941 | |                     violations.push(format!(
942 | |                         "tool result references unknown tool call {}",
943 | |                         result.tool_call_id
944 | |                     ));
945 | |                 }
    | |_________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_match
    = note: `-D clippy::collapsible-match` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::collapsible_match)]`
help: collapse nested if block
    |
939 ~             AgentMessage::Standard(Message::ToolResult(result))
940 ~                 if !known_calls.contains(&result.tool_call_id) => {
941 |                     violations.push(format!(
...
944 |                     ));
945 ~                 }
    |

error: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:269:5
    |
269 |     skills.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
    = note: `-D clippy::unnecessary-sort-by` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::unnecessary_sort_by)]`
help: try
    |
269 -     skills.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
269 +     skills.sort_by_key(|left| std::cmp::Reverse(left.called_at_ms));
    |

error: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:500:5
    |
500 |     deduped.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
help: try
    |
500 -     deduped.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
500 +     deduped.sort_by_key(|left| std::cmp::Reverse(left.captured_at_ms));
    |

error: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:570:5
    |
570 |     deduped.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
help: try
    |
570 -     deduped.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
570 +     deduped.sort_by_key(|left| std::cmp::Reverse(left.called_at_ms));
    |

error: could not compile `kiana-compaction` (lib) due to 5 previous errors
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
warning: this `if` statement can be collapsed
   --> crates/kiana-compaction/src/pruning.rs:398:17
    |
398 | /                 if let Some(path) = call.and_then(read_path_from_call) {
399 | |                     if path.starts_with("skill://")
400 | |                         || (path.contains("/skills/") && path.ends_with("SKILL.md"))
...   |
404 | |                 }
    | |_________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
    = note: `#[warn(clippy::collapsible_if)]` on by default
help: collapse nested if block
    |
398 ~                 if let Some(path) = call.and_then(read_path_from_call)
399 ~                     && (path.starts_with("skill://")
400 ~                         || (path.contains("/skills/") && path.ends_with("SKILL.md")))
401 |                     {
402 |                         return true;
403 ~                     }
    |

warning: this `if` can be collapsed into the outer `match`
   --> crates/kiana-compaction/src/pruning.rs:940:17
    |
940 | /                 if !known_calls.contains(&result.tool_call_id) {
941 | |                     violations.push(format!(
942 | |                         "tool result references unknown tool call {}",
943 | |                         result.tool_call_id
944 | |                     ));
945 | |                 }
    | |_________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_match
    = note: `#[warn(clippy::collapsible_match)]` on by default
help: collapse nested if block
    |
939 ~             AgentMessage::Standard(Message::ToolResult(result))
940 ~                 if !known_calls.contains(&result.tool_call_id) => {
941 |                     violations.push(format!(
...
944 |                     ));
945 ~                 }
    |

warning: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:269:5
    |
269 |     skills.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
    = note: `#[warn(clippy::unnecessary_sort_by)]` on by default
help: try
    |
269 -     skills.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
269 +     skills.sort_by_key(|left| std::cmp::Reverse(left.called_at_ms));
    |

warning: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:500:5
    |
500 |     deduped.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
help: try
    |
500 -     deduped.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
500 +     deduped.sort_by_key(|left| std::cmp::Reverse(left.captured_at_ms));
    |

warning: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:570:5
    |
570 |     deduped.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
help: try
    |
570 -     deduped.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
570 +     deduped.sort_by_key(|left| std::cmp::Reverse(left.called_at_ms));
    |

warning: `kiana-compaction` (lib) generated 5 warnings (run `cargo clippy --fix --lib -p kiana-compaction -- --no-deps` to apply 2 suggestions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 51s
````

### `cargo nextest run -p kiana-compaction --test-threads 4`

退出码 `101`。

````text
    Blocking waiting for file lock on build directory
error: failed to create directory `/data/cargo-target/debug/.fingerprint/kiana-compaction-575225fb9ca6bbab`

Caused by:
  No space left on device (os error 28)
error: command `/home/ctyun/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/cargo '--color=auto' test --no-run '--message-format=json-render-diagnostics' '--package=kiana-compaction'` exited with code 101
````

### `git status --short -- crates/kiana-compaction/`

退出码 `0`。

````text
 D crates/kiana-compaction/src/compaction.rs
 M crates/kiana-compaction/src/pipeline.rs
 M crates/kiana-compaction/src/pruning.rs
 M crates/kiana-compaction/tests/pipeline.rs
?? crates/kiana-compaction/src/compaction/
?? crates/kiana-compaction/tests/pruning_hysteresis.rs
````

### 首次格式检查，已手动修正并通过复验

退出码 `1`。

````text
Diff in /home/ctyun/code/kiana/crates/kiana-compaction/src/compaction/execution.rs:1:
 //! 压缩摘要执行与切分 turn 的前缀摘要。
 
 use kiana_agent_core::types::{AgentMessage, StreamFn, ThinkingLevel};
-use kiana_ai::types::{AssistantContentBlock, JsonValue, Model, ProviderEnv, ProviderHeaders, Usage};
+use kiana_ai::types::{
+    AssistantContentBlock, JsonValue, Model, ProviderEnv, ProviderHeaders, Usage,
+};
 use kiana_ai::utils::abort::AbortScope;
 use kiana_ai::utils::retry::{RetryCallbacks, RetryPolicy};
 use kiana_ai::utils::text::content_text_assistant;
````

### nextest 重试环境

保留上面的四项环境设置，增加下列环境变量后执行同一条命令。

```bash
export CARGO_BUILD_BUILD_DIR=/tmp/kiana-w2-s4.B0cghs/intermediate
```

### `cargo nextest run -p kiana-compaction --test-threads 4`

退出码 `0`。

````text
   Compiling proc-macro2 v1.0.107
   Compiling unicode-ident v1.0.27
   Compiling quote v1.0.47
   Compiling libc v0.2.190
   Compiling cfg-if v1.0.5
   Compiling autocfg v1.5.1
   Compiling memchr v2.8.3
   Compiling num-traits v0.2.19
   Compiling stable_deref_trait v1.2.1
   Compiling syn v3.0.9
   Compiling syn v2.0.119
   Compiling shlex v2.0.1
   Compiling jobserver v0.1.35
   Compiling find-msvc-tools v0.1.15
   Compiling cc v1.10.0
   Compiling log v0.4.34
   Compiling pkg-config v0.3.34
   Compiling pin-project-lite v0.2.17
   Compiling simd-adler32 v0.3.10
   Compiling bytes v1.12.1
   Compiling itoa v1.0.18
   Compiling adler2 v2.0.1
   Compiling futures-core v0.3.34
   Compiling writeable v0.6.4
   Compiling crc32fast v1.5.0
   Compiling equivalent v1.0.3
   Compiling typenum v1.20.1
   Compiling cmake v0.1.58
   Compiling mio v1.2.4
   Compiling synstructure v0.14.0
   Compiling errno v0.3.14
   Compiling num-integer v0.1.47
   Compiling dunce v1.0.5
   Compiling smallvec v1.16.4
   Compiling litemap v0.8.3
   Compiling fs_extra v1.3.0
   Compiling futures-sink v0.3.34
   Compiling signal-hook-registry v1.4.8
   Compiling aws-lc-sys v0.46.0
   Compiling miniz_oxide v0.9.1
   Compiling socket2 v0.6.5
   Compiling zerofrom-derive v0.1.8
   Compiling yoke-derive v0.8.4
   Compiling zerovec-derive v0.11.7
   Compiling displaydoc v0.2.7
   Compiling zerofrom v0.1.8
   Compiling tokio-macros v2.7.2
   Compiling yoke v0.8.4
   Compiling hashbrown v0.17.1
   Compiling zerovec v0.11.9
   Compiling zerotrie v0.2.5
   Compiling once_cell v1.21.4
   Compiling serde_core v1.0.229
   Compiling tokio v1.54.1
   Compiling flate2 v1.1.10
   Compiling tinystr v0.8.5
   Compiling potential_utf v0.1.6
   Compiling icu_locale_core v2.4.0
   Compiling num-bigint v0.4.6
   Compiling icu_provider v2.4.0
   Compiling bitflags v2.13.2
   Compiling utf8_iter v1.0.4
   Compiling icu_collections v2.4.0
   Compiling hybrid-array v0.4.15
   Compiling zeroize v1.9.1
   Compiling aws-lc-rs v1.18.2
   Compiling slab v0.4.12
   Compiling futures-channel v0.3.34
   Compiling http v1.5.0
   Compiling thiserror v2.0.21
   Compiling icu_properties_data v2.4.0
   Compiling icu_normalizer_data v2.4.0
   Compiling crossbeam-utils v0.8.23
   Compiling bytemuck v1.25.2
   Compiling rustls-pki-types v1.15.1
   Compiling crypto-common v0.2.2
   Compiling block-buffer v0.12.1
   Compiling futures-macro v0.3.34
   Compiling thiserror-impl v2.0.21
   Compiling zstd-sys v2.1.2+zstd.1.5.7
   Compiling const-oid v0.10.2
   Compiling zmij v1.0.23
   Compiling crossbeam-epoch v0.9.21
   Compiling futures-task v0.3.34
   Compiling zerocopy v0.8.63
   Compiling futures-io v0.3.34
   Compiling futures-util v0.3.34
   Compiling indexmap v2.14.2
   Compiling zerocopy-derive v0.8.63
   Compiling rustls v0.23.46
   Compiling cpufeatures v0.3.1
   Compiling rand_core v0.10.1
   Compiling utf16_iter v1.0.5
   Compiling httparse v1.10.1
   Compiling untrusted v0.9.0
   Compiling getrandom v0.4.3
   Compiling paste v1.0.15
   Compiling crossbeam-deque v0.8.8
   Compiling write16 v1.0.0
   Compiling icu_normalizer v2.4.0
   Compiling icu_properties v2.4.0
   Compiling tokio-util v0.7.20
   Compiling percent-encoding v2.3.2
   Compiling subtle v2.6.1
   Compiling either v1.19.0
   Compiling foldhash v0.2.0
   Compiling zstd-safe v8.2.0
   Compiling alloc-no-stdlib v3.0.0
   Compiling alloc-stdlib v0.3.0
   Compiling http-body v1.1.0
   Compiling num-rational v0.4.2
   Compiling tracing-core v0.1.36
   Compiling tracing-attributes v0.1.31
   Compiling aho-corasick v1.1.5
   Compiling serde v1.0.229
   Compiling rayon-core v1.13.0
   Compiling cmov v0.5.4
   Compiling regex-syntax v0.8.11
   Compiling tracing v0.1.44
   Compiling ctutils v0.4.6
   Compiling brotli-decompressor v6.2.0
   Compiling idna_adapter v1.2.2
   Compiling num-complex v0.4.6
   Compiling regex-automata v0.4.18
   Compiling serde_derive v1.0.229
   Compiling equator-macro v0.4.2
   Compiling atomic-waker v1.1.2
   Compiling getrandom v0.1.16
   Compiling try-lock v0.2.5
   Compiling fnv v1.0.7
   Compiling weezl v0.1.12
   Compiling tower-service v0.3.3
   Compiling serde_json v1.0.154
   Compiling libm v0.2.16
   Compiling h2 v0.4.20
   Compiling want v0.3.2
   Compiling equator v0.4.2
   Compiling brotli v9.1.0
   Compiling idna v1.1.0
   Compiling zstd v0.14.3
   Compiling digest v0.11.3
   Compiling form_urlencoded v1.2.2
   Compiling miniz_oxide v0.8.9
   Compiling anyhow v1.0.104
   Compiling icu_locale_fallback_data v2.4.0
   Compiling base64 v0.23.1
   Compiling compression-core v0.4.34
   Compiling openssl-probe v0.2.1
   Compiling rustls-native-certs v0.8.5
   Compiling url v2.5.8
   Compiling compression-codecs v0.4.46
   Compiling hyper v1.12.0
   Compiling aligned-vec v0.6.4
   Compiling sync_wrapper v1.0.2
   Compiling fdeflate v0.3.7
   Compiling rand_core v0.6.4
   Compiling tower-layer v0.3.3
   Compiling arrayvec v0.7.8
   Compiling siphasher v1.0.4
   Compiling ipnet v2.12.2
   Compiling color_quant v1.1.0
   Compiling iana-time-zone v0.1.65
   Compiling phf_shared v0.11.3
   Compiling hyper-util v0.1.21
   Compiling tower v0.5.3
   Compiling rand v0.8.8
   Compiling rand_core v0.5.1
   Compiling v_frame v0.3.9
   Compiling async-compression v0.4.51
   Compiling rayon v1.12.0
   Compiling http-body-util v0.1.5
   Compiling ppv-lite86 v0.2.21
   Compiling chacha20 v0.10.2
   Compiling safe_arch v0.7.4
   Compiling approx v0.5.1
   Compiling as-slice v0.2.1
   Compiling matrixmultiply v0.3.11
   Compiling version_check v0.9.5
   Compiling bit-vec v0.8.0
   Compiling built v0.8.1
   Compiling av-scenechange v0.14.1
   Compiling ryu v1.0.20
   Compiling option-ext v0.2.0
   Compiling syn v1.0.109
   Compiling dirs-sys v0.5.0
   Compiling kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling rav1e v0.8.1
   Compiling pulp v0.22.3
   Compiling bit-set v0.8.0
   Compiling aligned v0.4.3
   Compiling wide v0.7.33
   Compiling sha2 v0.11.1
   Compiling rand v0.10.3
   Compiling rand_chacha v0.2.2
   Compiling toml v0.5.11
   Compiling tower-http v0.6.11
   Compiling chrono v0.4.42
   Compiling icu_locale_fallback v2.4.0
   Compiling phf_generator v0.11.3
   Compiling sha1 v0.11.0
   Compiling regex v1.13.1
   Compiling profiling-procmacros v1.0.18
   Compiling async-trait v0.1.89
   Compiling arg_enum_proc_macro v0.3.4
   Compiling no_std_io2 v0.9.4
   Compiling nom v8.0.0
   Compiling rustls-webpki v0.103.16
   Compiling icu_collator_data v2.4.0
   Compiling jpeg-decoder v0.3.1
   Compiling y4m v0.8.0
   Compiling rawpointer v0.2.1
   Compiling bitflags v1.3.2
   Compiling inotify-sys v0.1.8
   Compiling tinyvec v1.13.3
   Compiling foldhash v0.1.5
   Compiling icu_locale_data v2.4.0
   Compiling data-encoding v2.11.1
   Compiling icu_segmenter_data v2.4.0
   Compiling ttf-parser v0.15.2
   Compiling quick-error v2.0.1
   Compiling allocator-api2 v0.2.21
   Compiling pastey v0.1.1
   Compiling av1-grain v0.2.5
   Compiling owned_ttf_parser v0.15.2
   Compiling hashbrown v0.15.5
   Compiling unicode-normalization v0.1.26
   Compiling png v0.17.16
   Compiling tiff v0.9.1
   Compiling tokio-rustls v0.26.6
   Compiling rustls-platform-verifier v0.7.1
   Compiling tungstenite v0.30.0
   Compiling hyper-rustls v0.27.10
   Compiling bitstream-io v4.10.0
   Compiling reqwest v0.13.5
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling profiling v1.0.18
   Compiling phf_macros v0.11.3
   Compiling find-crate v0.6.3
   Compiling rand v0.7.3
   Compiling simba v0.7.3
   Compiling fancy-regex v0.16.2
   Compiling dirs v6.0.0
   Compiling maybe-rayon v0.1.1
   Compiling gif v0.13.3
   Compiling uuid v1.29.0
   Compiling half v2.7.1
   Compiling itertools v0.14.0
   Compiling futures-executor v0.3.34
   Compiling raw-cpuid v11.6.0
   Compiling num-derive v0.4.2
   Compiling num-iter v0.1.46
   Compiling simd_helpers v0.1.0
   Compiling thiserror v1.0.69
   Compiling reborrow v0.5.5
   Compiling ab_glyph_rasterizer v0.1.10
   Compiling custom_derive v0.1.7
   Compiling imgref v1.12.3
   Compiling byteorder v1.5.0
   Compiling same-file v1.0.6
   Compiling new_debug_unreachable v1.0.6
   Compiling pulp-wasm-simd-flag v0.1.1
   Compiling noop_proc_macro v0.3.0
   Compiling palette v0.6.1
   Compiling zune-core v0.5.3
   Compiling zune-jpeg v0.5.15
   Compiling nalgebra v0.30.1
   Compiling image v0.24.9
   Compiling walkdir v2.5.0
   Compiling loop9 v0.1.5
   Compiling conv v0.3.3
   Compiling rusttype v0.9.3
   Compiling num v0.4.3
   Compiling palette_derive v0.6.1
   Compiling futures v0.3.34
   Compiling kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
   Compiling rand_distr v0.2.2
   Compiling phf v0.11.3
   Compiling tokio-tungstenite v0.30.0
   Compiling regress v0.10.4
   Compiling avif-serialize v0.8.9
   Compiling hmac v0.13.0
   Compiling itertools v0.10.5
   Compiling thiserror-impl v1.0.69
   Compiling zune-inflate v0.2.54
   Compiling bstr v1.13.1
   Compiling fax v0.2.7
   Compiling deranged v0.5.9
   Compiling lebe v0.5.3
   Compiling pxfm v0.1.30
   Compiling powerfmt v0.2.1
   Compiling byteorder-lite v0.1.0
   Compiling bit_field v0.10.3
   Compiling rgb v0.8.53
   Compiling time-core v0.1.9
   Compiling num-conv v0.2.2
   Compiling rustix v1.1.5
   Compiling hex v0.4.3
   Compiling time v0.3.55
   Compiling ravif v0.13.0
   Compiling moxcms v0.8.1
   Compiling exr v1.74.2
   Compiling image-webp v0.2.4
   Compiling imageproc v0.23.1
   Compiling tiff v0.11.3
   Compiling globset v0.4.20
   Compiling icu_segmenter v2.4.0
   Compiling icu_locale v2.4.0
   Compiling inotify v0.11.5
   Compiling icu_collator v2.4.0
   Compiling gif v0.14.2
   Compiling png v0.18.1
   Compiling qoi v0.4.1
   Compiling notify-types v2.1.0
   Compiling instant v0.1.13
   Compiling perlin2d v0.2.6
   Compiling linux-raw-sys v0.12.1
   Compiling unicode-width v0.2.2
   Compiling mutate_once v0.1.2
   Compiling unicode-segmentation v1.13.3
   Compiling base64 v0.13.1
   Compiling photon-rs v0.3.3
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling kamadak-exif v0.6.1
   Compiling image v0.25.10
   Compiling notify v8.2.1
   Compiling ignore v0.4.33
   Compiling glob v0.3.3
   Compiling semver v1.0.27
   Compiling mime v0.3.17
   Compiling fastrand v2.5.0
   Compiling tempfile v3.27.0
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Finished `test` profile [unoptimized] target(s) in 2m 23s
────────────
 Nextest run ID 41adbc2d-ea37-4aff-8706-b48f8c1e1249 with nextest profile: default
    Starting 180 tests across 11 binaries (2 tests skipped)
        PASS [   0.009s] (  1/180) kiana-compaction branch_summarization::tests::branch_summary_preamble_is_byte_exact
        PASS [   0.009s] (  2/180) kiana-compaction compaction::tests::should_compact_uses_u128_to_avoid_underflow
        PASS [   0.025s] (  3/180) kiana-compaction branch_summarization::tests::branch_summary_prompt_is_byte_exact
        PASS [   0.026s] (  4/180) kiana-compaction compaction::tests::error_messages_are_verbatim
        PASS [   0.017s] (  5/180) kiana-compaction compaction::tests::summarization_prompt_is_byte_exact
        PASS [   0.020s] (  6/180) kiana-compaction compaction::tests::turn_prefix_prompt_is_byte_exact
        PASS [   0.012s] (  7/180) kiana-compaction fallback::tests::fallback_is_deterministic_and_strictly_smaller
        PASS [   0.013s] (  8/180) kiana-compaction compaction::tests::update_prompts_are_byte_exact
        PASS [   0.013s] (  9/180) kiana-compaction fallback::tests::fallback_rejects_a_file_list_that_cannot_be_made_smaller
        PASS [   0.021s] ( 10/180) kiana-compaction fallback::tests::fallback_enforces_target_after_appending_a_large_file_list
        PASS [   0.012s] ( 11/180) kiana-compaction fallback::tests::fallback_returns_none_for_tiny_input
        PASS [   0.013s] ( 12/180) kiana-compaction fallback::tests::helper_entry_is_unused_but_compiles
        PASS [   0.018s] ( 13/180) kiana-compaction fallback::tests::fallback_respects_tight_target
        PASS [   0.013s] ( 14/180) kiana-compaction gate::tests::cooldown_is_five_minutes_and_expires
        PASS [   0.011s] ( 15/180) kiana-compaction gate::tests::history_hash_is_stable
        PASS [   0.009s] ( 16/180) kiana-compaction gate::tests::noop_is_cached_for_same_history
        PASS [   0.011s] ( 17/180) kiana-compaction gate::tests::noop_cache_survives_cooldown_expiry
        PASS [   0.012s] ( 18/180) kiana-compaction pipeline::tests::history_snapshot_detects_byte_changes
        PASS [   0.017s] ( 19/180) kiana-compaction gate::tests::success_resets_and_disabled_blocks
        PASS [   0.012s] ( 20/180) kiana-compaction pipeline::tests::pairing_violations_detect_orphan_results
        PASS [   0.011s] ( 21/180) kiana-compaction pruning::tests::edited_results_are_not_cleared_again
        PASS [   0.017s] ( 22/180) kiana-compaction pruning::tests::aggregate_budget_keeps_the_newest_result_when_clearing_it_cannot_help
        PASS [   0.009s] ( 23/180) kiana-compaction pruning::tests::notice_is_precise
        PASS [   0.013s] ( 24/180) kiana-compaction pruning::tests::skill_tool_results_are_protected_from_age_pruning
        PASS [   0.012s] ( 25/180) kiana-compaction pruning::tests::small_superseded_and_useless_results_are_not_blanked
        PASS [   0.010s] ( 26/180) kiana-compaction pruning::tests::supersede_key_accepts_string_encoded_numbers
        PASS [   0.014s] ( 27/180) kiana-compaction pruning::tests::spilled_and_pruned_results_are_not_complete_reads
        PASS [   0.008s] ( 28/180) kiana-compaction pruning::tests::supersede_key_distinguishes_ranges
        PASS [   0.011s] ( 29/180) kiana-compaction ptl::tests::drop_keeps_at_least_one_group_and_pairs
        PASS [   0.011s] ( 30/180) kiana-compaction pruning::tests::useless_classification
        PASS [   0.009s] ( 31/180) kiana-compaction ptl::tests::groups_start_at_user_and_keep_tool_pairs
        PASS [   0.009s] ( 32/180) kiana-compaction ptl::tests::overflow_recovers_only_once
        PASS [   0.010s] ( 33/180) kiana-compaction recovery::tests::collects_called_skills_from_entries
        PASS [   0.010s] ( 34/180) kiana-compaction ptl::tests::plans_are_capped_at_three
        PASS [   0.010s] ( 35/180) kiana-compaction recovery::tests::compaction_plan_block_filters_completed_steps
        PASS [   0.011s] ( 36/180) kiana-compaction recovery::tests::compaction_plan_block_includes_completed_when_configured
        PASS [   0.008s] ( 37/180) kiana-compaction recovery::tests::compaction_plan_block_warns_for_missing_file_and_keeps_steps
        PASS [   0.010s] ( 38/180) kiana-compaction recovery::tests::compaction_plan_block_limits_steps_after_filtering
        PASS [   0.009s] ( 39/180) kiana-compaction recovery::tests::missing_content_only_warns
        PASS [   0.016s] ( 40/180) kiana-compaction recovery::tests::compaction_plan_block_restores_standalone_steps_outside_plan_mode
        PASS [   0.010s] ( 41/180) kiana-compaction recovery::tests::non_text_reads_are_skipped_with_warning
        PASS [   0.011s] ( 42/180) kiana-compaction recovery::tests::plan_and_deltas_are_included
        PASS [   0.013s] ( 43/180) kiana-compaction recovery::tests::restores_only_five_most_recent_files_within_budget
        PASS [   0.017s] ( 44/180) kiana-compaction recovery::tests::skills_have_total_and_per_skill_budgets
        PASS [   0.012s] ( 45/180) kiana-compaction structured_summary::tests::new_conversation_wins_on_conflicts
        PASS [   0.014s] ( 46/180) kiana-compaction structured_summary::tests::merge_carries_forward_unfinished_and_moves_completed
        PASS [   0.012s] ( 47/180) kiana-compaction structured_summary::tests::parse_and_render_roundtrip
        PASS [   0.013s] ( 48/180) kiana-compaction structured_summary::tests::unstructured_new_summary_is_not_dropped
        PASS [   0.013s] ( 49/180) kiana-compaction structured_summary::tests::prompt_contains_all_sections_and_previous_summary
        PASS [   0.015s] ( 50/180) kiana-compaction utils::tests::file_values_keep_raw_json_and_render_like_js
        PASS [   0.011s] ( 51/180) kiana-compaction utils::tests::formats_file_operations_with_leading_blank_line
        PASS [   0.017s] ( 52/180) kiana-compaction utils::tests::js_value_to_string_matches_js_tostring
        PASS [   0.017s] ( 53/180) kiana-compaction utils::tests::summarization_system_prompt_is_byte_exact
        PASS [   0.021s] ( 54/180) kiana-compaction utils::tests::sorts_paths_in_utf16_code_unit_order
        PASS [   0.024s] ( 55/180) kiana-compaction utils::tests::truncates_tool_results_by_utf16_units
        PASS [   0.014s] ( 56/180) kiana-compaction utils::tests::truncation_keeps_whole_surrogate_pairs
        PASS [   0.022s] ( 57/180) kiana-compaction::branch_summarization aborted_branch_summaries_report_aborted
        PASS [   0.016s] ( 58/180) kiana-compaction::branch_summarization branch_summaries_report_error_stop_reason
        PASS [   0.021s] ( 59/180) kiana-compaction::branch_summarization appends_the_preamble_and_file_lists_in_order
        PASS [   0.014s] ( 60/180) kiana-compaction::branch_summarization collect_entries_does_not_stop_at_compaction_boundaries
        PASS [   0.012s] ( 61/180) kiana-compaction::branch_summarization does_not_override_tool_choice_for_branch_summaries
        PASS [   0.015s] ( 62/180) kiana-compaction::branch_summarization collect_entries_walks_back_to_the_deepest_common_ancestor
        PASS [   0.017s] ( 63/180) kiana-compaction::branch_summarization collect_entries_returns_empty_without_an_old_leaf
        PASS [   0.014s] ( 64/180) kiana-compaction::branch_summarization custom_instructions_are_appended_unless_replaced
        PASS [   0.014s] ( 65/180) kiana-compaction::branch_summarization empty_entries_return_no_content_to_summarize
        PASS [   0.013s] ( 66/180) kiana-compaction::branch_summarization prepare_branch_entries_collects_file_ops_from_branch_summary_details
        PASS [   0.014s] ( 67/180) kiana-compaction::branch_summarization hard_stream_errors_reject_branch_summaries
        PASS [   0.014s] ( 68/180) kiana-compaction::branch_summarization includes_empty_summary_for_unknown_branch_summary_in_prompt
        PASS [   0.014s] ( 69/180) kiana-compaction::branch_summarization prepare_branch_entries_drops_summary_entries_at_the_ninety_percent_boundary
        PASS [   0.015s] ( 70/180) kiana-compaction::branch_summarization prepare_branch_entries_keeps_empty_summary_for_unknown_branch_summary
        PASS [   0.015s] ( 71/180) kiana-compaction::branch_summarization prepare_branch_entries_includes_entries_kiana_session_core_cannot_type
        PASS [   0.017s] ( 72/180) kiana-compaction::branch_summarization prepare_branch_entries_extracts_tool_calls_even_from_the_message_that_exceeds_the_budget
        PASS [   0.016s] ( 73/180) kiana-compaction::branch_summarization prepare_branch_entries_only_reads_details_from_branch_summary_entries
        PASS [   0.018s] ( 74/180) kiana-compaction::branch_summarization prepare_branch_entries_keeps_the_newest_messages_in_chronological_order
        PASS [   0.018s] ( 75/180) kiana-compaction::branch_summarization prepare_branch_entries_keeps_summary_entries_when_below_ninety_percent
        PASS [   0.021s] ( 76/180) kiana-compaction::branch_summarization prepare_branch_entries_keeps_non_string_file_details
        PASS [   0.018s] ( 77/180) kiana-compaction::branch_summarization prepare_branch_entries_skips_tool_results
        PASS [   0.018s] ( 78/180) kiana-compaction::branch_summarization prepare_branch_entries_treats_zero_and_negative_budgets_as_unlimited
        PASS [   0.022s] ( 79/180) kiana-compaction::branch_summarization prepare_branch_entries_skips_hook_generated_summary_details
        PASS [   0.027s] ( 80/180) kiana-compaction::branch_summarization prepare_branch_entries_treats_truthy_non_boolean_from_hook_as_hook_generated
        PASS [   0.014s] ( 81/180) kiana-compaction::branch_summarization rejects_tool_calls_from_branch_summaries
        PASS [   0.012s] ( 82/180) kiana-compaction::branch_summarization sends_the_ts_prompt_format_and_system_prompt
        PASS [   0.015s] ( 83/180) kiana-compaction::branch_summarization rejects_length_limited_branch_summaries
        PASS [   0.014s] ( 84/180) kiana-compaction::branch_summarization token_budget_uses_context_window_and_reserve_tokens
        PASS [   0.013s] ( 85/180) kiana-compaction::compaction estimate_projected_context_tokens_recovers_entries_kiana_session_core_cannot_type
        PASS [   0.014s] ( 86/180) kiana-compaction::compaction estimate_projected_context_tokens_applies_edits_to_recovered_entries
        PASS [   0.016s] ( 87/180) kiana-compaction::compaction does_not_treat_system_messages_as_conversation_history
        PASS [   0.015s] ( 88/180) kiana-compaction::compaction estimate_projected_context_tokens_skips_pre_compaction_system_unknown_messages
        PASS [   0.012s] ( 89/180) kiana-compaction::compaction find_cut_point_counts_messages_from_entries_kiana_session_core_cannot_type
        PASS [   0.014s] ( 90/180) kiana-compaction::compaction get_last_assistant_usage_preserves_replayed_usage_metadata
        PASS [   0.013s] ( 91/180) kiana-compaction::compaction get_last_assistant_usage_reads_entries_kiana_session_core_cannot_type
        PASS [   0.014s] ( 92/180) kiana-compaction::compaction prepare_compaction_includes_messages_from_entries_kiana_session_core_cannot_type
        PASS [   0.017s] ( 93/180) kiana-compaction::compaction prepare_compaction_keeps_non_string_file_details_raw_like_js
        PASS [   0.016s] ( 94/180) kiana-compaction::compaction prepare_compaction_returns_none_when_path_ends_with_compaction
        PASS [   0.020s] ( 95/180) kiana-compaction::compaction projected_cut_point_scenarios_match_ts_reference_golden
        PASS [   0.026s] ( 96/180) kiana-compaction::compaction prepare_compaction_treats_truthy_non_boolean_from_hook_as_hook_generated
        PASS [   0.014s] ( 97/180) kiana-compaction::compaction should_budget_context_visible_custom_message_entries
        PASS [   0.015s] ( 98/180) kiana-compaction::compaction should_calculate_total_context_tokens_from_usage
        PASS [   0.013s] ( 99/180) kiana-compaction::compaction should_fall_back_to_the_latest_valid_cut_point_before_oversized_trailing_tool_results
        PASS [   0.014s] (100/180) kiana-compaction::compaction should_find_cut_point_based_on_actual_token_differences
        PASS [   0.015s] (101/180) kiana-compaction::compaction should_find_the_last_non_aborted_assistant_message_usage
        PASS [   0.014s] (102/180) kiana-compaction::compaction should_handle_multiple_compactions_only_latest_matters
        PASS [   0.013s] (103/180) kiana-compaction::compaction should_handle_single_compaction
        PASS [   0.013s] (104/180) kiana-compaction::compaction should_handle_zero_values
        PASS [   0.017s] (105/180) kiana-compaction::compaction should_indicate_split_turn_when_cutting_at_assistant_message
        PASS [   0.015s] (106/180) kiana-compaction::compaction should_keep_all_messages_when_first_kept_entry_id_is_first_entry
        PASS [   0.011s] (107/180) kiana-compaction::compaction should_keep_everything_if_all_messages_fit_within_budget
        PASS [   0.012s] (108/180) kiana-compaction::compaction should_load_all_messages_when_no_compaction
        PASS [   0.317s] (109/180) kiana-compaction::compaction get_last_assistant_usage_on_large_session_preserves_cost
        PASS [   0.325s] (110/180) kiana-compaction::compaction should_find_cut_point_in_large_session
        PASS [   0.012s] (111/180) kiana-compaction::compaction should_re_summarize_previously_kept_messages_when_the_recent_window_moves_past_them
        PASS [   0.018s] (112/180) kiana-compaction::compaction should_return_false_when_disabled
        PASS [   0.017s] (113/180) kiana-compaction::compaction should_return_start_index_if_no_valid_cut_points_in_range
        PASS [   0.011s] (114/180) kiana-compaction::compaction should_return_true_when_context_exceeds_threshold
        PASS [   0.011s] (115/180) kiana-compaction::compaction should_return_undefined_if_no_assistant_messages
        PASS [   0.013s] (116/180) kiana-compaction::compaction should_skip_aborted_messages
        PASS [   0.014s] (117/180) kiana-compaction::compaction should_skip_all_zero_assistant_usage
        PASS [   0.017s] (118/180) kiana-compaction::compaction should_skip_repeated_compactions_when_kept_messages_still_fit
        PASS [   0.016s] (119/180) kiana-compaction::compaction should_track_model_and_thinking_level_changes
        PASS [   0.018s] (120/180) kiana-compaction::compaction uses_the_last_non_zero_assistant_usage_as_the_context_anchor
        PASS [   0.013s] (121/180) kiana-compaction::compaction_nested_calls file_operations_follow_the_ts_extraction_rules
        PASS [   0.009s] (122/180) kiana-compaction::compaction_nested_calls include_files_touched_by_nested_calls_recorded_on_tool_results
        PASS [   0.009s] (123/180) kiana-compaction::compaction_serialization estimate_tokens_matches_ts_reference_golden
        PASS [   0.008s] (124/180) kiana-compaction::compaction_serialization joins_multiple_text_blocks_with_ts_separators
        PASS [   0.009s] (125/180) kiana-compaction::compaction_serialization serialize_conversation_matches_ts_reference_golden
        PASS [   0.011s] (126/180) kiana-compaction::compaction_serialization should_not_truncate_assistant_or_user_messages
        PASS [   0.319s] (127/180) kiana-compaction::compaction should_parse_the_large_session
        PASS [   0.012s] (128/180) kiana-compaction::compaction_serialization should_not_truncate_short_tool_results
        PASS [   0.011s] (129/180) kiana-compaction::compaction_serialization should_omit_thinking
        PASS [   0.017s] (130/180) kiana-compaction::compaction_serialization should_truncate_long_tool_results
        PASS [   0.454s] (131/180) kiana-compaction::compaction should_load_session_correctly
        PASS [   0.013s] (132/180) kiana-compaction::compaction_summary_reasoning applies_custom_instructions_to_the_turn_prefix_summary_of_a_split_turn
        PASS [   0.012s] (133/180) kiana-compaction::compaction_summary_reasoning combines_usage_from_split_turn_summaries
        PASS [   0.011s] (134/180) kiana-compaction::compaction_summary_reasoning does_not_set_anthropic_refusal_fallback_for_models_without_allowed_fallback_targets
        PASS [   0.013s] (135/180) kiana-compaction::compaction_summary_reasoning compact_writes_file_lists_for_non_string_details
        PASS [   0.676s] (136/180) kiana-compaction::compaction matches_ts_reference_golden_values_for_the_large_session
        PASS [   0.011s] (137/180) kiana-compaction::compaction_summary_reasoning does_not_set_reasoning_for_non_reasoning_models
        PASS [   0.011s] (138/180) kiana-compaction::compaction_summary_reasoning does_not_set_reasoning_when_thinking_is_off
        PASS [   0.013s] (139/180) kiana-compaction::compaction_summary_reasoning honors_caller_supplied_routing_session_and_tool_choice_without_prompt_caching
        PASS [   0.011s] (140/180) kiana-compaction::compaction_summary_reasoning leaves_anthropic_refusal_fallback_handling_to_kiana_ai_model_metadata
        PASS [   0.011s] (141/180) kiana-compaction::compaction_summary_reasoning preserves_the_previous_summary_without_an_empty_history_request_for_a_split_turn
        PASS [   0.010s] (142/180) kiana-compaction::compaction_summary_reasoning preserves_the_string_result_from_generate_summary
        PASS [   0.013s] (143/180) kiana-compaction::compaction_summary_reasoning propagates_hard_stream_errors_without_retry_or_callbacks
        PASS [   0.014s] (144/180) kiana-compaction::compaction_summary_reasoning rejects_a_length_limited_history_summary
        PASS [   0.014s] (145/180) kiana-compaction::compaction_summary_reasoning rejects_a_length_limited_split_turn_summary
        PASS [   0.014s] (146/180) kiana-compaction::compaction_summary_reasoning rejects_tool_calls_from_conversation_summaries
        PASS [   0.014s] (147/180) kiana-compaction::compaction_summary_reasoning rejects_tool_calls_from_split_turn_summaries
        PASS [   0.015s] (148/180) kiana-compaction::compaction_summary_reasoning split_turn_without_previous_summary_uses_no_prior_history
        PASS [   0.013s] (149/180) kiana-compaction::compaction_summary_reasoning uses_the_provided_thinking_level_for_reasoning_capable_models
        PASS [   0.023s] (150/180) kiana-compaction::compaction_summary_reasoning uses_fresh_routing_sessions_without_prompt_caching
        PASS [   0.015s] (151/180) kiana-compaction::malformed_sessions assistant_usage_with_all_components_still_anchors
        PASS [   0.021s] (152/180) kiana-compaction::malformed_sessions assistant_usage_with_missing_or_invalid_total_is_ignored
        PASS [   0.013s] (153/180) kiana-compaction::malformed_sessions branch_summary_with_non_string_summary_disables_token_budget
        PASS [   0.015s] (154/180) kiana-compaction::malformed_sessions compaction_entry_with_empty_summary_keeps_empty_previous_summary
        PASS [   0.017s] (155/180) kiana-compaction::malformed_sessions branch_summary_with_string_summary_still_applies_token_budget
        PASS [   0.017s] (156/180) kiana-compaction::malformed_sessions compaction_entry_with_missing_summary_has_no_previous_summary
        PASS [   0.018s] (157/180) kiana-compaction::malformed_sessions compaction_entry_with_null_summary_has_no_previous_summary
        PASS [   0.177s] (158/180) kiana-compaction::compaction_summary_reasoning a_throwing_retry_attempt_is_not_retried_and_skips_retry_finished
        PASS [   0.013s] (159/180) kiana-compaction::malformed_sessions null_previous_summary_uses_initial_summarization_prompt
        PASS [   0.014s] (160/180) kiana-compaction::malformed_sessions split_turn_with_null_summary_uses_no_prior_history
        PASS [   0.012s] (161/180) kiana-compaction::pipeline history_snapshot_orders_numeric_object_keys_like_the_model
        PASS [   0.010s] (162/180) kiana-compaction::pipeline pairing_violation_is_rejected_before_model_call
        PASS [   0.011s] (163/180) kiana-compaction::pipeline ptl_plans_drop_at_most_three_groups_and_keep_one
        PASS [   0.022s] (164/180) kiana-compaction::pipeline split_turn_preserves_tool_pair_and_emits_turn_prefix
        PASS [   0.059s] (165/180) kiana-compaction::pruning aggregate_budget_clears_oldest_but_artifact_survives_compaction
        PASS [   0.010s] (166/180) kiana-compaction::pruning large_flagged_useless_result_uses_the_exact_placeholder
        PASS [   0.095s] (167/180) kiana-compaction::pipeline without_fallback_failure_returns_original_history
        PASS [   0.013s] (168/180) kiana-compaction::pruning minimum_savings_gate_returns_untouched_history
        PASS [   0.118s] (169/180) kiana-compaction::pipeline summarizer_failure_leaves_history_byte_identical_and_falls_back
        PASS [   0.013s] (170/180) kiana-compaction::pruning superseded_read_is_elided_and_newer_read_kept
        PASS [   0.033s] (171/180) kiana-compaction::pruning pruning_reclaims_at_least_20k_and_keeps_latest_40k
        PASS [   0.027s] (172/180) kiana-compaction::pruning skill_and_active_plan_reads_are_protected
        PASS [   0.014s] (173/180) kiana-compaction::pruning_hysteresis crossing_high_water_clears_oldest_results_down_to_low_water
        PASS [   0.015s] (174/180) kiana-compaction::pruning zero_result_grep_and_wait_use_exact_placeholders
        PASS [   0.008s] (175/180) kiana-compaction::pruning_hysteresis inverted_watermarks_match_the_legacy_single_threshold
        PASS [   0.008s] (176/180) kiana-compaction::pruning_hysteresis keeps_results_that_are_shorter_than_the_clear_notice
        PASS [   0.009s] (177/180) kiana-compaction::pruning_hysteresis tight_low_water_can_be_met_by_clearing_the_only_result
        PASS [   0.016s] (178/180) kiana-compaction::pruning_hysteresis persisted_replacements_leave_room_for_more_rounds_without_edits
        PASS [   0.104s] (179/180) kiana-compaction::pruning_hysteresis increasing_rounds_through_high_water_leave_prefix_untouched
        PASS [   0.560s] (180/180) kiana-compaction::differential_ts_reference matches_ts_reference_for_random_sessions
────────────
     Summary [   1.620s] 180 tests run: 180 passed, 2 skipped
````
