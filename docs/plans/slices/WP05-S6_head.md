# WP05-S6（`background.maxConcurrency` 接线：设置驱动进程级后台并发上限与诊断）

## 目标

让 `settings.background.maxConcurrency` 真正驱动进程级后台并发上限，并补齐环境变量
`KIANA_BACKGROUND_CONCURRENCY` 的解析、优先级（settings 与 env **取小**）、非法值诊断、
以及"进程池已初始化"时的冲突诊断。规格见 `docs/plans/plan/WP05-shell-runtime.md`
的 AC14（307 行起）与 S6（449 行起）。

验收要点（逐字来源）：

- 无 `background` 键：`max_concurrency=8`、`retention_ms=604_800_000`，无诊断。
- `background.maxConcurrency=2` 在首个后台任务前读入；连续启动 3 个任务，第 3 个
  journal 记录状态为 `Queued`。
- settings 未设、`KIANA_BACKGROUND_CONCURRENCY=2` → 生效 2。
- settings=2 且 env=5 → 2；settings=5 且 env=2 → 2（**取小**：env 只能收紧）。
- `KIANA_BACKGROUND_CONCURRENCY=abc` / `0` → 一条 Warning，message 精确
  `Invalid KIANA_BACKGROUND_CONCURRENCY="abc" (expected positive integer); ignored`
  （`0` 同模板），**不 panic、不静默**。
- `background.maxConcurrency=0` / `-1` / `"3"` / `3.5` → `get_background_settings()`
  回落 8 + 各 1 条含 `background.maxConcurrency` 的 Warning；`"background": true` →
  全部默认 + 1 条含 `background must be an object`。
- 第二个会话请求不同值 → 生效值仍为首个，产生诊断
  `background.maxConcurrency ignored: process pool already initialized to <N>`
  （`configure_background_concurrency` 返回 `false`，用新增的
  `effective_background_concurrency()` 取 `<N>`）。
- `continuity.background=false` → 任何 `background.*` 值都不生效且无 manager（保持现状）。
- 验证门禁：`cargo nextest run -p kiana-session --test background_limits`；
  **`cargo test --test background_limits` 不得作为门禁**（同一进程内 `OnceLock`
  无法 reset，测试互相污染；nextest 每个测试独立进程）。

## 背景现状（已核实，均为当前代码事实）

1. `crates/kiana-config/src/settings/background.rs`（S1 已完成，本切片**不改**）
   - `BackgroundSettings { max_concurrency: u32 (默认 8), retention_ms: u64 (默认 604_800_000) }`。
   - `parse_background_settings(raw)`：`maxConcurrency` 必须 `>= 1` 的整数，否则回落
     默认并给出 `background.maxConcurrency must be an integer between 1 and 4294967295`；
     `retentionMs` 必须非负整数，否则 `background.retentionMs must be a non-negative integer`；
     未知键 `background.<key> is not a recognized setting`；非对象
     `background must be an object`。
   - `SettingsManager::get_background_settings()`（`settings/mod.rs:4053`）返回生效值；
     `get_background_settings_with_diagnostics()`（:4063）同时返回
     `Vec<SettingsDiagnostic>`（`kind` 为 `DiagnosticKind::Warning`）。
2. `crates/kiana-session/src/background/mod.rs`
   - 36–42 行模块声明：`pub mod durable; pub mod journal; pub mod output; pub mod tool;`。
   - 62 行 `pub const DEFAULT_BACKGROUND_CONCURRENCY: usize = 8;`。
   - 66–67 行 `static BACKGROUND_CONCURRENCY: OnceLock<usize>`、
     `static BACKGROUND_PERMITS: OnceLock<Arc<Semaphore>>`。
   - 71–73 行 `pub fn configure_background_concurrency(limit: usize) -> bool`：
     `limit > 0 && BACKGROUND_CONCURRENCY.set(limit).is_ok()`。
   - 76–89 行 `fn background_permits()`：`get_or_init` 中取 `BACKGROUND_CONCURRENCY`
     或 env 解析（trim/parse/filter > 0）或默认 8，构造 `Semaphore`；**当前不把 env
     解析结果写回 `BACKGROUND_CONCURRENCY`**。
   - `start`（507 行）与 `start_local`（604 行）都先 `background_permits()` 再
     `try_acquire_owned()`；失败时记录写 `Queued`。
