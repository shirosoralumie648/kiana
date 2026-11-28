# WP07-S6 判定与持久化回归补测（AC10/AC11/AC12/AC13/AC14/AC23）

【上一切片已提交（全 hash）：e5ac27b167ce1732b263bcfb139ed0ebcb85b014 test(trust): cover corrupt stores, lock contention and stale lock takeover (WP07-S5)】

## 目标

纯测试切片：在 agents-only 与「子目录 + 父目录指令」两种场景下补齐七步判定的负例与兼容例
（AC10–AC14），并复用既有用例锁定选择器标签与提示文案（AC23）。生产代码**零改动**；
只在 `crates/kiana-config/tests/project_trust.rs` 追加 6 个测试与 1 个 helper，
`trust_manager.rs` 不改（既有 store 级继承与 golden 测试保持），
`crates/kiana-config/tests/fixtures/trust/` 零改动；另写结果报告。

## 现状事实（已核对，勿再推断）

- HEAD = `e5ac27b167ce1732b263bcfb139ed0ebcb85b014`（WP07-S5）。WP07 S1–S5 已提交；
  S5 在 `project_trust.rs` 末尾新增了 `LockOnSelectUi` 与
  `ui_selection_propagates_trust_store_write_failure`，本切片不得改动它们。
- **七步判定**（`crates/kiana-config/src/trust/project_trust.rs`，
  `resolve_project_trusted`，约 `:246`）：1 `trust_override`；2 无 trust-requiring
  资源 → `true`（不读 store）；3 扩展事件（`trusted == "yes"`；`remember == Some(true)`
  时 `store.set` 写回）；4 `trust_store.get(cwd)?`；5 `default_project_trust`
  （`None` → `SETTINGS_DEFAULTS`，即 Ask；`Always`/`Never` 直接返回）；
  6 `Ask` 且 `has_ui == false` → `false`；7 UI 选择 →
  `save_project_trust_prompt_result(&store, &selected)?` 后返回 `selected.trusted`；
  取消/未知标签 → `false`。
- **触发资源判定**（`crates/kiana-config/src/trust/manager.rs`，
  `has_trust_requiring_project_resources`，`:449`）：只检查 cwd 一层 `.kiana/` 下的
  `TRUST_REQUIRING_PROJECT_CONFIG_RESOURCES`（含 `agents`，目录存在即触发）；随后从 cwd
  逐级向上检查 `.agents/skills` 与 `PROJECT_INSTRUCTION_FILE_CANDIDATES`
  （`AGENTS.override.md`/`AGENTS.md`/`AGENTS.MD`/`CLAUDE.md`/`CLAUDE.MD`，必须 `is_file()`）。
  因此「子目录为空、父目录有 `AGENTS.md`」会触发信任判定；空子目录单独存在则走
  「无资源 ⇒ `Ok(true)`」短路。
- **store 结构**：`ProjectTrustStoreEntry { path: String, decision: bool }`
  （`manager.rs:76-81`）——`decision` 是 **bool**，不是 `Option<bool>`。
  `store.get(cwd)` 返回 `Option<bool>`；`store.get_entry(cwd)` 返回
  `Option<ProjectTrustStoreEntry>`，`path` 是决定所在目录（继承时为祖先路径）。
  `store.set(cwd, None)` 删除键；`set`/`set_many` 写入前都 `normalize_cwd`。
- **父目录选项**（`get_project_trust_options`，`manager.rs:238`）：
  `Trust parent folder (<parent>)` 的 `updates` 是两步——父目录置 `true`、删除 cwd 键；
  `saved_path = parent`。标签中的 parent 来自
  `get_project_trust_parent_path(cwd)`（`manager.rs:216`，返回 `dirname(normalize_cwd(cwd))`）。
  `save_project_trust_prompt_result`（`project_trust.rs:221`）只在 `updates` 非空时
  `set_many`。
- **trust.json 字节格式**（`render_trust_file`/`render_trust_store_json`）：键按 JS
  UTF-16 码元排序、2 空格缩进、末尾无条件追加 `\n`。黄金夹具
  `tests/fixtures/trust/trust-json-cases.json` 的 basic 例期望
  `"{\n  \"/tmp/a\": false,\n  \"/tmp/m\": null,\n  \"/tmp/z\": true\n}\n"`。
  `normalize_cwd` 在 `manager.rs:191` 公开。
