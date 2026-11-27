## 目标

实现 WP03-AC25：`kiana doctor --json` 的 `config` 子树给出配置层级视图，人读输出包含同一张层级表，并用两个 insta 快照锁住形状：

- 顶层精确为 `{"ok":bool,"checks":[...],"config":{"fingerprint":"sha256:<64hex>","layers":[...],"watch":{...},"audit":{...}}}`。
- `layers` 按优先级升序，覆盖 `ConfigLayerSource::ALL` 的**全部 11 层**。
- 每层条目键序固定为 `{source,path,exists,keys,fingerprint,strict,applied,diagnostics}`。
- 未知键诊断出现在 `layers[project].diagnostics`。
- `config.fingerprint` 是**原始层**聚合指纹，不触发迁移。
- exit code 仍遵守“任一 FAIL → 1、WARN 不影响”。
- 输出不含任何凭据值。
- 快照 `crates/kiana-coding-agent/tests/snapshots/doctor__json_layers.snap` 与
  `doctor__layers_human.snap` 入库。

本切片**不含** AC26（`/config`、`/doctor`、命令表 25 → 27、`InteractiveModeOptions.doctor_checks` 注入），那些在 S8b。

## 背景与现状

- 主计划 AC25 写于 `ConfigLayerSource::ALL` 还是 9 层的时期；现状 `crates/kiana-config/src/settings/layers.rs:134`
  已有 **11 层**（`builtin、env-default、system、managed、enterprise、user、project、local、profile、cli-flag、session`，
  precedence 0/5/10/20/30/40/50/60/65/70/80）。任务书与最终报告必须写明这个数字漂移，按 11 层实现。
  同理：AC26 的“11 项检查”现状是 13 项、斜杠表是 25 项——这两条属于 S8b，本切片只在报告里提醒。
- 计划给出的实现口径是“`value`/`diagnostics` 取 `ConfigLayers::load_standard` 默认模式的原始层”。但默认模式由
  `LayerLoadMode::default_for` 决定：非策略层是 `Lenient`，而 `parse_file_text` 的 Lenient 分支只跑
  `validate_settings_records`（仅 `env`/`profiles`），根层的 `UnknownField` 只在 `Strict` 分支
  （`parse_strict_settings`）产生。也就是说，照字面实现无法满足 AC25 的
  “未知键诊断出现在 `layers[project].diagnostics`”。
  **本切片的决定（观察性 AC 优先于代码级口径）**：层的值、键数、指纹仍取默认模式的栈；诊断单独用
  `LayerLoadMode::Strict` 对**存在的文件层**重新加载一次收集。由此 Lenient 文件会多出类型/未知键等严格诊断，
  这是有意偏离，写进报告第 4、5 节。
- `ConfigLayerView` 放在 `kiana-config`（`settings/layer_view.rs`），而不是计划字面的 coding-agent 内：
  `kiana-interactive` 依赖 `kiana-config` 但不依赖 `kiana-coding-agent`，S8b 的 `/doctor` 需要实时配置视图；
  coding-agent 只保留薄包装 `collect_config_layers(cwd)`。
- 现有 render 签名 `render_report(&[Check])` / `render_json_report(&[Check])` 有 5 个调用点：
  `crates/kiana-coding-agent/src/doctor.rs` 的 3 个单测与 `crates/kiana-coding-agent/tests/doctor.rs`
  的 2 处。本切片统一改成带 `&ConfigLayerView` 参数，不保留旧签名、不放宽断言。
- `kiana-coding-agent/tests/doctor.rs` 的现有用例通过 `run_doctor` 子进程运行（`env_clear` +
  `KIANA_CODING_AGENT_DIR=<root>/agent`、`KIANA_PACKAGE_DIR`、`KIANA_SANDBOX=none` 等）。
  `ConfigPaths::default()` 的 `user_settings` 来自 `kiana_core::config::get_settings_path()`，
  受 `KIANA_CODING_AGENT_DIR` 影响，与子进程的 agent 目录一致。本机 `/etc/kiana` 不存在。
- `ConfigLayer::load_file` 走 `open_settings_file`（只读 `O_NONBLOCK`，不写不锁），doctor 的只读约束不受影响。
- 既有 fmt 基线（不得新增差异）：`cargo fmt --check -p kiana-core` 有 3 处 `Diff in`
  （`src/file_lock.rs:52`、`src/file_lock.rs:108`、`src/lib.rs:122` 的模块乱序）；
  `-p kiana-config` 与 `-p kiana-coding-agent` 均为零输出。
