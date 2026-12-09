# W2-S2 完成报告

任务书规定的七条验收命令均已执行。云同步集成测试通过 5/5 项。库单元测试通过 128/129 项，是唯一未通过的验收。

库测试首次因 `/data` 空间不足而退出。两次复验均运行了全部 129 项测试，现有 `runtime_injects_configured_http_read_timeout_with_fetch_decoding` 用例都在绑定 `127.0.0.1:0` 时被沙箱拒绝。同一沙箱内的独立 `socket(AF_INET, SOCK_STREAM)` 调用也返回 `EPERM`。

普通 Clippy 回退通过。严格检查的 `-D warnings` 将既有的 9 条 lint 提升为错误，涉及 `lib.rs` 的文档列表缩进、`auth/keyring/backend.rs` 中 `async_trait` 展开的 `must_use`，以及 `models/resolver.rs` 中的惰性求值 lint。

## 实施结果

- 将原有 6,821 行的 `settings/mod.rs` 拆为 24 个兄弟模块，门面缩至 215 行。管理器构造与读写、状态和层加载、持久化与迁移、字段校验、重载、深度合并、原始值回落及各类访问器分别归入对应模块。原有三个并发测试迁移到 `settings/tests.rs`。
- 对照拆分前后的 386 项 Rust 声明、22 处合并宏调用和 158 个公开名称。方法体、宏调用及公开 API 均保留，结构调整涉及模块入口、导入、内部可见性和文档链接。
- `cloud_sync` 新增四档遥测配置、四条管道准入、字段分类及 `DeviceSyncConfig`。共享默认值为 `PrivateDevice`，只有显式选择 `AccountSync` 才准许符合字段白名单的个人配置进入账号同步。模型偏好、主题选择、键位及内联提示词可移植。路径、沙箱目录、SSH、代理、证书、工具二进制、项目信任规则及未知字段保留在本机。同步调用方负责校验字段值及授权目标设备，遥测生产者负责执行数据脱敏和必要的汇总。
- `cloud_sync_config` 有五项集成测试，覆盖 16 种档位与管道组合、双层分类、四种共享范围、缺省与错误输入和 `kiana_json` 规范往返。
- `lib.rs` 只新增 `pub mod cloud_sync;`。受保护文件在验收前后的内容哈希一致。未执行 Git 写入操作。

| 隐私档位 | ProductMetrics | CrashDiagnostics | UsageBilling | AgentAudit |
| --- | --- | --- | --- | --- |
| Off | 关闭 | 关闭 | 关闭 | 关闭 |
| Essential（默认） | 关闭 | 脱敏汇总 | 脱敏汇总 | 关闭 |
| Diagnostics | 开启 | 脱敏汇总 | 脱敏汇总 | 关闭 |
| Full | 开启 | 脱敏汇总 | 脱敏汇总 | 脱敏记录 |

## 体积核对

应用 `scripts/check_architecture.py` 的计算规则。设置模块中最大的生产文件为 523 行，最长函数为 119 行。`cloud_sync.rs` 低于 400 行。下方 `wc` 的原始输出也列出了既有的兄弟模块。

| 文件 | 总行数 | `prod_lines` | `max_fn_lines` | `inline_test_lines` |
| --- | ---: | ---: | ---: | ---: |
| `settings/manager.rs` | 483 | 483 | 65 | 0 |
| `settings/manager_file_loading.rs` | 237 | 237 | 44 | 0 |
| `settings/manager_key_edit.rs` | 523 | 523 | 105 | 0 |
| `settings/manager_key_validation.rs` | 133 | 133 | 44 | 0 |
| `settings/manager_layers.rs` | 192 | 192 | 27 | 0 |
| `settings/manager_migration.rs` | 258 | 258 | 100 | 0 |
| `settings/manager_model.rs` | 415 | 415 | 77 | 0 |
| `settings/manager_model_runtime.rs` | 396 | 396 | 35 | 0 |
| `settings/manager_overrides.rs` | 174 | 174 | 31 | 0 |
| `settings/manager_permissions.rs` | 148 | 148 | 65 | 0 |
| `settings/manager_persistence.rs` | 273 | 273 | 119 | 0 |
| `settings/manager_reload.rs` | 135 | 135 | 36 | 0 |
| `settings/manager_resources.rs` | 197 | 197 | 19 | 0 |
| `settings/manager_runtime.rs` | 252 | 252 | 13 | 0 |
| `settings/manager_shell.rs` | 162 | 162 | 24 | 0 |
| `settings/manager_state.rs` | 475 | 475 | 55 | 0 |
| `settings/manager_telemetry.rs` | 121 | 121 | 23 | 0 |
| `settings/manager_terminal.rs` | 446 | 446 | 34 | 0 |
| `settings/manager_types.rs` | 244 | 244 | 15 | 0 |
| `settings/manager_ui.rs` | 443 | 443 | 26 | 0 |
| `settings/manager_writes.rs` | 156 | 156 | 32 | 0 |
| `settings/merge.rs` | 513 | 513 | 23 | 0 |
| `settings/mod.rs` | 215 | 213 | 0 | 2 |
| `settings/raw_values.rs` | 423 | 423 | 32 | 0 |
| `settings/tests.rs` | 157 | 157 | 25 | 0 |
| `cloud_sync.rs` | 146 | 146 | 37 | 0 |
| `tests/cloud_sync_config.rs` | 161 | 161 | 69 | 0 |

## 验收命令及原始输出

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 行数

```bash
wc -l crates/kiana-config/src/settings/*.rs crates/kiana-config/src/cloud_sync.rs
```

退出码 0。

```text
   408 crates/kiana-config/src/settings/audit.rs
    60 crates/kiana-config/src/settings/background.rs
   278 crates/kiana-config/src/settings/cli_overrides.rs
   378 crates/kiana-config/src/settings/compaction.rs
   458 crates/kiana-config/src/settings/defaults.rs
    99 crates/kiana-config/src/settings/deprecated.rs
   130 crates/kiana-config/src/settings/diagnostics.rs
   378 crates/kiana-config/src/settings/env.rs
   409 crates/kiana-config/src/settings/env_registry.rs
   167 crates/kiana-config/src/settings/integrations.rs
    59 crates/kiana-config/src/settings/key_path.rs
   264 crates/kiana-config/src/settings/layer_view.rs
  3968 crates/kiana-config/src/settings/layers.rs
    12 crates/kiana-config/src/settings/load_policy.rs
   199 crates/kiana-config/src/settings/managed_files.rs
   266 crates/kiana-config/src/settings/managed_mdm.rs
   483 crates/kiana-config/src/settings/manager.rs
   237 crates/kiana-config/src/settings/manager_file_loading.rs
   523 crates/kiana-config/src/settings/manager_key_edit.rs
   133 crates/kiana-config/src/settings/manager_key_validation.rs
   192 crates/kiana-config/src/settings/manager_layers.rs
   258 crates/kiana-config/src/settings/manager_migration.rs
   415 crates/kiana-config/src/settings/manager_model.rs
   396 crates/kiana-config/src/settings/manager_model_runtime.rs
   174 crates/kiana-config/src/settings/manager_overrides.rs
   148 crates/kiana-config/src/settings/manager_permissions.rs
   273 crates/kiana-config/src/settings/manager_persistence.rs
   135 crates/kiana-config/src/settings/manager_reload.rs
   197 crates/kiana-config/src/settings/manager_resources.rs
   252 crates/kiana-config/src/settings/manager_runtime.rs
   162 crates/kiana-config/src/settings/manager_shell.rs
   475 crates/kiana-config/src/settings/manager_state.rs
   121 crates/kiana-config/src/settings/manager_telemetry.rs
   446 crates/kiana-config/src/settings/manager_terminal.rs
   244 crates/kiana-config/src/settings/manager_types.rs
   443 crates/kiana-config/src/settings/manager_ui.rs
   156 crates/kiana-config/src/settings/manager_writes.rs
   513 crates/kiana-config/src/settings/merge.rs
   257 crates/kiana-config/src/settings/migrations.rs
   215 crates/kiana-config/src/settings/mod.rs
   388 crates/kiana-config/src/settings/permissions.rs
   303 crates/kiana-config/src/settings/planning.rs
   261 crates/kiana-config/src/settings/profiles.rs
   423 crates/kiana-config/src/settings/raw_values.rs
   389 crates/kiana-config/src/settings/sandbox.rs
  2031 crates/kiana-config/src/settings/schema.rs
   384 crates/kiana-config/src/settings/schema_meta.rs
   308 crates/kiana-config/src/settings/shell.rs
   799 crates/kiana-config/src/settings/storage.rs
  1792 crates/kiana-config/src/settings/strict.rs
   157 crates/kiana-config/src/settings/tests.rs
   185 crates/kiana-config/src/settings/tools.rs
    62 crates/kiana-config/src/settings/validation_tips.rs
   533 crates/kiana-config/src/settings/versioning.rs
   620 crates/kiana-config/src/settings/watch.rs
   146 crates/kiana-config/src/cloud_sync.rs
 23162 总计
```