- **既有夹具**（`crates/kiana-config/tests/project_trust.rs`，418 行）：
  `path_string`（`:26`）、`project_with_resources`（`:31`，写 `.kiana/settings.json`）、
  `agent_dir`（`:38`）、`RecordingUi`（`:45`，`selected: Option<String>`，
  `calls: Mutex<Vec<(String, Vec<String>)>>`）、`StaticEmitter`（`:62`）、
  `base_options`（`:73`，`ProjectTrustContext::default()`，即 `has_ui=false`、`ui=None`）。
  可参考的既有测试：`trust_override_wins_over_everything`（`:87`）、
  `extension_event_outcome_is_applied`（`:143`）、`stored_decision_wins_over_defaults`
  （`:221`）、`ask_without_ui_returns_false`（`:255`）、`ui_selection_saves_updates`
  （`:270`）、`formats_the_project_trust_prompt_verbatim`（`:348`）、
  `save_project_trust_prompt_result_only_writes_non_empty_updates`（`:364`）、
  `LockOnSelectUi`（`:377`）。
- **既有 store 级测试**（`crates/kiana-config/tests/trust_manager.rs`，441 行）：
  `stores_decisions_and_inherits_from_parent_directories`（`:45`）、
  `renders_trust_json_matching_ts_golden_fixtures`（`:221`）、
  `builds_project_trust_options_in_order`（`:354`）。这些测试**一行不改**。
- `ProjectTrustContext` 派生 `Default`（`has_ui=false`、`ui=None`）；
  第 3 步扩展事件发生后若给定结果会在第 4 步之前返回，不会读 store。

## helper：agents-only 项目

在 `project_trust.rs` 的 helper 区（`project_with_resources` 之后）或文件末尾新增：

```rust
/// agents-only 项目：只有 `.kiana/agents/x.md`，没有 settings.json。
fn project_agents_only(temp_dir: &TempDir) -> String {
    let cwd = temp_dir.path().join("project");
    let agents = cwd.join(".kiana").join("agents");
    fs::create_dir_all(&agents).unwrap();
    fs::write(agents.join("x.md"), "# 模拟项目代理").unwrap();
    path_string(&cwd)
}
```

不得改动既有 helper 与既有测试。

## AC10：agents-only 项目同样按七步顺序判定

文件：`crates/kiana-config/tests/project_trust.rs`，测试
`agents_only_project_follows_the_seven_step_order`。

- 一个 `TempDir` + `project_agents_only` + `ProjectTrustStore::new(&agent_dir(...))`。
- 按下列顺序断言（扩展写回放在最后，避免 store 决定影响前面的段）：
  1. `trust_override = Some(true)`、`default_project_trust = Some(Never)` → 返回 `true`；
     改 `Some(false)`、`Always` → 返回 `false`。
  2. 无 override、无 store、`default_project_trust = Some(Never)` → `false`
     （若 agents-only 仍走「无资源短路」会错误地返回 `true`）。
  3. `default_project_trust = Some(Ask)`、`ProjectTrustContext::default()`
     （`has_ui=false`）→ `false`。
  4. `StaticEmitter` 返回 `{ trusted: "yes", remember: Some(true) }` → 返回 `true`；
     `store.get(&cwd).unwrap() == Some(true)`。
- 断言失败信息带上实际返回值与 `cwd`。

## AC11：agents-only 项目的 store 决定优先于 default

文件：`project_trust.rs`，测试
`stored_decision_wins_over_defaults_for_agents_only_projects`。

- `TempDir` + `project_agents_only` + store。
- `store.set(&cwd, Some(true))`；`default_project_trust = Some(Never)`、无 UI →
  `resolve == true`；断言 `store.get(&cwd).unwrap() == Some(true)`。
- `store.set(&cwd, Some(false))`；`default_project_trust = Some(Always)`、无 UI →
  `resolve == false`；断言 `store.get(&cwd).unwrap() == Some(false)`。
- 若第 4 步被跳过，第一段会被 `Never` 判成 `false`、第二段被 `Always` 判成 `true`，
  该测试即失败。

## AC12：父目录继承与 `Trust parent folder` 写父删子

文件：`project_trust.rs`，测试
`inherits_parent_decision_and_trust_parent_writes_parent_removing_child`。三段：

**夹具**：父目录 `temp_dir/trusted-parent` 写 `AGENTS.md`（如 `# 父目录指令\n`），
子目录 `temp_dir/trusted-parent/project` 为空（不放自己的 `.kiana` 资源），
`fs::create_dir_all` 建好；store 用 `agent_dir(&temp_dir)`。这样
`has_trust_requiring_project_resources(child)` 经祖先指令文件命中。