- 依赖约束：`kiana-config` 的 `[dependencies]` 已含 `sha2`、`serde_json`、`kiana-json`、`tempfile`；
  `kiana-core` 已含 `serde_json`、`kiana-json`；本切片不新增依赖、不改 `Cargo.toml`/`Cargo.lock`。

## 设计决定

### D1 `crates/kiana-core/src/doctor.rs`（新建）

把 coding-agent 的 doctor 共享类型上移，供 S8b 的 `kiana-interactive` 使用（interactive 不依赖 coding-agent）：

- 原样搬迁（签名、derive、doc 注释保持，只改成中文文档注释即可）：
  - `pub enum CheckStatus { Ok, Warn, Fail }`，`#[derive(Clone, Copy, Debug, PartialEq, Eq)]`；
    `pub fn label`、`pub fn json_label`、`pub fn prefix` 三个方法都是 `pub`（coding-agent 的渲染函数要用）。
  - `pub struct Check { pub name: &'static str, pub status: CheckStatus, pub detail: String, pub hint: Option<String> }`
    与 `ok`/`warn`/`fail` 三个构造器。
  - `pub struct Summary { pub ok: usize, pub warn: usize, pub fail: usize }`（derive 含 `Default`）。
  - `pub fn summarize(&[Check]) -> Summary`。
  - `pub fn exit_code(&[Check]) -> i32`。
  - `pub fn summary_has_failure(&[Check]) -> bool`（原来是私有，改为 `pub`）。
- 模块头 `//!` 用中文说明：这是 `kiana doctor` 的共享结果类型，供 coding-agent CLI 与 interactive
  斜杠命令复用；不依赖 `diagnostics.rs`（那里是冻结序列化契约的 ResourceCollision/ResourceDiagnostic）。
- `crates/kiana-core/src/lib.rs`：在 `pub mod diagnostics;` 与 `pub mod event_bus;` 之间插入
  `pub mod doctor;`（保持字母序，不新增 fmt 差异）。
- 加一个 `#[cfg(test)] mod tests`，含用例 `summary_and_exit_code_follow_statuses`：
  构造 ok/warn/fail 三条，断言 `summarize` 计数与 `exit_code`（有 FAIL → 1，只有 OK/WARN → 0）。
  这既覆盖搬迁代码，也保证 `cargo nextest run -p kiana-core --lib doctor` 有匹配用例。
- `crates/kiana-coding-agent/src/doctor.rs`：删除本地上述定义，改为
  `pub use kiana_core::doctor::{Check, CheckStatus, Summary, exit_code, summarize, summary_has_failure};`
  （`pub use` 同时把名字带进本模块作用域）。`CONFIG_AUDIT_CHECK`/`CONFIG_WATCH_CHECK` 与所有
  `collect_checks` 逻辑留在原处。

### D2 `crates/kiana-config/src/settings/layer_view.rs`（新建）

公开两个类型（字段 `pub`，`#[derive(Debug, Clone)]`）：

```rust
pub struct ConfigLayerViewEntry {
    pub source: ConfigLayerSource,
    pub path: Option<PathBuf>,
    pub exists: bool,
    pub keys: usize,
    pub fingerprint: Option<String>,
    pub strict: bool,
    pub applied: bool,
    pub diagnostics: Vec<StrictDiagnostic>,
}

pub struct ConfigLayerView {
    fingerprint: String,
    layers: Vec<ConfigLayerViewEntry>,
}
```

方法：