3. `crates/kiana-session/src/continuity.rs`
   - `ContinuityOptions`（69–84 行）：`state_dir/execution/checkpoints/background/work/
     acceptance/max_execution_attempts`；`new`（88–98 行）与 `from_features`（约 143 行）
     是仅有的完整构造点；其余所有测试与生产构造点都用 `..ContinuityOptions::new(...)`。
   - `ContinuityRuntime::new`（380–407 行）：`options.background` 为真时构造
     `DurableTaskJournal` 与 `BackgroundTaskManager`，**在任何 manager 构建前没有并发
     上限接线**；`diagnostics: Mutex<Vec<Vec<String>>>` 字段初始为空，`push_diagnostic`
     按 64 条上限追加。
   - `continuity_diagnostics()`（`recovery_api.rs:76`）会拼接 `continuity.diagnostics()`；
     `background_manager()`（`continuity.rs:771`）是 pub getter。
4. `crates/kiana-session/src/agent_session/core_init.rs`
   - 53–63 行解析 `continuity_options`（`continuity_disabled` → None；Some 走
     `with_env_overrides`；None 走 `ContinuityOptions::from_env`），随后
     `let continuity = continuity_options.map(ContinuityRuntime::new);`。
   - 此处可访问 `settings_manager`（49 行已用 `settings_manager.resolved_with_layers()`）。
   - **这是 settings → `ContinuityOptions` 的唯一注入点**：`ContinuityRuntime` 不持有
     `SettingsManager`，`from_settings` 只接收 `continuity` 键的原始 JSON。
5. `crates/kiana-session/tests/background_concurrency.rs`
   - 2 个测试，均先 `configure_background_concurrency(2)`；`three_workers_with_cap_two_
     queue_the_third_and_notify_once`（51 行起）用两个 `oneshot` 卡住前两个任务，
     断言第三个记录为 `Queued`，释放第一个后第三个转 `Running`，最后每个 task 恰好
     一条通知。可复用该手法。
6. `SettingsManager::in_memory(Settings)`（`settings/mod.rs:2021`）可用：
   `settings_from_json(json!({"background": {...}}))` 序列化为 storage 文本后走正常
   合并/解析路径；`Settings::default()` 不含 `background` 键。session 测试可直接用它
   验证 `get_background_settings_with_diagnostics()`。
7. `kiana_config::settings::DiagnosticKind` 已 `pub use`（`settings/mod.rs:103-105`）。

## 实现设计

### D1 新建 `crates/kiana-session/src/background/limits.rs`

```rust
//! `background.maxConcurrency` 的生效值解析与诊断。

use kiana_config::settings::DiagnosticKind;

use super::DEFAULT_BACKGROUND_CONCURRENCY;

/// 后台运行时诊断（当前只产出 Warning，与 settings 诊断同构）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundDiagnostic {
    /// 诊断类型。
    pub kind: DiagnosticKind,
    /// 人读文案（英文，与既有 CLI/诊断一致）。
    pub message: String,
}

impl BackgroundDiagnostic {
    /// 构造一条 Warning。
    pub fn warning(message: impl Into<String>) -> Self {
        Self {
            kind: DiagnosticKind::Warning,
            message: message.into(),
        }
    }
}

/// 解析生效的后台并发上限。
///
/// - `settings`：`background.maxConcurrency` 的已解析值（config 层保证 ≥ 1 并回落默认）；
///   `None` 表示未配置。`Some(0)` 视为非法（防御性校验），回落默认并诊断。
/// - `env`：`KIANA_BACKGROUND_CONCURRENCY` 的原始值；非法值忽略并诊断。
/// - 结果取 settings 与 env 的较小者（env 只能收紧不能放宽），都缺省时用默认 8。
///
/// 非法值不 panic、不静默夹取；诊断按 settings 在前、env 在后的顺序返回。
pub fn resolve_background_limits(
    settings: Option<u32>,
    env: Option<&str>,
) -> (usize, Vec<BackgroundDiagnostic>) {
    // ...（见任务书语义表，实现自写，< 60 行）
}
```

语义表（必须逐行实现，测试 T1 逐行断言）：

| settings | env | limit | 诊断（按序） |
| --- | --- | --- | --- |
| `None` | `None` | 8 | 无 |
| `None` | `Some("2")` | 2 | 无 |
| `None` | `Some("abc")` | 8 | env 非法 |
| `None` | `Some("0")` | 8 | env 非法 |
| `Some(2)` | `None` | 2 | 无 |
| `Some(2)` | `Some("5")` | 2 | 无（settings 更小） |
| `Some(5)` | `Some("2")` | 2 | 无（env 更小） |
| `Some(2)` | `Some("abc")` | 2 | env 非法 |
| `Some(0)` | `None` | 8 | settings 非法 |
| `Some(0)` | `Some("2")` | 2 | settings 非法 |
| `Some(0)` | `Some("abc")` | 8 | settings 非法、env 非法 |
| `None` | `Some(" 7 ")` | 7 | 无（先 trim 再解析） |