**第一段（继承父目录的显式不受信）**：全新 `TempDir`。
- `store.set(&path_string(&parent), Some(false))`。
- `let entry = store.get_entry(&child_string).unwrap().expect("inherited entry");`
  断言 `entry.path == normalize_cwd(&parent_string)`；
  **`entry.decision` 是 bool**，断言 `!entry.decision`
  （计划文案里的 `entry.decision == Some(false)` 与实现不符，以此处为准）。
- `store.get(&child_string).unwrap() == Some(false)`。
- `resolve`：`base_options(child_string, store)` + `default_project_trust = Some(Always)`、
  `has_ui=false` → `false`。短路会返回 `true`、`Always` 也会返回 `true`，
  只有「读 store 并继承父目录决定」能解释 `false`。

**第二段（Trust parent folder 写父删子）**：再建一个全新 `TempDir`（store 必须为空，
否则第 4 步先返回，到不了 UI）。同一夹具；store 新建、不预写任何决定。
- 标签必须由生产 helper 拼出：
  `let parent_label = format!("Trust parent folder ({})", get_project_trust_parent_path(&child_string).unwrap());`
- `RecordingUi { selected: Some(parent_label.clone()), ..Default::default() }`；
  `options.project_trust_context = ProjectTrustContext { has_ui: true, ui: Some(ui.clone()) }`；
  `default_project_trust` 用默认 `None`（Ask）——`Always` 会在第 5 步返回 `true`，
  到不了 UI。
- `resolve == true`；断言 `ui.calls[0].1` 包含 `parent_label`。
- 落盘断言：
  - `let written = fs::read_to_string(store.trust_path()).unwrap();`
  - 解析为 JSON 对象：含 `normalize_cwd(&parent_string)` 键且值为 `true`；
    不含 `normalize_cwd(&child_string)` 键（写父删子）。
  - 原文字符串也不含 `format!("\"{}\"", normalize_cwd(&child_string))`。
- `store.get_entry(&child_string).unwrap().expect(...)`：
  `path == normalize_cwd(&parent_string)`、`decision == true`。
- `store.get(&child_string).unwrap() == Some(true)`——**不能**断言 `None`，
  `get` 会继承父目录。

**第三段（最近决定胜出）**：沿用第二段的 store。
- `store.set(&child_string, Some(false))`（父目录仍是 `true`）。
- `resolve`：`default_project_trust = Some(Always)`、`has_ui=false` → `false`。

需要把 `normalize_cwd` 与 `get_project_trust_parent_path` 加入测试文件的 `use`
（来自 `kiana_config::trust::manager`），或用全路径引用；只改测试文件。

## AC13：会话级选项不落盘，trust.json 字节格式不变

文件：`project_trust.rs`，两个**新建**测试。**不得**扩展
`ui_selection_saves_updates`（它先选了 `Trust` 已创建文件，`store.set(None)` 只删键不删
文件，`!trust_path.exists()` 必然失败）。

**测试一** `session_only_selection_leaves_no_trust_file`：两个分支各自独立的
`TempDir` + `project_agents_only` + 自己的 `ProjectTrustStore`：
- 分支 A：`RecordingUi.selected = Some("Trust (this session only)")`，
  `has_ui=true`，default `None` → `resolve == true`；
- 分支 B：`Do not trust (this session only)` → `resolve == false`。
- 每个分支断言：`!Path::new(store.trust_path()).exists()`；
  `store.get(&cwd).unwrap() == None`。

**测试二** `trust_file_bytes_stay_stable_after_persisted_trust`：全新 `TempDir` +
`project_agents_only` + store。
- `RecordingUi.selected = Some("Trust")`，`has_ui=true`，default `None`。
- `resolve == true`。
- 逐字节比较：

```rust
let written = fs::read_to_string(store.trust_path()).unwrap();
assert_eq!(
    written,
    format!("{{\n  \"{}\": true\n}}\n", normalize_cwd(&cwd)),
    "trust.json bytes changed"
);
```

- 再断言 `store.get(&cwd).unwrap() == Some(true)`。
- 语义口径：AC13 场景是「选择 `Trust`」，所以走 `resolve` + UI 的生产链路；
  计划验证栏写的「用生产 `store.set` 写盘」与此等价（
  `save_project_trust_prompt_result` 内部就是 `set_many`），本切片取端到端选择路径。
- `tests/fixtures/trust/` 下文件零改动。

## AC14：扩展 `project_trust` 事件与 remember 写回（agents-only）

文件：`project_trust.rs`，测试
`extension_event_applies_and_remembers_for_agents_only_projects`。参考既有
`extension_event_outcome_is_applied`（`:143`）的 `StaticEmitter` 用法。