- `pub fn collect(cwd: &Path) -> Self`：`Self::collect_with_paths(cwd, &ConfigPaths::default())`。
- `pub fn collect_with_paths(cwd: &Path, paths: &ConfigPaths) -> Self`：
  1. `let (stack, _errors) = ConfigLayers::with_paths(cwd, paths);`
     这是默认模式的层栈：**不含 Builtin**，含 EnvDefault（仅当进程环境有映射键时）与存在且解析成功的文件层。
  2. `let (_, _, aggregate) = ConfigLayers::load_for_validation(cwd, paths, |_| true);`
     得到原始层聚合指纹（排除 EnvDefault 与解析失败的文件）。
  3. `let mut applied_by_source = HashMap::new();`
     `if let Ok(merged) = stack.resolve() { for fp in merged.layer_fingerprints() { applied_by_source.insert(fp.source, fp.applied); } }`
     （按低→高顺序插入，后写覆盖；`resolve()` 失败则映射为空）。
  4. 对 `ConfigLayerSource::ALL` 的每个 `source`：
     - `let location = source.standard_path_with(paths, cwd);`
     - `let exists = location.as_deref().is_some_and(Path::exists);`
     - `let stack_layer = stack.layers().iter().rev().find(|layer| layer.source == source);`
     - `diagnostics`：
       - `exists` 为真时，用 `ConfigLayer::load_file(source, location.as_ref().expect("exists"), LayerLoadMode::Strict)`
         重新加载**仅用于诊断**：`Ok(Some(layer)) => layer.diagnostics`；
         `Err(LayerLoadError::Parse(diag)) => vec![*diag]`；`Ok(None)` 或 `Err(LayerLoadError::Io { .. }) => Vec::new()`。
       - `exists` 为假时为空 `Vec::new()`。
     - `keys`：`stack_layer.and_then(|layer| layer.value.as_object()).map_or(0, Map::len)`（非对象按 0）。
     - `fingerprint`：`stack_layer.map(ConfigLayer::fingerprint)`（缺失文件、Builtin/EnvDefault 都是 `None`）。
     - `strict`：`source.is_strict_by_default()`（只有 System/Managed/Enterprise 为 true）。
     - `applied`：`applied_by_source.get(&source).copied().unwrap_or(!exists)`。
       即：不存在的层/内存层为 true；存在但未进入 `resolve()` 的层（解析失败或被拒）为 false。
     - `path`：`exists` 为真时 `location`，否则 `None`（AC25 要求内存层与不存在的文件层都是 `path:null`）。
  5. `Self { fingerprint: aggregate, layers }`。
- `pub fn empty() -> Self`：`fingerprint` 为**空输入**的 SHA-256（`sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`），
  `layers` 为空。`layers.rs` 的 `finish_fingerprint` 是私有函数，不要改 `layers.rs`：
  在 `layer_view.rs` 内用 `sha2::Sha256::digest([])` 自算，并写一个私有 hex 格式化 helper（格式与
  `finish_fingerprint` 相同：`sha256:` + 64 位小写十六进制）。
- `pub fn fingerprint(&self) -> &str`、`pub fn layers(&self) -> &[ConfigLayerViewEntry]`。
- `pub fn to_json_value(&self) -> Value`：
  - 顶层键序 `{fingerprint, layers}`。
  - 每层键序 `{source, path, exists, keys, fingerprint, strict, applied, diagnostics}`；
    `source` 用 `ConfigLayerSource::as_str()`（kebab-case）；`path` 为字符串或 `null`；
    `fingerprint` 为字符串或 `null`。
  - 诊断投影键序 `{file, line, column, keyPath, code, severity, message}`：
    `file` 用 `diagnostic.file.to_string_lossy()`，`keyPath` 用 `diagnostic.key_path`，
    `code` 用 `diagnostic.code`，`severity` 用 `diagnostic.severity.as_str()`（见 D3），
    `message` 用 `diagnostic.message`。**不要**输出 `suggestion`/`doc_link`/`kind`/`range`。
  - 用 `serde_json::json!` 构造 `Value` 即可（本函数只构造值；真正写协议的序列化由 coding-agent 走
    `kiana_json::stringify`）。
- 模块头 `//!` 用中文说明：这是 doctor 的只读层级视图；值/键数/指纹取默认模式栈，诊断用 Strict 重载；
  视图不含凭据值。
- `crates/kiana-config/src/settings/mod.rs`：在 `pub mod layers;` 之后插入 `pub mod layer_view;`；
  在 `pub use crate::settings::layers::{ConfigLayersError, ConfigPaths};` 附近加
  `pub use crate::settings::layer_view::{ConfigLayerView, ConfigLayerViewEntry};`。
- 模块内加 `#[cfg(test)] mod tests`，至少一个用例 `empty_view_has_no_layers_and_empty_fingerprint`：
  断言 `empty()` 的 `fingerprint()` 是上面那个常量、`layers()` 为空，且 `to_json_value()` 等于
  `json!({"fingerprint": <常量>, "layers": []})`。

### D3 `Severity::as_str`

`crates/kiana-config/src/settings/strict.rs` 的 `Severity`（`Warning`/`Error`）当前没有方法。新增：

```rust
impl Severity {
    /// 稳定字符串（协议/报告用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}
```

### D4 coding-agent 的渲染与采集

`crates/kiana-coding-agent/src/doctor.rs`：

- `use kiana_config::settings::ConfigLayerView;`（用 settings 的 re-export 路径）。
- `pub fn render_config_layers(view: &ConfigLayerView) -> String`，返回**不带结尾换行**的块；
  `view.layers()` 为空时返回空串。逐字格式：