文案（精确，英文）：

- settings 非法：`background.maxConcurrency must be an integer between 1 and 4294967295`
  （与 `kiana-config` 同文案）。
- env 非法：`Invalid KIANA_BACKGROUND_CONCURRENCY="{raw}" (expected positive integer); ignored`
  （`{raw}` 是**未 trim 的原始值**；`"0"` 与 `"abc"` 同模板）。

`u32 → usize` 用 `value as usize`（u32 在 32/64 位平台都无损）。

### D2 `crates/kiana-session/src/background/mod.rs`：导出、getter、首次初始化

- 模块声明区加 `pub mod limits;`；在 `pub use` 区加
  `pub use limits::{BackgroundDiagnostic, resolve_background_limits};`。
- `DEFAULT_BACKGROUND_CONCURRENCY` 的值不变；文档补一句"settings 的
  `background.maxConcurrency` 优先，环境变量只能收紧"。
- `configure_background_concurrency` **签名与实现不变**；文档补明"后续请求返回
  `false`，诊断由调用方用 [`effective_background_concurrency`] 生成"。
- 新增公开 getter：

  ```rust
  /// 当前进程的后台并发上限。
  ///
  /// 已由 [`configure_background_concurrency`]（或首次取许可）落定时返回落定值；
  /// 否则按默认值与环境变量**预解析**，但不写入 `OnceLock`（getter 无副作用）。
  pub fn effective_background_concurrency() -> usize {
      if let Some(limit) = BACKGROUND_CONCURRENCY.get() {
          return *limit;
      }
      let env = std::env::var("KIANA_BACKGROUND_CONCURRENCY").ok();
      resolve_background_limits(None, env.as_deref()).0
  }
  ```

- `background_permits` 改为：

  ```rust
  fn background_permits() -> Arc<Semaphore> {
      BACKGROUND_PERMITS
          .get_or_init(|| {
              let limit = effective_background_concurrency();
              // 首次取许可也是“初始化”：把解析结果落定，之后 configure 请求一律失效，
              // 保持 `configure_background_concurrency` 的 OnceLock 语义。
              let _ = BACKGROUND_CONCURRENCY.set(limit);
              Arc::new(Semaphore::new(limit))
          })
          .clone()
  }
  ```

  行为说明（须写进报告）：现状 permits 初始化**不**写 `BACKGROUND_CONCURRENCY`，
  可能出现 "permits 已按 env=2 建好、configure(5) 仍返回 true" 的不一致；新实现把
  首次解析结果落定，语义收紧且与既有 `background_concurrency.rs`（先 configure 后
  start）完全兼容。

### D3 `crates/kiana-session/src/continuity.rs`：Options 字段 + 构造时接线

- `ContinuityOptions` 在 `pub background: bool` 之后新增：

  ```rust
  /// `background.maxConcurrency` 的已解析生效值（settings 层已校验非法值并回落）；
  /// `None` 表示未配置（默认 8）。只在 [`Self::background`] 为 `true` 时生效。
  pub background_max_concurrency: Option<u32>,
  ```

  `new` 与 `from_features` 都填 `None`。其余字段与开关语义不变。
- `ContinuityRuntime::new` 把 `let (background, background_journal) = ...` 改为三元组，
  **在 manager 构建前**解析并落定：

  ```rust
  let (background, background_journal, diagnostics) = if options.background {
      // 进程级并发上限必须在任何 manager 构建前落定：首个会话生效，后续会话只出诊断。
      let (limit, mut diagnostics) = crate::background::resolve_background_limits(
          options.background_max_concurrency,
          std::env::var("KIANA_BACKGROUND_CONCURRENCY").ok().as_deref(),
      );
      if !crate::background::configure_background_concurrency(limit) {
          diagnostics.push(crate::background::BackgroundDiagnostic::warning(format!(
              "background.maxConcurrency ignored: process pool already initialized to {}",
              crate::background::effective_background_concurrency()
          )));
      }
      let journal = Arc::new(DurableTaskJournal::new(options.background_dir()));
      let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
          options.background_dir(),
          Arc::clone(&journal) as Arc<dyn crate::background::BackgroundTaskJournal>,
          Arc::clone(&journal) as Arc<dyn crate::background::BackgroundTaskNotifier>,
      ));
      (Some(manager), Some(journal), diagnostics)
  } else {
      (None, None, Vec::new())
  };
  ```

  末尾 `diagnostics: Mutex::new(Vec::new())` 改为 `Mutex::new(diagnostics)`。