- `TempDir` + `project_agents_only` + store。
- 段 1：`EmitProjectTrustResult { result: Some(ProjectTrustEventOutcome {
  trusted: "yes", remember: Some(true) }), errors: vec![] }` → `resolve == true`；
  `store.get(&cwd).unwrap() == Some(true)`。
- 段 2：`trusted: "no"`、`remember: Some(false)`、无错误 → `resolve == false`；
  `store.get(&cwd).unwrap() == Some(true)`（不写回，store 不变）。
- 段 3：`result: None`、`errors: vec![ProjectTrustEventError {
  extension_path: "/ext/index.ts", error: "boom" }]`；`on_extension_error` 用
  `Arc<Mutex<Vec<String>>>` 记录；default `Ask`、无 UI。因为扩展无结果且流程继续，
  第 4 步读到段 1 写入的 `Some(true)` → `resolve == true`。
  断言回调消息逐字等于
  `Extension "/ext/index.ts" project_trust error: boom`。

## AC23：选择器标签、顺序与提示文案逐字不变

不新增测试。本切片收尾时运行既有用例并确认零改动：

```bash
cargo nextest run -p kiana-config -E 'test(/ui_selection_saves_updates|formats_the_project_trust_prompt_verbatim|builds_project_trust_options_in_order|renders_trust_json_matching_ts_golden_fixtures/)'
git status --porcelain crates/kiana-config/tests/fixtures/trust
```

- 四条用例全绿；`tests/fixtures/trust/` 状态为空；`prompt.json` 与
  `trust-json-cases.json` 无 diff。

## 语义口径

1. **生产代码零改动**：`crates/kiana-config/src/**` 不得有任何 diff。
2. **`entry.decision` 是 bool**：AC12 计划文案的 `Some(false)`/`Some(true)` 写法与
   `ProjectTrustStoreEntry` 定义不符，按 bool 断言，并在报告第 4 节记录该偏差。
3. **需要「干净 store」的段必须用独立 `TempDir`**：AC12 段 2 若沿用段 1 的 store，
   第 4 步会读到父目录 `false` 直接返回；AC13 两个分支各用独立 `TempDir`。
4. **AC12 段 2 必须 Ask + `has_ui=true`**，否则到不了 UI；段 1/3 必须 `Always` + 无 UI，
   这样 `false` 只能由 store 继承/最近决定解释。
5. **AC13 字节期望用 `normalize_cwd` 插值**，不得写死 `/tmp/...`；路径中的
   `TempDir` 前缀由测试自己拼。
6. 新测试与 helper 追加在文件末尾（helper 也可放既有 helper 区），
   **不得改动既有测试、helper、`LockOnSelectUi` 与断言**。
7. 断言失败信息带实际值与 `cwd`/`written`，便于定位。
8. 不新增依赖；`Cargo.toml`/`Cargo.lock` 零变化。

## 不得触碰