### 格式

```bash
cargo fmt --check -p kiana-config
```

退出码 0。 标准输出与标准错误均为空。

```text
```

### 全部目标编译

```bash
cargo check -p kiana-config --all-targets
```

退出码 0。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 31s
```

### Clippy

```bash
cargo clippy -p kiana-config --no-deps -- -D warnings || cargo clippy -p kiana-config --no-deps
```

退出码 0。 严格检查失败，任务书规定的普通检查回退通过。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
error: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:65:5
   |
65 | //!   引用、scope 与模糊匹配；`composer` 实现 provider 的四层合成；`config_file` 解析
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `-D clippy::doc-lazy-continuation` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::doc_lazy_continuation)]`
help: indent this line
   |
65 | //!     引用、scope 与模糊匹配；`composer` 实现 provider 的四层合成；`config_file` 解析
   |       ++

error: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:66:5
   |
66 | //!   JSONC 格式的 models.json；`remote_catalog` 与 `catalog_http` 负责远端目录刷新；
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
66 | //!     JSONC 格式的 models.json；`remote_catalog` 与 `catalog_http` 负责远端目录刷新；
   |       ++

error: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:67:5
   |
67 | //!   `registry::ModelRegistry` 是暴露给扩展的同步门面；`virtual_models` 只再导出
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
67 | //!     `registry::ModelRegistry` 是暴露给扩展的同步门面；`virtual_models` 只再导出
   |       ++

error: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:68:5
   |
68 | //!   `kiana-session-core` 的实现。
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
68 | //!     `kiana-session-core` 的实现。
   |       ++

error: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:15
   |
48 |   #[async_trait]
   |  _______________^
49 | | pub trait KeyringBackend: Send + Sync {
50 | |     fn name(&self) -> &str;
...  |
60 | |     /// 只有确认条目缺失时才返回 `Ok(None)`。
61 | |     async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError>;
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: `-D clippy::double-must-use` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::double_must_use)]`
   = note: this error originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

error: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:15
   |
48 |   #[async_trait]
   |  _______________^
49 | | pub trait KeyringBackend: Send + Sync {
50 | |     fn name(&self) -> &str;
...  |
61 | |     async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError>;
62 | |     async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError>;
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: this error originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

error: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:15
   |
48 |   #[async_trait]
   |  _______________^
49 | | pub trait KeyringBackend: Send + Sync {
50 | |     fn name(&self) -> &str;
...  |
62 | |     async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError>;
63 | |     async fn delete(&self, key: &KeyringKey) -> Result<(), KeyringError>;
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: this error originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

error: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:15
   |
48 |   #[async_trait]
   |  _______________^
49 | | pub trait KeyringBackend: Send + Sync {
50 | |     fn name(&self) -> &str;
...  |
65 | |     /// 缺少凭据条目时，后端仍可用。
66 | |     async fn available(&self, key: &KeyringKey) -> bool {
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: this error originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

error: unnecessary closure used to substitute value for `Option::None`
    --> crates/kiana-config/src/models/resolver.rs:4145:29
     |
4145 |       let explicit_thinking = settings
     |  _____________________________^
4146 | |         .and_then(|_| model)
     | |____________________________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_lazy_evaluations
     = note: `-D clippy::unnecessary-lazy-evaluations` implied by `-D warnings`
     = help: to override `-D warnings` add `#[allow(clippy::unnecessary_lazy_evaluations)]`
help: use `and` instead
     |
4146 -         .and_then(|_| model)
4146 +         .and(model)
     |

error: could not compile `kiana-config` (lib) due to 9 previous errors
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:65:5
   |
65 | //!   引用、scope 与模糊匹配；`composer` 实现 provider 的四层合成；`config_file` 解析
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
   |
65 | //!     引用、scope 与模糊匹配；`composer` 实现 provider 的四层合成；`config_file` 解析
   |       ++

warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:66:5
   |
66 | //!   JSONC 格式的 models.json；`remote_catalog` 与 `catalog_http` 负责远端目录刷新；
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
66 | //!     JSONC 格式的 models.json；`remote_catalog` 与 `catalog_http` 负责远端目录刷新；
   |       ++

warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:67:5
   |
67 | //!   `registry::ModelRegistry` 是暴露给扩展的同步门面；`virtual_models` 只再导出
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
67 | //!     `registry::ModelRegistry` 是暴露给扩展的同步门面；`virtual_models` 只再导出
   |       ++

warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:68:5
   |
68 | //!   `kiana-session-core` 的实现。
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
68 | //!     `kiana-session-core` 的实现。
   |       ++

warning: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:15
   |
48 |   #[async_trait]
   |  _______________^