### D4 `crates/kiana-session/src/agent_session/core_init.rs`：settings 注入

在 `continuity_options` 解析完成、`ContinuityRuntime::new` 之前：

```rust
// settings 的 `background.maxConcurrency` 是并发上限的权威来源（非法值已在 config
// 层回落）：交给 continuity 在后台 manager 构建前落定。
let mut continuity_options = continuity_options;
if let Some(options) = continuity_options.as_mut() {
    options.background_max_concurrency =
        Some(settings_manager.get_background_settings().max_concurrency);
}
let continuity = continuity_options.map(ContinuityRuntime::new);
```

覆盖 settings `continuity` 与 `KIANA_CONTINUITY` 两条启用路径（两者最终都汇合到
`continuity_options`）。`continuity_disabled` 或 `None` 时不做任何事。

## 测试设计

新建 `crates/kiana-session/tests/background_limits.rs`，四个测试。**全部用
`cargo nextest run -p kiana-session --test background_limits` 作为门禁**；
`cargo test --test background_limits` 会共享进程、`OnceLock` 无法 reset，不得作为门禁。

### T1 `resolve_matrix`（纯函数表驱动）

- `use kiana_session::background::{BackgroundDiagnostic, resolve_background_limits};`
- 按 D1 的 12 行语义表逐行断言 `(limit, diagnostics)` **精确相等**（诊断比较
  message 全文与 `kind == DiagnosticKind::Warning`）。
- 期望诊断用两个辅助闭包构造：
  `env_warning(raw)` 与 `settings_warning()`（文案见 D1，逐字）。

### T2 `settings_drives_semaphore`（settings → core_init → runtime → 信号量）

`#[tokio::test(flavor = "current_thread")]` + `run(async { ... })`，复用
`mod common;`（`HarnessOptions`、`create_harness`、`run`、`settings_from_json`）。

- 构造 harness：
  ```rust
  let state_dir = tempfile::tempdir().expect("state dir");
  let options = ContinuityOptions {
      state_dir: state_dir.path().to_path_buf(),
      execution: false,
      checkpoints: false,
      background: true,
      work: false,
      acceptance: false,
      ..ContinuityOptions::new(state_dir.path())
  };
  let harness = create_harness(HarnessOptions {
      settings: Some(settings_from_json(json!({
          "background": {"maxConcurrency": 2}
      }))),
      continuity: Some(options),
      ..Default::default()
  })
  .await;
  ```
  注意：`ContinuityOptions` 的 `background_max_concurrency` 保持 `None`；由 core_init
  从 settings 注入。
- 断言 `effective_background_concurrency() == 2`。
- `let manager = harness.session.background_task_manager().expect("manager").clone();`
- 用 `oneshot` 卡住前两个任务（闭包置 `AtomicUsize`/`AtomicBool`），第三个任务启动
  后立即断言：
  - `manager.task(&third.task_id)` 的 `status == Some(BackgroundTaskStatus::Queued)`；
  - 第三个闭包尚未开始（`AtomicBool == false`）。
- 释放第一个 → 等待第三个开始（`Running`）；再释放第二、三个 → 等待三条通知，
  每个 task 恰好一条（复用 `background_concurrency.rs` 的 `wait_until` 手法，
  超时 5 秒）。
- 末尾 `harness.cleanup();`。

### T3 `process_pool_conflict_diagnostic`（首个生效、后续只出诊断）

- 直接构造两个 `ContinuityRuntime`（不需要 LocalSet；`#[tokio::test(flavor =
  "current_thread")]` 或 `#[test]` 均可，若用 `#[test]` 则不需 await）：
  ```rust
  let temp = tempfile::tempdir().expect("temp");
  let first = ContinuityRuntime::new(ContinuityOptions {
      execution: false,
      checkpoints: false,
      background: true,
      work: false,
      acceptance: false,
      background_max_concurrency: Some(2),
      ..ContinuityOptions::new(temp.path().join("first"))
  });
  assert!(first.diagnostics().is_empty());
  assert_eq!(effective_background_concurrency(), 2);

  let second = ContinuityRuntime::new(ContinuityOptions {
      execution: false,
      checkpoints: false,
      background: true,
      work: false,
      acceptance: false,
      background_max_concurrency: Some(5),
      ..ContinuityOptions::new(temp.path().join("second"))
  });
  assert_eq!(
      second.diagnostics(),
      vec!["background.maxConcurrency ignored: process pool already initialized to 2".to_string()]
  );
  assert_eq!(effective_background_concurrency(), 2);
  ```