```text
Config layers (low to high precedence):
  <source> path=<path|-> exists=<bool> keys=<n> fingerprint=<fp|-> strict=<bool> applied=<bool>
    diagnostic: <code> at <key_path|(root)> (line <line>, column <column>): <message>
Config fingerprint: <sha256:...>
```

  层行固定两个空格缩进；诊断行四个空格缩进；`path`/`fingerprint` 缺失时写 `-`
  （不是 `null`）；布尔写 `true`/`false`；`key_path` 为空写 `(root)`。人读文案沿用既有 doctor 的英文面。
- `pub fn render_report(checks: &[Check], layers: &ConfigLayerView) -> String`：在原有输出中，
  所有 check 行之后、`\nSummary: ...` 之前插入层级块。精确拼接：
  检查行各以 `\n` 结尾后，先 `push('\n')`（产生一个空行），再 `push_str(&block)`，
  再 `push('\n')`（结束 `Config fingerprint:` 行），然后照旧 `push_str("\nSummary: ...")`。
  块为空时输出与现状逐字一致。
- `pub fn render_json_report(checks: &[Check], layers: &ConfigLayerView) -> String`：
  `let mut config = layers.to_json_value();`，若是对象则依次 `insert("watch", watch)`、`insert("audit", audit)`，
  使 `config` 键序为 `{fingerprint, layers, watch, audit}`；再
  `kiana_json::stringify(&json!({"ok": ..., "checks": rows, "config": config}))`。
  `audit`/`watch` 的缺省值逻辑保持不变。
- `pub fn collect_config_layers(cwd: &Path) -> ConfigLayerView { ConfigLayerView::collect(cwd) }`，
  放在 `collect_checks` 旁边。
- `run_doctor_command`：在 `collect_checks` 之后 `let layers = collect_config_layers(&cwd);`，
  `--json` 与非 `--json` 分别调用新签名。`DOCTOR_HELP` 与参数校验已含 `--json`，不要改。

### D5 测试

`crates/kiana-coding-agent/src/doctor.rs` 的 `#[cfg(test)] mod tests`：

- `report_lists_every_check_with_status_and_summary`：改为 `render_report(&checks, &ConfigLayerView::empty())`，
  其余断言不动（空视图不插块，现有 `starts_with`/`ends_with` 仍成立）。
- `json_report_marks_missing_audit_check_as_warn`：`render_json_report(&[], &ConfigLayerView::empty())`；
  期望对象**保持整对象相等**，只增加 `config.fingerprint`（空输入常量）与 `config.layers: []`，
  键序为 `fingerprint, layers, watch, audit`。
- `json_report_serializes_status_and_null_hint`：传 `&ConfigLayerView::empty()`。

`crates/kiana-coding-agent/tests/doctor.rs`：

- 导入 `kiana_config::settings::ConfigLayerView`；两处 `render_json_report(&checks)` 改为
  `render_json_report(&checks, &ConfigLayerView::empty())`，断言不变。