- 任何生产源码、`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、
  `docs/plans/plan/`、`reference_project/`、`spec/`；
- 既有测试、辅助结构（`RecordingUi`/`StaticEmitter`/`LockOnSelectUi`/`base_options` 等）、
  超时与夹具函数；
- `crates/kiana-config/tests/trust_manager.rs`、`tests/fixtures/` 与任何 `*.snap`。

## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，手动按
   rustfmt 风格修正；不得顺手格式化无关文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试超时。
   本切片只新增测试与一个 helper。
5. **生产代码零改动**：`crates/kiana-config/src/**` 不得有任何 diff；`schemas/`、
   `ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`spec/`、
   `reference_project/`、`docs/plans/plan/` 同样零改动。
6. **只改下列文件**：
   - `crates/kiana-config/tests/project_trust.rs`（6 个测试 + `project_agents_only` helper，
     追加；不得改既有内容）
   - `docs/plans/slices/WP07-S6_result.md`（新建，结果报告）
   `git diff --name-only` 应只出现测试文件；不得顺手格式化、不得改无关内容。
   `crates/kiana-config/tests/trust_manager.rs` 与 `tests/fixtures/trust/` 零改动。
7. **JSON 规则**：本切片无生产 JSON 输出；`trust.json` 字节断言读取生产写盘结果，
   不得自行序列化或格式化后比较。
8. **单线程约束**：不新增线程；测试沿用既有形式（`#[tokio::test]` 用默认 current_thread
   运行时）。
9. **取消语义**：本切片无生产代码，不涉及。
10. **文案语言**：注释与报告用简体中文；标识符、测试名、断言文案用英文。不要新增
    「TS 源：...」式历史溯源注释；可引用 AC 编号。
11. **测试隔离**：不得用 `std::env::set_var` 改进程环境变量（`trust_manager.rs` 的
    `ENV_LOCK`/`HomeGuard` 本切片不用）。全部用 `TempDir`；不得读写真实 `~/.kiana`
    或 `/etc/kiana`。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-config
cargo nextest run -p kiana-config -E 'test(/agents_only_project_follows_the_seven_step_order|stored_decision_wins_over_defaults_for_agents_only_projects|inherits_parent_decision_and_trust_parent_writes_parent_removing_child|session_only_selection_leaves_no_trust_file|trust_file_bytes_stay_stable_after_persisted_trust|extension_event_applies_and_remembers_for_agents_only_projects/)'
cargo nextest run -p kiana-config -E 'test(/ui_selection_saves_updates|formats_the_project_trust_prompt_verbatim|builds_project_trust_options_in_order|renders_trust_json_matching_ts_golden_fixtures/)'
cargo nextest run -p kiana-config
cargo clippy -p kiana-config
cargo fmt --check -p kiana-config
git diff --stat -- Cargo.toml Cargo.lock schemas
git status --porcelain crates/kiana-config/tests/fixtures/trust
git diff --name-only
git diff --check
git status --porcelain
```

期望：

- `cargo check` 退出 0。
- 定向新用例恰好 6 个全绿；AC23 回归组恰好 4 个全绿。
- `cargo nextest run -p kiana-config` 全量记录结果。本环境沙箱不能创建 socket，
  已知 21 个 wiremock 用例失败（`model_catalog_protocol` 1、`radius` 4、
  `remote_catalog_provider` 16，均为
  `Failed to bind an OS port for a mock server.: Os { code: 1, ... Operation not permitted }`）；
  另有既有 `config_audit::audit_failure_does_not_fail_the_write` 偶发锁释放时序失败，
  单独复跑应通过。逐条核对失败仍全部是上述两类；**本切片新增的 6 个用例不得出现在
  失败列表**。既有慢用例 `concurrent_setters_are_never_dropped_from_the_write_queue`
  约 150 秒，属正常。
- `cargo clippy` 退出 0；warning 数量不高于开工基线，不新增 warning，
  不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check`：**开工前先跑一次记录基线**；改动后再跑，报告给出两轮对比；
  若有新增格式差异，手动修正并复跑。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git status --porcelain crates/kiana-config/tests/fixtures/trust` 无输出。
- `git diff --name-only` 只出现 `crates/kiana-config/tests/project_trust.rs`
  （结果报告为未跟踪）。
- `git diff --check` 退出 0。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

**已知环境限制**：`kiana-config` 全量中的 socket 失败照实记录测试名与
`Operation not permitted` 错误文本并标注“已知环境限制”；不得修改 wiremock 夹具、
MockServer 调用或把用例 `#[ignore]`。本切片新增的 6 个测试都不依赖 socket，
必须在沙箱内通过；若其中任何一个在沙箱内失败，属于真实实现/测试问题，必须修复。

## 报告要求（写入 `docs/plans/slices/WP07-S6_result.md`）

六节，简体中文：

1. **目标达成**：AC10、AC11、AC12、AC13、AC14 逐条对照——测试文件、测试名、夹具与断言
   口径；说明 AC12 三段的 store 状态与顺序为什么必须如此（段 2 空白 store + Ask，
   段 1/3 Always + 无 UI），以及 AC13 两个分支为什么各自独立 `TempDir`。
2. **改动清单**：逐文件给出位置（行号区间）、增删行数、改动摘要；新增测试列出测试名与
   断言要点；贴出 `project_agents_only` 实现。
3. **验证输出**：上面每条命令的退出码与关键输出（check、定向 6 例 Summary、AC23 回归组
   Summary、`kiana-config` 全量、clippy 基线对比、fmt 两轮基线对比、
   `git diff --name-only` 范围）。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
   必须记录 `entry.decision` 按 bool 断言的计划文案偏差。
5. **未做/偏离**：明确列出未覆盖内容（S7–S8 的范围）与发现的后续建议（只记录，不改）。
6. **风险**：`normalize_cwd` 对临时目录做 canonicalize 的依赖（符号链接环境）、
   `trust.json` 字节断言对 `kiana_json` 格式的依赖、AC12 段 2 依赖七步顺序
   （若生产实现调整顺序，测试到达 UI 的路径会变化）。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