49 | | pub trait KeyringBackend: Send + Sync {
50 | |     fn name(&self) -> &str;
...  |
60 | |     /// 只有确认条目缺失时才返回 `Ok(None)`。
61 | |     async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError>;
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: `#[warn(clippy::double_must_use)]` on by default
   = note: this warning originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

warning: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:15
   |
48 |   #[async_trait]
   |  _______________^
49 | | pub trait KeyringBackend: Send + Sync {
50 | |     fn name(&self) -> &str;
...  |
61 | |     async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError>;
62 | |     async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError>;
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: this warning originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

warning: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:15
   |
48 |   #[async_trait]
   |  _______________^
49 | | pub trait KeyringBackend: Send + Sync {
50 | |     fn name(&self) -> &str;
...  |
62 | |     async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError>;
63 | |     async fn delete(&self, key: &KeyringKey) -> Result<(), KeyringError>;
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: this warning originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

warning: this function has a `#[must_use]` attribute with no message, but returns a type already considered as `#[must_use]`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:15
   |
48 |   #[async_trait]
   |  _______________^
49 | | pub trait KeyringBackend: Send + Sync {
50 | |     fn name(&self) -> &str;
...  |
65 | |     /// 缺少凭据条目时，后端仍可用。
66 | |     async fn available(&self, key: &KeyringKey) -> bool {
   | |____^
   |
note: the return type is pinned boxed `futures::Future` trait object
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
help: remove `must_use`
  --> crates/kiana-config/src/auth/keyring/backend.rs:48:1
   |
48 | #[async_trait]
   | ^^^^^^^^^^^^^^
   = note: alternatively, you may add an explicit reason to the `must_use` attribute
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_must_use
   = note: this warning originates in the attribute macro `async_trait` (in Nightly builds, run with -Z macro-backtrace for more info)

warning: unnecessary closure used to substitute value for `Option::None`
    --> crates/kiana-config/src/models/resolver.rs:4145:29
     |
4145 |       let explicit_thinking = settings
     |  _____________________________^
4146 | |         .and_then(|_| model)
     | |____________________________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_lazy_evaluations
     = note: `#[warn(clippy::unnecessary_lazy_evaluations)]` on by default
help: use `and` instead
     |
4146 -         .and_then(|_| model)
4146 +         .and(model)
     |

warning: `kiana-config` (lib) generated 9 warnings (run `cargo clippy --fix --lib -p kiana-config -- --no-deps` to apply 1 suggestion)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 34s
```

### 云同步集成测试

```bash
cargo nextest run -p kiana-config --test cloud_sync_config --test-threads 4
```

退出码 0。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Finished `test` profile [unoptimized] target(s) in 1m 45s
────────────
 Nextest run ID 85c0c89d-ef5a-41f0-9d8c-5c01cf1084eb with nextest profile: default
    Starting 5 tests across 1 binary
        PASS [   0.008s] (1/5) kiana-config::cloud_sync_config configuration_classification_only_allows_known_portable_fields
        PASS [   0.008s] (2/5) kiana-config::cloud_sync_config invalid_device_policies_are_rejected
        PASS [   0.008s] (3/5) kiana-config::cloud_sync_config private_account_sync_requires_opt_in_and_machine_local_keys_cannot_sync
        PASS [   0.010s] (4/5) kiana-config::cloud_sync_config device_policy_round_trips_through_canonical_kiana_json
        PASS [   0.009s] (5/5) kiana-config::cloud_sync_config telemetry_admission_matches_every_tier_and_pipeline
────────────
     Summary [   0.018s] 5 tests run: 5 passed, 0 skipped
```

### 库单元测试

```bash
cargo nextest run -p kiana-config --lib --test-threads 4
```

退出码 101。

```text
    Blocking waiting for file lock on build directory
error: failed to create directory `/data/cargo-target/debug/.fingerprint/kiana-config-e758f18d1e0ef33f`

Caused by:
  No space left on device (os error 28)
error: command `/home/ctyun/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/cargo '--color=auto' test --no-run '--message-format=json-render-diagnostics' '--package=kiana-config' --lib` exited with code 101
```

### 工作树状态

```bash
git status --short -- crates/kiana-config/
```

退出码 0。

```text
 M crates/kiana-config/src/auth/keyring/auto.rs
 M crates/kiana-config/src/auth/keyring/macos_security.rs
 M crates/kiana-config/src/lib.rs
 M crates/kiana-config/src/settings/env.rs
 M crates/kiana-config/src/settings/managed_files.rs
 M crates/kiana-config/src/settings/mod.rs
 M crates/kiana-config/src/settings/strict.rs
 M crates/kiana-config/tests/auth_storage_keyring.rs
 M crates/kiana-config/tests/support/keyring.rs
?? crates/kiana-config/src/cloud_sync.rs
?? crates/kiana-config/src/settings/manager.rs
?? crates/kiana-config/src/settings/manager_file_loading.rs
?? crates/kiana-config/src/settings/manager_key_edit.rs
?? crates/kiana-config/src/settings/manager_key_validation.rs
?? crates/kiana-config/src/settings/manager_layers.rs
?? crates/kiana-config/src/settings/manager_migration.rs
?? crates/kiana-config/src/settings/manager_model.rs
?? crates/kiana-config/src/settings/manager_model_runtime.rs
?? crates/kiana-config/src/settings/manager_overrides.rs
?? crates/kiana-config/src/settings/manager_permissions.rs
?? crates/kiana-config/src/settings/manager_persistence.rs
?? crates/kiana-config/src/settings/manager_reload.rs
?? crates/kiana-config/src/settings/manager_resources.rs
?? crates/kiana-config/src/settings/manager_runtime.rs
?? crates/kiana-config/src/settings/manager_shell.rs
?? crates/kiana-config/src/settings/manager_state.rs
?? crates/kiana-config/src/settings/manager_telemetry.rs
?? crates/kiana-config/src/settings/manager_terminal.rs
?? crates/kiana-config/src/settings/manager_types.rs
?? crates/kiana-config/src/settings/manager_ui.rs
?? crates/kiana-config/src/settings/manager_writes.rs
?? crates/kiana-config/src/settings/merge.rs
?? crates/kiana-config/src/settings/raw_values.rs
?? crates/kiana-config/src/settings/tests.rs
?? crates/kiana-config/tests/cloud_sync_config.rs
```

### 库单元测试重试

首次运行因 `/data` 无可用空间而退出。重试保留任务书指定的四个环境变量，仅将编译中间目录设在 `/tmp`。

```bash
export CARGO_BUILD_BUILD_DIR=/tmp/kiana-w2-s2-lib-build.Wg30Kh
cargo nextest run -p kiana-config --lib --test-threads 4
```

退出码 100。

```text
    Blocking waiting for file lock on artifact directory
   Compiling proc-macro2 v1.0.107
   Compiling quote v1.0.47
   Compiling unicode-ident v1.0.27
   Compiling libc v0.2.190
   Compiling cfg-if v1.0.5
   Compiling autocfg v1.5.1
   Compiling memchr v2.8.3
   Compiling num-traits v0.2.19
   Compiling log v0.4.34
   Compiling stable_deref_trait v1.2.1
   Compiling shlex v2.0.1
   Compiling syn v3.0.9
   Compiling syn v2.0.119
   Compiling jobserver v0.1.35
   Compiling find-msvc-tools v0.1.15
   Compiling cc v1.10.0
   Compiling pkg-config v0.3.34
   Compiling pin-project-lite v0.2.17
   Compiling bytes v1.12.1
   Compiling itoa v1.0.18
   Compiling simd-adler32 v0.3.10
   Compiling errno v0.3.14
   Compiling mio v1.2.4
   Compiling futures-core v0.3.34
   Compiling equivalent v1.0.3
   Compiling writeable v0.6.4
   Compiling signal-hook-registry v1.4.8
   Compiling socket2 v0.6.5
   Compiling adler2 v2.0.1
   Compiling hashbrown v0.17.1
   Compiling crc32fast v1.5.0
   Compiling litemap v0.8.3
   Compiling synstructure v0.14.0
   Compiling futures-sink v0.3.34
   Compiling serde_core v1.0.229
   Compiling smallvec v1.16.4
   Compiling typenum v1.20.1
   Compiling cmake v0.1.58
   Compiling num-integer v0.1.47
   Compiling dunce v1.0.5
   Compiling fs_extra v1.3.0
   Compiling once_cell v1.21.4
   Compiling zerofrom-derive v0.1.8
   Compiling yoke-derive v0.8.4
   Compiling zerovec-derive v0.11.7
   Compiling displaydoc v0.2.7
   Compiling tokio-macros v2.7.2
   Compiling aws-lc-sys v0.46.0
   Compiling zerofrom v0.1.8
   Compiling tokio v1.54.1
   Compiling yoke v0.8.4
   Compiling zerovec v0.11.9
   Compiling zerotrie v0.2.5
   Compiling tinystr v0.8.5
   Compiling icu_locale_core v2.4.0
   Compiling potential_utf v0.1.6
   Compiling miniz_oxide v0.9.1
   Compiling utf8_iter v1.0.4
   Compiling flate2 v1.1.10
   Compiling icu_collections v2.4.0
   Compiling icu_provider v2.4.0
   Compiling num-bigint v0.4.6
   Compiling bitflags v2.13.2
   Compiling slab v0.4.12
   Compiling hybrid-array v0.4.15
   Compiling futures-channel v0.3.34
   Compiling http v1.5.0
   Compiling zeroize v1.9.1
   Compiling icu_properties_data v2.4.0
   Compiling icu_normalizer_data v2.4.0
   Compiling aws-lc-rs v1.18.2
   Compiling zmij v1.0.23
   Compiling thiserror v2.0.21
   Compiling indexmap v2.14.2
   Compiling thiserror-impl v2.0.21
   Compiling futures-macro v0.3.34
   Compiling crossbeam-utils v0.8.23
   Compiling futures-task v0.3.34
   Compiling bytemuck v1.25.2
   Compiling futures-io v0.3.34
   Compiling futures-util v0.3.34
   Compiling rustls-pki-types v1.15.1
   Compiling crypto-common v0.2.2
   Compiling block-buffer v0.12.1
   Compiling zstd-sys v2.1.2+zstd.1.5.7
   Compiling httparse v1.10.1
   Compiling utf16_iter v1.0.5
   Compiling zerocopy v0.8.63
   Compiling crossbeam-epoch v0.9.21
   Compiling foldhash v0.2.0
   Compiling write16 v1.0.0
   Compiling const-oid v0.10.2
   Compiling icu_normalizer v2.4.0
   Compiling icu_properties v2.4.0
   Compiling tokio-util v0.7.20
   Compiling zerocopy-derive v0.8.63
   Compiling getrandom v0.4.3
   Compiling serde v1.0.229
   Compiling percent-encoding v2.3.2
   Compiling paste v1.0.15
   Compiling rand_core v0.10.1
   Compiling crossbeam-deque v0.8.8
   Compiling untrusted v0.9.0
   Compiling cpufeatures v0.3.1
   Compiling rustls v0.23.46
   Compiling http-body v1.1.0
   Compiling tracing-core v0.1.36
   Compiling tracing-attributes v0.1.31
   Compiling serde_derive v1.0.229
   Compiling aho-corasick v1.1.5
   Compiling subtle v2.6.1
   Compiling regex-syntax v0.8.11
   Compiling serde_json v1.0.154
   Compiling either v1.19.0
   Compiling alloc-no-stdlib v3.0.0
   Compiling zstd-safe v8.2.0
   Compiling alloc-stdlib v0.3.0
   Compiling tracing v0.1.44
   Compiling regex-automata v0.4.18
   Compiling idna_adapter v1.2.2
   Compiling num-rational v0.4.2
   Compiling tower-service v0.3.3
   Compiling rayon-core v1.13.0
   Compiling fnv v1.0.7
   Compiling cmov v0.5.4
   Compiling atomic-waker v1.1.2
   Compiling try-lock v0.2.5
   Compiling h2 v0.4.20
   Compiling want v0.3.2
   Compiling ctutils v0.4.6
   Compiling idna v1.1.0
   Compiling brotli-decompressor v6.2.0
   Compiling form_urlencoded v1.2.2
   Compiling num-complex v0.4.6
   Compiling equator-macro v0.4.2
   Compiling base64 v0.23.1
   Compiling httpdate v1.0.3
   Compiling weezl v0.1.12
   Compiling getrandom v0.1.16
   Compiling libm v0.2.16
   Compiling equator v0.4.2
   Compiling hyper v1.12.0
   Compiling brotli v9.1.0
   Compiling url v2.5.8
   Compiling zstd v0.14.3
   Compiling digest v0.11.3
   Compiling miniz_oxide v0.8.9
   Compiling compression-core v0.4.34
   Compiling ipnet v2.12.2
   Compiling icu_locale_fallback_data v2.4.0
   Compiling anyhow v1.0.104
   Compiling openssl-probe v0.2.1
   Compiling rustls-native-certs v0.8.5
   Compiling hyper-util v0.1.21
   Compiling compression-codecs v0.4.46
   Compiling aligned-vec v0.6.4
   Compiling http-body-util v0.1.5
   Compiling sync_wrapper v1.0.2
   Compiling fdeflate v0.3.7
   Compiling iana-time-zone v0.1.65
   Compiling tower-layer v0.3.3
   Compiling rand_core v0.6.4
   Compiling color_quant v1.1.0
   Compiling siphasher v1.0.4
   Compiling arrayvec v0.7.8
   Compiling phf_shared v0.11.3
   Compiling rand v0.8.8
   Compiling tower v0.5.3
   Compiling rand_core v0.5.1
   Compiling v_frame v0.3.9
   Compiling async-compression v0.4.51
   Compiling rayon v1.12.0
   Compiling regex v1.13.1
   Compiling ppv-lite86 v0.2.21
   Compiling chacha20 v0.10.2
   Compiling safe_arch v0.7.4
   Compiling approx v0.5.1
   Compiling as-slice v0.2.1
   Compiling matrixmultiply v0.3.11
   Compiling built v0.8.1
   Compiling syn v1.0.109
   Compiling av-scenechange v0.14.1
   Compiling option-ext v0.2.0
   Compiling ryu v1.0.20
   Compiling bit-vec v0.8.0
   Compiling version_check v0.9.5
   Compiling bit-set v0.8.0
   Compiling pulp v0.22.3
   Compiling kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling rav1e v0.8.1
   Compiling dirs-sys v0.5.0
   Compiling aligned v0.4.3
   Compiling wide v0.7.33
   Compiling sha2 v0.11.1
   Compiling rand v0.10.3
   Compiling rand_chacha v0.2.2
   Compiling chrono v0.4.42
   Compiling toml v0.5.11
   Compiling icu_locale_fallback v2.4.0
   Compiling tower-http v0.6.11
   Compiling phf_generator v0.11.3
   Compiling sha1 v0.11.0
   Compiling futures-executor v0.3.34
   Compiling arg_enum_proc_macro v0.3.4
   Compiling async-trait v0.1.89
   Compiling profiling-procmacros v1.0.18
   Compiling no_std_io2 v0.9.4
   Compiling nom v8.0.0
   Compiling data-encoding v2.11.1
   Compiling jpeg-decoder v0.3.1
   Compiling foldhash v0.1.5
   Compiling icu_locale_data v2.4.0
   Compiling bitflags v1.3.2
   Compiling rawpointer v0.2.1
   Compiling quick-error v2.0.1
   Compiling pastey v0.1.1
   Compiling icu_collator_data v2.4.0
   Compiling tinyvec v1.13.3
   Compiling inotify-sys v0.1.8
   Compiling y4m v0.8.0
   Compiling allocator-api2 v0.2.21
   Compiling ttf-parser v0.15.2
   Compiling rustls-webpki v0.103.16
   Compiling icu_segmenter_data v2.4.0
   Compiling hashbrown v0.15.5
   Compiling av1-grain v0.2.5
   Compiling owned_ttf_parser v0.15.2
   Compiling unicode-normalization v0.1.26
   Compiling tiff v0.9.1
   Compiling png v0.17.16
   Compiling bitstream-io v4.10.0
   Compiling profiling v1.0.18
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling futures v0.3.34
   Compiling phf_macros v0.11.3
   Compiling find-crate v0.6.3
   Compiling rand v0.7.3
   Compiling simba v0.7.3
   Compiling dirs v6.0.0
   Compiling fancy-regex v0.16.2
   Compiling tokio-rustls v0.26.6
   Compiling hyper-rustls v0.27.10
   Compiling rustls-platform-verifier v0.7.1
   Compiling reqwest v0.13.5
   Compiling tungstenite v0.30.0
   Compiling maybe-rayon v0.1.1
   Compiling gif v0.13.3
   Compiling uuid v1.29.0
   Compiling itertools v0.14.0
   Compiling half v2.7.1
   Compiling raw-cpuid v11.6.0
   Compiling num-derive v0.4.2
   Compiling num-iter v0.1.46
   Compiling simd_helpers v0.1.0
   Compiling same-file v1.0.6
   Compiling thiserror v1.0.69
   Compiling new_debug_unreachable v1.0.6
   Compiling ab_glyph_rasterizer v0.1.10
   Compiling pulp-wasm-simd-flag v0.1.1
   Compiling custom_derive v0.1.7
   Compiling noop_proc_macro v0.3.0
   Compiling byteorder v1.5.0
   Compiling zune-core v0.5.3
   Compiling reborrow v0.5.5
   Compiling palette v0.6.1
   Compiling imgref v1.12.3
   Compiling loop9 v0.1.5
   Compiling zune-jpeg v0.5.15
   Compiling image v0.24.9
   Compiling conv v0.3.3
   Compiling rusttype v0.9.3
   Compiling walkdir v2.5.0
   Compiling num v0.4.3
   Compiling nalgebra v0.30.1
   Compiling kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
   Compiling tokio-tungstenite v0.30.0
   Compiling palette_derive v0.6.1
   Compiling rand_distr v0.2.2
   Compiling phf v0.11.3
   Compiling regress v0.10.4
   Compiling avif-serialize v0.8.9
   Compiling hmac v0.13.0
   Compiling itertools v0.10.5
   Compiling thiserror-impl v1.0.69
   Compiling zune-inflate v0.2.54
   Compiling bstr v1.13.1
   Compiling byteorder-lite v0.1.0
   Compiling time-core v0.1.9
   Compiling bit_field v0.10.3
   Compiling rgb v0.8.53
   Compiling deranged v0.5.9
   Compiling powerfmt v0.2.1
   Compiling fax v0.2.7
   Compiling hex v0.4.3
   Compiling lebe v0.5.3
   Compiling pxfm v0.1.30
   Compiling num-conv v0.2.2
   Compiling exr v1.74.2
   Compiling time v0.3.55
   Compiling tiff v0.11.3
   Compiling moxcms v0.8.1
   Compiling ravif v0.13.0
   Compiling image-webp v0.2.4
   Compiling globset v0.4.20
   Compiling imageproc v0.23.1
   Compiling icu_segmenter v2.4.0
   Compiling icu_collator v2.4.0
   Compiling inotify v0.11.5
   Compiling icu_locale v2.4.0
   Compiling gif v0.14.2
   Compiling png v0.18.1
   Compiling qoi v0.4.1
   Compiling notify-types v2.1.0
   Compiling instant v0.1.13
   Compiling perlin2d v0.2.6
   Compiling unicode-width v0.2.2
   Compiling rustix v1.1.5
   Compiling base64 v0.13.1
   Compiling unicode-segmentation v1.13.3
   Compiling mutate_once v0.1.2
   Compiling photon-rs v0.3.3
   Compiling kamadak-exif v0.6.1
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling image v0.25.10
   Compiling notify v8.2.1
   Compiling ignore v0.4.33
   Compiling semver v1.0.27
   Compiling linux-raw-sys v0.12.1
   Compiling mime v0.3.17
   Compiling glob v0.3.3
   Compiling num_cpus v1.17.0
   Compiling fastrand v2.5.0
   Compiling lazy_static v1.5.1
   Compiling deadpool-runtime v0.1.4
   Compiling deadpool v0.12.3
   Compiling tempfile v3.27.0
   Compiling assert-json-diff v2.0.2
   Compiling kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
   Compiling base64 v0.22.1
   Compiling wiremock v0.6.5
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Finished `test` profile [unoptimized] target(s) in 4m 51s
────────────
 Nextest run ID 3825ca85-18bf-410e-a8d8-88a1f52b8e79 with nextest profile: default
    Starting 129 tests across 1 binary
        PASS [   0.011s] (  1/129) kiana-config auth::keyring::linux_secret_tool::tests::lookup_distinguishes_a_missing_entry_from_a_dbus_failure
        PASS [   0.011s] (  2/129) kiana-config auth::keyring::linux_secret_tool::tests::store_argv_has_label_and_key_attributes
        PASS [   0.017s] (  3/129) kiana-config auth::keyring::backend::tests::command_pipes_stdin_and_drains_stdout
        PASS [   0.010s] (  4/129) kiana-config auth::keyring::macos_security::tests::macos_argv_and_stdin_follow_security_cli_contract
        PASS [   0.017s] (  5/129) kiana-config auth::keyring::macos_security::tests::macos_decodes_both_security_stdout_formats
        PASS [   0.012s] (  6/129) kiana-config auth::keyring::macos_security::tests::macos_distinguishes_missing_locked_and_unavailable
        PASS [   0.012s] (  7/129) kiana-config auth::keyring::tests::account_uses_safe_user_then_os_then_constant
        PASS [   0.012s] (  8/129) kiana-config auth::models_store::tests::falsy_entry_still_observes_an_aborted_signal
        PASS [   0.012s] (  9/129) kiana-config auth::keyring::tests::service_hash_is_stable_for_missing_agent_dir_and_symlink_aliases
        PASS [   0.015s] ( 10/129) kiana-config auth::models_store::tests::missing_entry_still_observes_an_aborted_signal
        PASS [   0.012s] ( 11/129) kiana-config auth::storage::tests::node_io_error_format_matches_node
        PASS [   0.013s] ( 12/129) kiana-config auth::storage::tests::lock_and_file_errors_carry_the_node_errno_code
        PASS [   0.012s] ( 13/129) kiana-config auth::storage::tests::permission_denied_lock_error_code_is_platform_specific
        PASS [   0.013s] ( 14/129) kiana-config auth_guidance::tests::login_help_is_three_verbatim_lines
        PASS [   0.013s] ( 15/129) kiana-config auth_guidance::tests::no_model_selected_message_wraps_the_help
        PASS [   0.015s] ( 16/129) kiana-config auth_guidance::tests::no_models_message_prefixes_the_help
        PASS [   0.013s] ( 17/129) kiana-config auth_guidance::tests::unknown_provider_uses_the_selected_model_wording
        PASS [   0.018s] ( 18/129) kiana-config cache::warmer::tests::cost_trimming_keeps_at_least_three_decimals
        PASS [   0.010s] ( 19/129) kiana-config cache::warmer::tests::decision_time_formats_hours_minutes_seconds
        PASS [   0.011s] ( 20/129) kiana-config cache::warmer::tests::dollars_use_three_decimals_and_sign_before_the_dollar
        PASS [   0.016s] ( 21/129) kiana-config cache::warmer::tests::delay_is_ninety_percent_with_ten_second_margin
        PASS [   0.010s] ( 22/129) kiana-config cache::warmer::tests::round_matches_js_half_up
        PASS [   0.010s] ( 23/129) kiana-config keybindings::key_id::tests::base_key_list_matches_the_ts_key_object
        PASS [   0.011s] ( 24/129) kiana-config keybindings::key_id::tests::accepts_the_documented_valid_bindings
        PASS [   0.014s] ( 25/129) kiana-config keybindings::key_id::tests::rejects_the_documented_invalid_bindings
        PASS [   0.013s] ( 26/129) kiana-config keybindings::schema::tests::property_descriptions_come_from_keybindings
        PASS [   0.011s] ( 27/129) kiana-config keybindings::tests::array_index_definition_matches_ecmascript
        PASS [   0.015s] ( 28/129) kiana-config keybindings::schema::tests::schema_has_all_properties_in_keybindings_order
        PASS [   0.011s] ( 29/129) kiana-config keybindings::tests::default_tables_have_expected_sizes
        PASS [   0.013s] ( 30/129) kiana-config keybindings::tests::migration_table_has_fifty_nine_entries
        PASS [   0.014s] ( 31/129) kiana-config keybindings::tests::platform_names_match_node
        PASS [   0.011s] ( 32/129) kiana-config keybindings::tests::sort_uses_utf16_code_units
        PASS [   0.012s] ( 33/129) kiana-config logging::tests::entry_format_and_single_line_sanitize_newlines
        PASS [   0.011s] ( 34/129) kiana-config logging::tests::failed_rotation_reopens_the_active_log_for_later_writes
        PASS [   0.010s] ( 35/129) kiana-config logging::tests::level_filter_follows_severity_order
        PASS [   0.011s] ( 36/129) kiana-config logging::tests::level_parsing_is_case_insensitive_and_defaults_to_info
        PASS [   0.011s] ( 37/129) kiana-config logging::tests::rolling_log_does_not_rotate_an_empty_file_even_for_a_long_line
        PASS [   0.015s] ( 38/129) kiana-config logging::tests::rolling_log_reopens_existing_file_with_its_current_length
        PASS [   0.012s] ( 39/129) kiana-config logging::tests::rolling_log_rotates_and_keeps_the_configured_number_of_files
        PASS [   0.010s] ( 40/129) kiana-config logging::tests::rotation_plan_shifts_newest_first_and_drops_oldest
        PASS [   0.011s] ( 41/129) kiana-config logging::tests::rotation_plan_with_one_file_only_removes_active_file
        PASS [   0.012s] ( 42/129) kiana-config logging::tests::rotation_plan_treats_zero_files_as_one
        PASS [   0.010s] ( 43/129) kiana-config logging::tests::should_rotate_accounts_for_incoming_bytes
        PASS [   0.010s] ( 44/129) kiana-config models::catalog_http::tests::encodes_uri_components_like_javascript
        PASS [   0.011s] ( 45/129) kiana-config models::catalog_http::tests::builds_the_catalog_url
        PASS [   0.011s] ( 46/129) kiana-config models::catalog_http::tests::parses_http_dates
        PASS [   0.011s] ( 47/129) kiana-config models::catalog_http::tests::parses_v8_absolute_date_forms
        PASS [   0.011s] ( 48/129) kiana-config models::config_file::tests::formats_required_paths_like_typebox
        PASS [   0.014s] ( 49/129) kiana-config models::catalog_http::tests::parses_v8_local_date_forms
        PASS [   0.015s] ( 50/129) kiana-config models::resolver::minimatch_10::tests::brace_expansions_match_the_reference
        PASS [   0.017s] ( 51/129) kiana-config models::resolver::minimatch_10::tests::brace_numeric_ranges_use_js_number_formatting
        PASS [   0.017s] ( 52/129) kiana-config models::resolver::minimatch_10::tests::dot_traversal_is_guarded
        PASS [   0.013s] ( 53/129) kiana-config models::resolver::minimatch_10::tests::glob_escapes_follow_the_minimatch_fast_paths
        PASS [   0.015s] ( 54/129) kiana-config models::resolver::minimatch_10::tests::nocase_uses_ecmascript_canonicalization
        PASS [   0.016s] ( 55/129) kiana-config models::resolver::tests::argv_decoding_is_lossy_like_process_argv
        PASS [   0.014s] ( 56/129) kiana-config models::resolver::tests::force_color_parses_arbitrarily_long_numeric_levels
        PASS [   0.011s] ( 57/129) kiana-config models::resolver::tests::is_alias_prefers_plain_ids_and_latest_over_dates
        PASS [   0.016s] ( 58/129) kiana-config models::resolver::tests::minimatch_matches_minimatch_semantics_for_the_documented_subset
        PASS [   0.013s] ( 59/129) kiana-config models::resolver::tests::split_provider_prefix_uses_the_longest_provider_id
        PASS [   0.016s] ( 60/129) kiana-config models::resolver::tests::split_thinking_suffix_uses_the_last_colon
        PASS [   0.016s] ( 61/129) kiana-config models::resolver::tests::thinking_level_validator_matches_extended_levels_plus_off
        PASS [   0.216s] ( 62/129) kiana-config models::resolver::minimatch_10::tests::edge_cases_match_minimatch
        FAIL [   0.435s] ( 63/129) kiana-config models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding
  stdout ───

    running 1 test
    test models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding ... FAILED

    failures:

    failures:
        models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 128 filtered out; finished in 0.42s

  stderr ───

    thread 'models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding' (8962) panicked at crates/kiana-config/src/models/runtime.rs:3660:14:
    bind loopback: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.012s] ( 64/129) kiana-config settings::deprecated::tests::deprecated_paths_and_replacements_are_declared
        PASS [   0.011s] ( 65/129) kiana-config settings::key_path::tests::dots_and_backslashes_in_keys_are_escaped
        PASS [   0.011s] ( 66/129) kiana-config settings::key_path::tests::nested_paths_are_dot_separated
        PASS [   0.394s] ( 67/129) kiana-config models::runtime::tests::runtime_injects_http_client_and_preserves_caller_fetch
        PASS [   0.015s] ( 68/129) kiana-config settings::layer_view::tests::empty_view_has_no_layers_and_empty_fingerprint
        PASS [   0.015s] ( 69/129) kiana-config settings::layer_view::tests::layer_view_parse_errors_do_not_expose_settings_values
        PASS [   0.011s] ( 70/129) kiana-config settings::layers::tests::arrays_use_the_key_table
        PASS [   0.012s] ( 71/129) kiana-config settings::layers::tests::cli_overlay_preserves_metadata_and_nulls_until_resolution
        PASS [   0.012s] ( 72/129) kiana-config settings::layers::tests::concat_arrays_deduplicate_and_keep_order
        PASS [   0.012s] ( 73/129) kiana-config settings::layers::tests::empty_allowlist_denies_everything
        PASS [   0.013s] ( 74/129) kiana-config settings::layers::tests::fingerprint_is_key_order_insensitive_and_value_sensitive
        PASS [   0.014s] ( 75/129) kiana-config settings::layers::tests::higher_layer_wins_across_all_sources
        PASS [   0.012s] ( 76/129) kiana-config settings::layers::tests::hooks_deduplicate_js_equivalent_timeouts
        PASS [   0.014s] ( 77/129) kiana-config settings::layers::tests::layer_fingerprints_are_per_layer
        PASS [   0.014s] ( 78/129) kiana-config settings::layers::tests::malformed_permission_arrays_preserve_managed_allow_ask_and_restrictive_rules
        PASS [   0.012s] ( 79/129) kiana-config settings::layers::tests::malformed_project_deny_preserves_all_array_denies
        PASS [   0.013s] ( 80/129) kiana-config settings::layers::tests::managed_hooks_only_drops_user_hooks
        PASS [   0.012s] ( 81/129) kiana-config settings::layers::tests::managed_permission_rules_only_keeps_deny_from_all_layers
        PASS [   0.016s] ( 82/129) kiana-config settings::layers::tests::managed_policy_keys_are_not_overridden_by_project
        PASS [   0.013s] ( 83/129) kiana-config settings::layers::tests::mcp_allow_deny_conflicts_reject_the_server
        PASS [   0.012s] ( 84/129) kiana-config settings::layers::tests::nested_permission_mcp_policy_keys_are_applied
        PASS [   0.014s] ( 85/129) kiana-config settings::layers::tests::non_array_mcp_allowlist_denies_every_server
        PASS [   0.012s] ( 86/129) kiana-config settings::layers::tests::null_mcp_lists_are_treated_as_absent
        PASS [   0.018s] ( 87/129) kiana-config settings::layers::tests::non_managed_mcp_deny_wins_over_managed_allowlist
        PASS [   0.015s] ( 88/129) kiana-config settings::layers::tests::replace_arrays_do_not_concatenate
        PASS [   0.016s] ( 89/129) kiana-config settings::layers::tests::objects_merge_recursively_and_scalars_override
        PASS [   0.013s] ( 90/129) kiana-config settings::layers::tests::strict_diagnostics_only_for_managed_layers
        PASS [   0.013s] ( 91/129) kiana-config settings::layers::tests::syntax_errors_fail_the_layer_with_line_and_column
        PASS [   0.011s] ( 92/129) kiana-config settings::layers::tests::wildcard_matching_is_linear_and_anchored
        PASS [   0.011s] ( 93/129) kiana-config settings::layers::tests::unparsable_mcp_deny_entries_deny_every_server
        PASS [   0.015s] ( 94/129) kiana-config settings::managed_files::tests::reads_from_pinned_directory_after_path_replacement
        PASS [   0.016s] ( 95/129) kiana-config settings::managed_files::tests::oversized_dropin_is_rejected_before_loading
        PASS [   0.014s] ( 96/129) kiana-config settings::managed_mdm::tests::parse_reg_query_stdout
        PASS [   0.026s] ( 97/129) kiana-config settings::permissions::tests::append_is_idempotent_for_identical_rules
        PASS [   0.016s] ( 98/129) kiana-config settings::permissions::tests::invalid_json_is_an_error_instead_of_overwriting
        PASS [   0.029s] ( 99/129) kiana-config settings::permissions::tests::append_preserves_other_fields_and_key_order
        PASS [   0.014s] (100/129) kiana-config settings::permissions::tests::local_null_values_do_not_override_base_settings
        PASS [   0.013s] (101/129) kiana-config settings::permissions::tests::merge_unions_rules_and_lets_local_mode_win
        PASS [   0.015s] (102/129) kiana-config settings::permissions::tests::symlinked_config_directory_is_not_followed
        PASS [   0.013s] (103/129) kiana-config settings::permissions::tests::symlinked_settings_files_are_not_followed
        PASS [   0.031s] (104/129) kiana-config settings::permissions::tests::null_permissions_is_treated_as_absent_when_appending
        PASS [   0.012s] (105/129) kiana-config settings::schema::tests::env_key_matches_snapshot
        PASS [   0.013s] (106/129) kiana-config settings::shell::tests::numbers_use_integer_value_and_representable_range
        PASS [   0.012s] (107/129) kiana-config settings::shell::tests::repaired_timeout_pair_stays_in_range
        PASS [   0.021s] (108/129) kiana-config settings::storage::tests::crash_and_cancel_rename_failure_cleans_up_temporary_file
        PASS [   0.012s] (109/129) kiana-config settings::storage::tests::node_fs_errors_use_node_code_description_and_syscall
        PASS [   0.041s] (110/129) kiana-config settings::storage::tests::migration_backups_use_numeric_suffixes_and_keep_the_newest_three
        PASS [   0.022s] (111/129) kiana-config settings::storage::tests::persist_failure_keeps_original_bytes
        PASS [   0.014s] (112/129) kiana-config settings::storage::tests::reading_a_directory_matches_the_node_message
        PASS [   0.017s] (113/129) kiana-config settings::storage::tests::writing_to_dev_full_matches_the_node_message
        PASS [   0.012s] (114/129) kiana-config settings::strict::tests::escaped_keys_are_located_through_the_escaped_path
        PASS [   0.012s] (115/129) kiana-config settings::strict::tests::legacy_settings_fields_are_not_unknown
        PASS [   0.016s] (116/129) kiana-config settings::strict::tests::locates_fields_after_deep_lenient_values
        PASS [   0.012s] (117/129) kiana-config settings::strict::tests::nested_policy_keys_and_extra_sections_are_not_unknown_fields
        PASS [   0.013s] (118/129) kiana-config settings::strict::tests::policy_keys_are_type_checked
        PASS [   0.013s] (119/129) kiana-config settings::strict::tests::reports_invalid_enum_value_and_nested_unknown_rule_field
        PASS [   0.014s] (120/129) kiana-config settings::strict::tests::reports_type_error_at_the_value_position
        PASS [   0.012s] (121/129) kiana-config settings::strict::tests::reports_unknown_field_with_line_column_and_key_path
        PASS [   0.012s] (122/129) kiana-config settings::strict::tests::syntax_errors_carry_one_based_line_and_column
        PASS [   0.015s] (123/129) kiana-config settings::strict::tests::valid_policy_document_has_no_diagnostics
        PASS [   0.030s] (124/129) kiana-config settings::tests::reload_keeps_settings_readable_while_waiting_for_storage
        PASS [   0.026s] (125/129) kiana-config settings::tests::revoking_project_trust_discards_a_pending_grant
        PASS [   0.019s] (126/129) kiana-config settings::tests::set_project_trusted_keeps_settings_readable_while_waiting_for_storage
        PASS [   0.024s] (127/129) kiana-config settings::versioning::tests::crash_and_cancel_after_version_backup_removes_only_new_backup
        PASS [   5.020s] (128/129) kiana-config auth::keyring::backend::tests::command_times_out_after_five_seconds
        PASS [   5.348s] (129/129) kiana-config models::resolver::minimatch_10::tests::golden_cases_match_minimatch
────────────
     Summary [   5.573s] 129 tests run: 128 passed, 1 failed, 0 skipped
        FAIL [   0.435s] ( 63/129) kiana-config models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding
error: test run failed
```

### 指定环境下的库测试复验

`/data` 恢复可用空间后，使用任务书给出的编译环境重新执行库单元测试。

```bash
cargo nextest run -p kiana-config --lib --test-threads 4
```

退出码 100。

```text
    Blocking waiting for file lock on build directory
    Blocking waiting for file lock on artifact directory
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Finished `test` profile [unoptimized] target(s) in 2m 55s
────────────
 Nextest run ID 800ca416-668b-4010-a31f-beb6468369c9 with nextest profile: default
    Starting 129 tests across 1 binary
        PASS [   0.012s] (  1/129) kiana-config auth::keyring::linux_secret_tool::tests::store_argv_has_label_and_key_attributes
        PASS [   0.012s] (  2/129) kiana-config auth::keyring::linux_secret_tool::tests::lookup_distinguishes_a_missing_entry_from_a_dbus_failure
        PASS [   0.017s] (  3/129) kiana-config auth::keyring::backend::tests::command_pipes_stdin_and_drains_stdout
        PASS [   0.013s] (  4/129) kiana-config auth::keyring::macos_security::tests::macos_argv_and_stdin_follow_security_cli_contract
        PASS [   0.013s] (  5/129) kiana-config auth::keyring::macos_security::tests::macos_decodes_both_security_stdout_formats
        PASS [   0.013s] (  6/129) kiana-config auth::keyring::macos_security::tests::macos_distinguishes_missing_locked_and_unavailable
        PASS [   0.010s] (  7/129) kiana-config auth::keyring::tests::account_uses_safe_user_then_os_then_constant
        PASS [   0.013s] (  8/129) kiana-config auth::keyring::tests::service_hash_is_stable_for_missing_agent_dir_and_symlink_aliases
        PASS [   0.010s] (  9/129) kiana-config auth::models_store::tests::falsy_entry_still_observes_an_aborted_signal
        PASS [   0.010s] ( 10/129) kiana-config auth::models_store::tests::missing_entry_still_observes_an_aborted_signal
        PASS [   0.010s] ( 11/129) kiana-config auth::storage::tests::lock_and_file_errors_carry_the_node_errno_code
        PASS [   0.009s] ( 12/129) kiana-config auth::storage::tests::node_io_error_format_matches_node
        PASS [   0.009s] ( 13/129) kiana-config auth::storage::tests::permission_denied_lock_error_code_is_platform_specific
        PASS [   0.009s] ( 14/129) kiana-config auth_guidance::tests::login_help_is_three_verbatim_lines
        PASS [   0.010s] ( 15/129) kiana-config auth_guidance::tests::no_model_selected_message_wraps_the_help
        PASS [   0.009s] ( 16/129) kiana-config auth_guidance::tests::no_models_message_prefixes_the_help
        PASS [   0.010s] ( 17/129) kiana-config auth_guidance::tests::unknown_provider_uses_the_selected_model_wording
        PASS [   0.010s] ( 18/129) kiana-config cache::warmer::tests::cost_trimming_keeps_at_least_three_decimals
        PASS [   0.009s] ( 19/129) kiana-config cache::warmer::tests::decision_time_formats_hours_minutes_seconds
        PASS [   0.009s] ( 20/129) kiana-config cache::warmer::tests::delay_is_ninety_percent_with_ten_second_margin
        PASS [   0.011s] ( 21/129) kiana-config cache::warmer::tests::round_matches_js_half_up
        PASS [   0.014s] ( 22/129) kiana-config cache::warmer::tests::dollars_use_three_decimals_and_sign_before_the_dollar
        PASS [   0.013s] ( 23/129) kiana-config keybindings::key_id::tests::accepts_the_documented_valid_bindings
        PASS [   0.012s] ( 24/129) kiana-config keybindings::key_id::tests::base_key_list_matches_the_ts_key_object
        PASS [   0.010s] ( 25/129) kiana-config keybindings::key_id::tests::rejects_the_documented_invalid_bindings
        PASS [   0.016s] ( 26/129) kiana-config keybindings::schema::tests::property_descriptions_come_from_keybindings
        PASS [   0.011s] ( 27/129) kiana-config keybindings::tests::array_index_definition_matches_ecmascript
        PASS [   0.014s] ( 28/129) kiana-config keybindings::schema::tests::schema_has_all_properties_in_keybindings_order
        PASS [   0.011s] ( 29/129) kiana-config keybindings::tests::default_tables_have_expected_sizes
        PASS [   0.011s] ( 30/129) kiana-config keybindings::tests::migration_table_has_fifty_nine_entries
        PASS [   0.011s] ( 31/129) kiana-config keybindings::tests::platform_names_match_node
        PASS [   0.011s] ( 32/129) kiana-config keybindings::tests::sort_uses_utf16_code_units
        PASS [   0.015s] ( 33/129) kiana-config logging::tests::entry_format_and_single_line_sanitize_newlines
        PASS [   0.014s] ( 34/129) kiana-config logging::tests::failed_rotation_reopens_the_active_log_for_later_writes
        PASS [   0.014s] ( 35/129) kiana-config logging::tests::level_filter_follows_severity_order
        PASS [   0.014s] ( 36/129) kiana-config logging::tests::level_parsing_is_case_insensitive_and_defaults_to_info
        PASS [   0.013s] ( 37/129) kiana-config logging::tests::rolling_log_does_not_rotate_an_empty_file_even_for_a_long_line
        PASS [   0.011s] ( 38/129) kiana-config logging::tests::rolling_log_reopens_existing_file_with_its_current_length
        PASS [   0.012s] ( 39/129) kiana-config logging::tests::rotation_plan_shifts_newest_first_and_drops_oldest
        PASS [   0.013s] ( 40/129) kiana-config logging::tests::rolling_log_rotates_and_keeps_the_configured_number_of_files
        PASS [   0.015s] ( 41/129) kiana-config logging::tests::rotation_plan_treats_zero_files_as_one
        PASS [   0.013s] ( 42/129) kiana-config logging::tests::rotation_plan_with_one_file_only_removes_active_file
        PASS [   0.014s] ( 43/129) kiana-config logging::tests::should_rotate_accounts_for_incoming_bytes
        PASS [   0.014s] ( 44/129) kiana-config models::catalog_http::tests::builds_the_catalog_url
        PASS [   0.011s] ( 45/129) kiana-config models::catalog_http::tests::encodes_uri_components_like_javascript
        PASS [   0.011s] ( 46/129) kiana-config models::catalog_http::tests::parses_http_dates
        PASS [   0.012s] ( 47/129) kiana-config models::catalog_http::tests::parses_v8_absolute_date_forms
        PASS [   0.012s] ( 48/129) kiana-config models::catalog_http::tests::parses_v8_local_date_forms
        PASS [   0.011s] ( 49/129) kiana-config models::config_file::tests::formats_required_paths_like_typebox
        PASS [   0.014s] ( 50/129) kiana-config models::resolver::minimatch_10::tests::dot_traversal_is_guarded
        PASS [   0.020s] ( 51/129) kiana-config models::resolver::minimatch_10::tests::brace_expansions_match_the_reference
        PASS [   0.018s] ( 52/129) kiana-config models::resolver::minimatch_10::tests::brace_numeric_ranges_use_js_number_formatting
        PASS [   0.019s] ( 53/129) kiana-config models::resolver::minimatch_10::tests::glob_escapes_follow_the_minimatch_fast_paths
        PASS [   0.018s] ( 54/129) kiana-config models::resolver::minimatch_10::tests::nocase_uses_ecmascript_canonicalization
        PASS [   0.012s] ( 55/129) kiana-config models::resolver::tests::argv_decoding_is_lossy_like_process_argv
        PASS [   0.011s] ( 56/129) kiana-config models::resolver::tests::force_color_parses_arbitrarily_long_numeric_levels
        PASS [   0.012s] ( 57/129) kiana-config models::resolver::tests::is_alias_prefers_plain_ids_and_latest_over_dates
        PASS [   0.020s] ( 58/129) kiana-config models::resolver::tests::minimatch_matches_minimatch_semantics_for_the_documented_subset
        PASS [   0.012s] ( 59/129) kiana-config models::resolver::tests::split_provider_prefix_uses_the_longest_provider_id
        PASS [   0.011s] ( 60/129) kiana-config models::resolver::tests::split_thinking_suffix_uses_the_last_colon
        PASS [   0.012s] ( 61/129) kiana-config models::resolver::tests::thinking_level_validator_matches_extended_levels_plus_off
        PASS [   0.167s] ( 62/129) kiana-config models::resolver::minimatch_10::tests::edge_cases_match_minimatch
        PASS [   0.359s] ( 63/129) kiana-config models::runtime::tests::runtime_injects_http_client_and_preserves_caller_fetch
        PASS [   0.011s] ( 64/129) kiana-config settings::deprecated::tests::deprecated_paths_and_replacements_are_declared
        PASS [   0.012s] ( 65/129) kiana-config settings::key_path::tests::dots_and_backslashes_in_keys_are_escaped
        FAIL [   0.424s] ( 66/129) kiana-config models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding
  stdout ───

    running 1 test
    test models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding ... FAILED

    failures:

    failures:
        models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 128 filtered out; finished in 0.41s

  stderr ───

    thread 'models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding' (505) panicked at crates/kiana-config/src/models/runtime.rs:3660:14:
    bind loopback: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.012s] ( 67/129) kiana-config settings::key_path::tests::nested_paths_are_dot_separated
        PASS [   0.011s] ( 68/129) kiana-config settings::layer_view::tests::empty_view_has_no_layers_and_empty_fingerprint
        PASS [   0.010s] ( 69/129) kiana-config settings::layers::tests::arrays_use_the_key_table
        PASS [   0.014s] ( 70/129) kiana-config settings::layer_view::tests::layer_view_parse_errors_do_not_expose_settings_values
        PASS [   0.014s] ( 71/129) kiana-config settings::layers::tests::cli_overlay_preserves_metadata_and_nulls_until_resolution
        PASS [   0.015s] ( 72/129) kiana-config settings::layers::tests::concat_arrays_deduplicate_and_keep_order
        PASS [   0.011s] ( 73/129) kiana-config settings::layers::tests::empty_allowlist_denies_everything
        PASS [   0.011s] ( 74/129) kiana-config settings::layers::tests::fingerprint_is_key_order_insensitive_and_value_sensitive
        PASS [   0.014s] ( 75/129) kiana-config settings::layers::tests::higher_layer_wins_across_all_sources
        PASS [   0.012s] ( 76/129) kiana-config settings::layers::tests::hooks_deduplicate_js_equivalent_timeouts
        PASS [   0.012s] ( 77/129) kiana-config settings::layers::tests::layer_fingerprints_are_per_layer
        PASS [   0.012s] ( 78/129) kiana-config settings::layers::tests::malformed_permission_arrays_preserve_managed_allow_ask_and_restrictive_rules
        PASS [   0.010s] ( 79/129) kiana-config settings::layers::tests::managed_hooks_only_drops_user_hooks
        PASS [   0.012s] ( 80/129) kiana-config settings::layers::tests::malformed_project_deny_preserves_all_array_denies
        PASS [   0.011s] ( 81/129) kiana-config settings::layers::tests::managed_permission_rules_only_keeps_deny_from_all_layers
        PASS [   0.011s] ( 82/129) kiana-config settings::layers::tests::managed_policy_keys_are_not_overridden_by_project
        PASS [   0.012s] ( 83/129) kiana-config settings::layers::tests::mcp_allow_deny_conflicts_reject_the_server
        PASS [   0.012s] ( 84/129) kiana-config settings::layers::tests::nested_permission_mcp_policy_keys_are_applied
        PASS [   0.011s] ( 85/129) kiana-config settings::layers::tests::non_array_mcp_allowlist_denies_every_server
        PASS [   0.014s] ( 86/129) kiana-config settings::layers::tests::non_managed_mcp_deny_wins_over_managed_allowlist
        PASS [   0.014s] ( 87/129) kiana-config settings::layers::tests::null_mcp_lists_are_treated_as_absent
        PASS [   0.015s] ( 88/129) kiana-config settings::layers::tests::objects_merge_recursively_and_scalars_override
        PASS [   0.013s] ( 89/129) kiana-config settings::layers::tests::replace_arrays_do_not_concatenate
        PASS [   0.013s] ( 90/129) kiana-config settings::layers::tests::strict_diagnostics_only_for_managed_layers
        PASS [   0.015s] ( 91/129) kiana-config settings::layers::tests::syntax_errors_fail_the_layer_with_line_and_column
        PASS [   0.017s] ( 92/129) kiana-config settings::layers::tests::unparsable_mcp_deny_entries_deny_every_server
        PASS [   0.012s] ( 93/129) kiana-config settings::layers::tests::wildcard_matching_is_linear_and_anchored
        PASS [   0.012s] ( 94/129) kiana-config settings::managed_files::tests::oversized_dropin_is_rejected_before_loading
        PASS [   0.011s] ( 95/129) kiana-config settings::managed_files::tests::reads_from_pinned_directory_after_path_replacement
        PASS [   0.011s] ( 96/129) kiana-config settings::managed_mdm::tests::parse_reg_query_stdout
        PASS [   0.025s] ( 97/129) kiana-config settings::permissions::tests::append_is_idempotent_for_identical_rules
        PASS [   0.032s] ( 98/129) kiana-config settings::permissions::tests::append_preserves_other_fields_and_key_order
        PASS [   0.013s] ( 99/129) kiana-config settings::permissions::tests::invalid_json_is_an_error_instead_of_overwriting
        PASS [   0.012s] (100/129) kiana-config settings::permissions::tests::merge_unions_rules_and_lets_local_mode_win
        PASS [   0.014s] (101/129) kiana-config settings::permissions::tests::local_null_values_do_not_override_base_settings
        PASS [   0.013s] (102/129) kiana-config settings::permissions::tests::symlinked_config_directory_is_not_followed
        PASS [   0.025s] (103/129) kiana-config settings::permissions::tests::null_permissions_is_treated_as_absent_when_appending
        PASS [   0.014s] (104/129) kiana-config settings::permissions::tests::symlinked_settings_files_are_not_followed
        PASS [   0.013s] (105/129) kiana-config settings::schema::tests::env_key_matches_snapshot
        PASS [   0.013s] (106/129) kiana-config settings::shell::tests::numbers_use_integer_value_and_representable_range
        PASS [   0.013s] (107/129) kiana-config settings::shell::tests::repaired_timeout_pair_stays_in_range
        PASS [   0.021s] (108/129) kiana-config settings::storage::tests::crash_and_cancel_rename_failure_cleans_up_temporary_file
        PASS [   0.016s] (109/129) kiana-config settings::storage::tests::node_fs_errors_use_node_code_description_and_syscall
        PASS [   0.034s] (110/129) kiana-config settings::storage::tests::migration_backups_use_numeric_suffixes_and_keep_the_newest_three
        PASS [   0.012s] (111/129) kiana-config settings::storage::tests::reading_a_directory_matches_the_node_message
        PASS [   0.023s] (112/129) kiana-config settings::storage::tests::persist_failure_keeps_original_bytes
        PASS [   0.011s] (113/129) kiana-config settings::strict::tests::escaped_keys_are_located_through_the_escaped_path
        PASS [   0.021s] (114/129) kiana-config settings::storage::tests::writing_to_dev_full_matches_the_node_message
        PASS [   0.014s] (115/129) kiana-config settings::strict::tests::legacy_settings_fields_are_not_unknown
        PASS [   0.020s] (116/129) kiana-config settings::strict::tests::locates_fields_after_deep_lenient_values
        PASS [   0.013s] (117/129) kiana-config settings::strict::tests::nested_policy_keys_and_extra_sections_are_not_unknown_fields
        PASS [   0.013s] (118/129) kiana-config settings::strict::tests::policy_keys_are_type_checked
        PASS [   0.015s] (119/129) kiana-config settings::strict::tests::reports_invalid_enum_value_and_nested_unknown_rule_field
        PASS [   0.016s] (120/129) kiana-config settings::strict::tests::reports_type_error_at_the_value_position
        PASS [   0.012s] (121/129) kiana-config settings::strict::tests::reports_unknown_field_with_line_column_and_key_path
        PASS [   0.014s] (122/129) kiana-config settings::strict::tests::syntax_errors_carry_one_based_line_and_column
        PASS [   0.014s] (123/129) kiana-config settings::strict::tests::valid_policy_document_has_no_diagnostics
        PASS [   0.017s] (124/129) kiana-config settings::tests::revoking_project_trust_discards_a_pending_grant
        PASS [   0.018s] (125/129) kiana-config settings::tests::reload_keeps_settings_readable_while_waiting_for_storage
        PASS [   0.016s] (126/129) kiana-config settings::tests::set_project_trusted_keeps_settings_readable_while_waiting_for_storage
        PASS [   0.023s] (127/129) kiana-config settings::versioning::tests::crash_and_cancel_after_version_backup_removes_only_new_backup
        PASS [   5.014s] (128/129) kiana-config auth::keyring::backend::tests::command_times_out_after_five_seconds
        PASS [   5.425s] (129/129) kiana-config models::resolver::minimatch_10::tests::golden_cases_match_minimatch
────────────
     Summary [   5.642s] 129 tests run: 128 passed, 1 failed, 0 skipped
        FAIL [   0.424s] ( 66/129) kiana-config models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding
error: test run failed
```