- 新增 `#[test] fn doctor_json_includes_config_layer_view()`（名字逐字）：
  - 夹具：`create_workspace()`；写
    `<root>/agent/settings.json` = `kiana_json::stringify(&json!({"theme":"dark"}))`；
    写 `<root>/agent/auth.json` = `{"anthropic":{"type":"api_key","key":"sk-layer-secret-value"}}`；
    建 `<root>/project/.kiana/` 并写 `settings.json` = `kiana_json::stringify(&json!({"theme":"light","doctorUnknownKey":true}))`。
  - 先 `assert!(!Path::new("/etc/kiana").exists(), "snapshot 假设主机没有 policy 目录")`。
  - `run_doctor(&root, &["doctor", "--json"], "json-layers")`：exit 0、stderr 空、stdout 单行；
    `report["ok"] == true`。
  - `layers` 长度 11，`source` 依次为
    `["builtin","env-default","system","managed","enterprise","user","project","local","profile","cli-flag","session"]`；
    每层的对象键序**逐字**为 `["source","path","exists","keys","fingerprint","strict","applied","diagnostics"]`。
  - `user` 层：`path` 等于 `<root>/agent/settings.json`、`exists=true`、`keys=1`、
    `fingerprint` 以 `sha256:` 开头且长度为 71、`strict=false`、`applied=true`、`diagnostics=[]`。
  - `project` 层：`path` 等于 `<root>/project/.kiana/settings.json`、`exists=true`、`keys=2`、
    `strict=false`、`applied=true`；`diagnostics` 长 1，键序为
    `["file","line","column","keyPath","code","severity","message"]`，且 `file` 是 project 文件、
    `line=1`、`column>=1`、`keyPath="doctorUnknownKey"`、`code="unknown-field"`、
    `severity="warning"`、`message` 非空并含 `doctorUnknownKey`。
  - `builtin`/`env-default`/`profile`/`cli-flag`/`session`：`path=null`、`exists=false`、`keys=0`、
    `fingerprint=null`、`strict=false`、`applied=true`。
  - `system`/`managed`/`enterprise`：`path=null`、`exists=false`、`keys=0`、`fingerprint=null`、
    `strict=true`、`applied=true`。`local`：`path=null`、`exists=false`、`keys=0`、
    `fingerprint=null`、`strict=false`、`applied=true`。
  - `config.fingerprint` 以 `sha256:` 开头、长度 71，且不等于 user / project 的层指纹；
    `config.watch.status == "unavailable"`；`config.audit.status == "ok"`。
  - 整个 stdout 不含 `sk-layer-secret-value`。
  - 快照 1：`let config_text = kiana_json::stringify_pretty(&report["config"], 2).replace(root_str, "<workspace>");`
    然后
    `insta::with_settings!({ prepend_module_to_snapshot => false }, { insta::assert_snapshot!("doctor__json_layers", config_text); });`
  - 再跑一次 `run_doctor(&root, &["doctor"], "layers-human")`：exit 0；人读输出含
    `Config layers (low to high precedence):`；块位于 `Summary:` 之前。
  - 快照 2：从 stdout 的 `Config layers (low to high precedence):` 起、到 `"\nSummary:"` 前切出整块，
    `replace(root_str, "<workspace>")` 后
    `insta::with_settings!({ prepend_module_to_snapshot => false }, { insta::assert_snapshot!("doctor__layers_human", block); });`
    两个快照名生成的文件必须是 `tests/snapshots/doctor__json_layers.snap` 与
    `tests/snapshots/doctor__layers_human.snap`（`prepend_module_to_snapshot=false` 下文件名为传入的
    snapshot 名；参考 `tests/config_env_e2e.rs::doctor_env_lists_and_masks` 的写法）。
  - 快照必须用 `INSTA_UPDATE=always` 生成 `.snap`（见 tail），不得留 `.snap.new`。

### D6 报告

`docs/plans/slices/WP03-S8a_result.md` 六节齐全，第 4、5 节必须写明三处偏差：

1. AC25 的“9 层”已漂移为 11 层（EnvDefault/Profile 等），按 11 层实现。
2. 诊断按 AC25 的观察性要求用 `LayerLoadMode::Strict` 重载存在文件层收集；值/键数/指纹仍取默认模式栈；
   Lenient 文件因此会额外暴露严格诊断。
3. `ConfigLayerView` 落在 `kiana-config::settings::layer_view`（而非计划字面的 coding-agent），
   coding-agent 仅保留 `collect_config_layers` 薄包装，理由是 `kiana-interactive` 不能依赖 coding-agent。

## 触点表

| 动作 | 文件 |
|---|---|
| 新建 | `crates/kiana-core/src/doctor.rs` |
| 修改 | `crates/kiana-core/src/lib.rs`（插 `pub mod doctor;`） |
| 新建 | `crates/kiana-config/src/settings/layer_view.rs` |
| 修改 | `crates/kiana-config/src/settings/mod.rs`（模块声明 + re-export） |
| 修改 | `crates/kiana-config/src/settings/strict.rs`（`Severity::as_str`） |
| 修改 | `crates/kiana-coding-agent/src/doctor.rs`（复用共享类型；新渲染签名；`collect_config_layers`；3 个单测） |
| 修改 | `crates/kiana-coding-agent/tests/doctor.rs`（2 处调用点 + 新用例） |
| 新建 | `crates/kiana-coding-agent/tests/snapshots/doctor__json_layers.snap` |
| 新建 | `crates/kiana-coding-agent/tests/snapshots/doctor__layers_human.snap` |
| 新建 | `docs/plans/slices/WP03-S8a_result.md`（报告） |

## 本切片不做

- `/config`、`/doctor` 斜杠命令、命令表 25 → 27、`InteractiveModeOptions.doctor_checks` 注入、
  `kiana-interactive` 的 doctor 渲染器（全部属于 S8b）。
- `kiana packages`/`kiana config` 改名与 golden（S4b 已完成，本切片不动）。
- `docs/guide/` 文档更新；`--env` 输出；任何新配置键。
- 不新增/升级依赖；不改 `Cargo.toml`/`Cargo.lock`；不改 `layers.rs` 的私有指纹实现。