- 该测试**故意**在同一进程内构造两个 runtime；依赖 nextest 进程隔离保证起点干净。

### T4 `background_settings_parse_and_validate`（settings 解析回归）

- `let manager = SettingsManager::in_memory(settings_from_json(json!({})));`
  断言 `get_background_settings_with_diagnostics() == (BackgroundSettings::default(), vec![])`。
- 负例矩阵逐条（每次新建 manager）：
  ```rust
  for (background, needle) in [
      (json!({"maxConcurrency": 0}), "background.maxConcurrency"),
      (json!({"maxConcurrency": -1}), "background.maxConcurrency"),
      (json!({"maxConcurrency": "3"}), "background.maxConcurrency"),
      (json!({"maxConcurrency": 3.5}), "background.maxConcurrency"),
      (json!({"maxConcurrency": 4_294_967_296_u64}), "background.maxConcurrency"),
      (json!({"retentionMs": -1}), "background.retentionMs"),
      (json!({"retentionMs": "7d"}), "background.retentionMs"),
      (json!({"bogus": 1}), "background.bogus"),
      (json!(true), "background must be an object"),
  ] {
      let manager = SettingsManager::in_memory(settings_from_json(
          json!({"background": background}),
      ));
      let (settings, diagnostics) = manager.get_background_settings_with_diagnostics();
      assert_eq!(settings, BackgroundSettings::default());
      assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
      assert_eq!(diagnostics[0].kind, DiagnosticKind::Warning);
      assert!(diagnostics[0].message.contains(needle), "{diagnostics:?}");
  }
  ```
- 合法值：`{"maxConcurrency": 2, "retentionMs": 0}` → `(2, 0)` 且无诊断。
- 本测试不修改进程环境变量。

## 与 plan 的已知偏差（需在报告逐条说明）

1. plan 的 S6 落点未列 `crates/kiana-session/src/agent_session/core_init.rs`，但
   `ContinuityRuntime::new` 不持有 `SettingsManager`，settings → runtime 的注入只能在
   `core_init` 完成；本任务书把 `core_init.rs` 列入触点。
2. plan 写 `resolve_background_limits(settings, env)`；本任务书把 `settings` 定为
   `Option<u32>`（已解析生效值），`env` 定为 `Option<&str>`（原始值），便于纯函数表驱动。
   "9 行矩阵"扩为 12 行，以覆盖取小的两个方向、`"0"` 精确文案与 trim 行为。
3. AC14 的 `background_settings_parse_and_validate` 与 S1 已提交的
   `crates/kiana-config/tests/shell_settings.rs:398` 覆盖重复；本切片按 plan 落点在
   session 侧保留精简回归（`SettingsManager::in_memory` 路径），不重复全部 config 用例。
4. `background_permits` 首次初始化现在会写回 `BACKGROUND_CONCURRENCY`（语义收紧），
   这是 plan "首次初始化改为走 `resolve_background_limits` + 诊断通道"的直接结果；
   既有 `background_concurrency.rs` 先 configure 后 start，不受影响。

## 触点表（只允许改这些文件）

| 文件 | 动作 |
| --- | --- |
| `crates/kiana-session/src/background/limits.rs` | 新建：`BackgroundDiagnostic` + `resolve_background_limits` |
| `crates/kiana-session/src/background/mod.rs` | `pub mod limits` + re-export；`effective_background_concurrency`；`background_permits` 走 resolve；文档更新 |
| `crates/kiana-session/src/continuity.rs` | `ContinuityOptions.background_max_concurrency`；`ContinuityRuntime::new` 接线与诊断 |
| `crates/kiana-session/src/agent_session/core_init.rs` | 从 `settings_manager` 注入 `background_max_concurrency` |
| `crates/kiana-session/tests/background_limits.rs` | 新建：T1–T4 |
| `docs/plans/slices/WP05-S6_result.md` | 新建验收报告 |

## 本切片不做

- 不改 `kiana-config`（`background` 键的解析/默认值/校验已在 S1）。
- 不改 `configure_background_concurrency` 的签名与 `OnceLock` 语义，不改
  `DEFAULT_BACKGROUND_CONCURRENCY = 8`。
- 不改 `continuity.background` 开关语义，不改 `ContinuityOptions::from_env` /
  `from_settings` 的分项逻辑。
- 不做 `background.retentionMs` 清理（S7）与兼容/headless/文档（S8）。
- 不改 TUI 状态栏、SDK、shell 工具输出预算（S5 已完成）。
