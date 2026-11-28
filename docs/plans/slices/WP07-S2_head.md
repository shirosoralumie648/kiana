# WP07-S2：未受信项目不加载 `.kiana/agents` 定义

## 目标

实现 `docs/plans/plan/WP07-project-trust.md` 的 WP07-AC05、WP07-AC06：

1. `AgentDefinitionLoader::with_default_roots` 增加 `project_trusted: bool` 参数；为 `false`
   时**不再挂载** Project root（`<cwd>/.kiana/agents`），User 与 Policy root 行为不变（D7）。
2. 生产调用点 `AgentSession::load_subagent_definition` 从 `SettingsManager` 读取信任结论并传给
   加载器；信任结论唯一出口是 `SettingsManager::is_project_trusted()`（D5）。
3. 单测 `default_roots_include_project_agents_only_when_trusted`（AC05）：临时 cwd 下写
   `wp07_probe.md`，untrusted 的 roots 不含 Project、`load()` 结果不含 `wp07_probe`；
   trusted 的 roots 含指向该目录的 Project root、`load()` 结果含 `wp07_probe` 且来源为 Project。
4. 集成测试 `project_subagent_definition_requires_project_trust`（AC06）：注入
   `project_trusted: Some(false)` 的 `SettingsManager` 时 `spawn_named_subagent("echoer", ...)`
   返回 `SubagentError::Agent`，消息以 `` unknown subagent `echoer`; available: `` 开头且
   available 列表不含 `echoer`，同时 faux 队列中的响应保持未消费；`Some(true)` 时同一项目
   定义能完成一次模型循环。

不在本切片：`docs/guide/subagents.md` 的签名与「不检查项目信任状态」说明（S8/DoD 4 更新）；
技能、hooks、指令文件的信任门禁（S1 已处理指令文件触发信任，门禁在各自 WP）。

## 现状事实（工作区 = HEAD `26f4c24`，已逐条核实）

### 加载器（`crates/kiana-session/src/agent_definition/mod.rs`）

- `AgentDefinitionSource`（:50-73）：`Builtin, Plugin, User, Project, Policy, Flag`，顺序即覆盖
  优先级（后者覆盖前者）；`Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash`。
- `AgentDefinitionRoot`（:400-415）：
  ```rust
  pub struct AgentDefinitionRoot {
      pub source: AgentDefinitionSource,
      pub dir: PathBuf,
  }
  impl AgentDefinitionRoot {
      pub fn new(source: AgentDefinitionSource, dir: impl Into<PathBuf>) -> Self { ... }
  }
  ```
  派生 `Debug, Clone, PartialEq, Eq`。
- 当前 `with_default_roots`（:469-486）：
  ```rust
  /// 含默认用户/项目/策略目录的加载器。
  pub fn with_default_roots(cwd: impl AsRef<Path>) -> Self {
      let mut loader = Self::new();
      let cwd = cwd.as_ref();
      loader.add_root(AgentDefinitionRoot::new(
          AgentDefinitionSource::User,
          kiana_core::config::get_agent_dir().join("agents"),
      ));
      loader.add_root(AgentDefinitionRoot::new(
          AgentDefinitionSource::Project,
          cwd.join(".kiana").join("agents"),
      ));
      #[cfg(unix)]
      loader.add_root(AgentDefinitionRoot::new(
          AgentDefinitionSource::Policy,
          PathBuf::from("/etc/kiana/agents"),
      ));
      loader
  }
  ```
- `roots` 是 `AgentDefinitionLoader` 的私有字段；`mod tests`（:1413 起）是子模块，可直接读
  `loader.roots`。`add_root`（:489）、`add_plugin_dir`（:494）、`add_flag_json`（:499）不动。
- `load()`（:521 起）克隆 roots、按 `source` 排序后扫描；目录 `!exists()` 时跳过；只收 `.md`。
  **过滤不得放在 `load()`**（D7）：`load()` 是纯加载器，测试要能从构造结果直接观察。
- `AgentDefinitionLoadReport::get(name)`（:430-434）返回 `Option<&AgentDefinition>`；
  `definitions` 与 `get` 都是公开 API。`AgentDefinition.source` 字段（:301-302）为来源。
- 既有测试写法参考：`write_agent(dir: &Path, file: &str, contents: &str)`（:1418-1423）做
  `create_dir_all` + `File::create` + `write_all`；`source_precedence_is_fixed`（:1698）用
  `tempfile::tempdir()` 与 `write_agent`。`tempfile` 在测试中已可用，不需要新依赖。

### 生产调用点（`crates/kiana-session/src/agent_session/subagent.rs`）

- `load_subagent_definition`（:213-233）：
  ```rust
  pub(super) fn load_subagent_definition(
      &self,
      name: &str,
  ) -> Result<crate::agent_definition::AgentDefinition, crate::subagent::SubagentError> {
      let loader =
          crate::agent_definition::AgentDefinitionLoader::with_default_roots(&self.core.cwd);
      let report = loader.load();
      report.get(name).cloned().ok_or_else(|| {
          let available = report
              .definitions
              .iter()
              .map(|definition| definition.name.as_str())
              .collect::<Vec<_>>()
              .join(", ");
          crate::subagent::SubagentError::Agent {
              message: format!("unknown subagent `{name}`; available: {available}"),
          }
      })
  }
  ```
- `spawn_named_subagent`（:236-246）先 `let definition = self.load_subagent_definition(name)?;`
  再 `spawn_subagent`；`spawn_named_subagent_with_work`（:461）与
  `spawn_named_subagent_with_work_in_background`（:478）同样先走 `load_subagent_definition`，
  因此门禁自动覆盖这三个入口。除此之外全仓没有 `with_default_roots` 的 Rust 调用点
  （`docs/plans/scratch/orig_agent_session.rs` 是历史草稿，不改）。
- 信任访问器：`crates/kiana-session/src/agent_session/accessors.rs:26-28`
  `pub fn settings_manager(&self) -> SettingsManager { self.core.settings_manager.clone() }`。
  同文件 `subagent.rs:56` 已在用 `self.settings_manager()`，直接复用即可。
- `SettingsManager::is_project_trusted()`（`crates/kiana-config/src/settings/mod.rs:2512-2514`）
  是唯一信任结论出口。`SettingsManagerCreateOptions { project_trusted: Option<bool> }`
  （:263-268）；`in_memory_with_options`（:2028）构造；`in_memory` 走
  `SettingsManagerCreateOptions::default()`，构造时 `project_trusted.unwrap_or(true)`
  （:1967 起），因此现有测试默认仍是受信，不会被本切片改变。
- 同一文件 `load_subagent_definition` 的文档注释（:235-236 附近）与 `spawn_named_subagent`
  的文档都写「用户/项目/策略」；需补一句「项目目录仅在项目受信时加载」。

### 测试夹具（`crates/kiana-session/tests/common/mod.rs`）

- `HarnessOptions`（:260 起）含 `pub settings_manager: Option<SettingsManager>`（:264）；
  注释明确「直接注入 `SettingsManager`…优先于 `settings`」。
- `create_harness`（:423 起）：`let cwd = temp_dir.path().to_string_lossy().into_owned();`
  （:429）；manager 选择（:516-520）优先用 `options.settings_manager`，否则
  `SettingsManager::in_memory(options.settings.unwrap_or_default())`；随后把
  `settings_manager.clone()` 交给 `AgentSession`。
- `Harness` 结构体（:303 起）字段：`session`、`temp_dir`、`settings_manager` 等；
  `set_responses`（:324）、`get_pending_response_count`（:332）、`cleanup`（:344）可用。
- `crates/kiana-session/tests/subagent_runner.rs`：文件头 `mod common;`；已有
  `agent_session_spawn_named_subagent_runs_a_builtin_definition`（:348-380）演示了
  `common::run(async { let harness = common::create_harness(common::HarnessOptions::default())
  .await; harness.set_responses(...); harness.session.spawn_named_subagent(...).await; ...
  harness.cleanup(); }).await;`。`text_message`（:97）、`assert_completed`（:140）可直接用。
  文件当前不导入 `kiana_config`，需要新增导入。
- `SubagentRunOutcome` 派生 `Debug, Clone`（`crates/kiana-session/src/subagent/runner.rs:56-58`），
  `Result::expect_err` 可用。`SubagentError::Agent { message }` 的 Display 是
  `subagent run failed: {message}`（`crates/kiana-session/src/subagent/runtime.rs:339-343`）。

## 语义口径（必须严格按此实现）

1. **签名**：`pub fn with_default_roots(cwd: impl AsRef<Path>, project_trusted: bool) -> Self`。
   参数顺序固定为 cwd 在前、信任在后；不要引入 builder 或枚举替代。
2. **过滤位置**：`project_trusted == false` 时**不调用** `add_root(Project, ...)`；其余 User 与
   `#[cfg(unix)]` Policy root 原样添加。不得在 `load()` 里按路径或来源过滤，也不得把 false
   映射成「挂载后再跳过」。
3. **信任结论来源**：`load_subagent_definition` 必须调用
   `self.settings_manager().is_project_trusted()` 并把结果传入；不得读环境变量、不得读
   `Settings` 字段、不得再用 `self.core.settings_manager` 绕过访问器。
4. **错误语义不变**：未受信时项目定义从 `report.definitions` 中消失，`get(name)` 为 `None`，
   错误消息格式保持 `` unknown subagent `{name}`; available: {list} ``；不得为未受信添加
   新错误变体或新文案。`available` 列表按现有合并顺序生成，不排序、不去重。
5. **缓存**：保持每次 `load_subagent_definition` 重新构造 loader 与 `load()`；不要引入会话级
   缓存或 OnceCell（属 WP12）。
6. **其他来源不变**：Builtin、User、Policy、Plugin（如被调用方添加）、Flag 的加载行为不变；
   `with_default_roots` 之外的构造路径（`new` + `add_root`）不受影响。
7. **测试隔离**：单测用 `tempfile::tempdir()` 的 cwd；集成测试用 harness 的 `temp_dir`。不得
   读取或断言真实 `~/.kiana/agent/agents`、`/etc/kiana/agents` 的内容与数量；不得用
   `std::env::set_var` 改 `KIANA_CODING_AGENT_DIR`（避免进程级环境变量污染）。
8. **AC06 的 fixture**：项目定义文件放 `<harness.temp_dir>/.kiana/agents/echoer.md`，内容至少
   包含 `description` 与正文（例如 `---\ndescription: Echoes the prompt\n---\nYou echo the
   user prompt.\n`）；名字取文件名 stem `echoer`，不写 `name` 字段。两个分支各自
   `create_harness`（不要复用同一 harness 切换信任值）。
9. **AC06 的负向强度**：未受信分支也要先 `set_responses(vec![text_message(...)])`，断言
   `get_pending_response_count() == 1`，证明拒绝发生在任何模型请求之前；受信分支断言运行
   成功后计数为 0，且 `outcome.terminal.result` 等于预设文本。
10. **注释**：更新 `with_default_roots` 的文档注释与 `load_subagent_definition` /
    `spawn_named_subagent` 的文档注释，用简体中文说明「项目目录仅在项目受信时加载」；不写
   英文注释，不引用 TS 源文件。
11. **不新增依赖**：`Cargo.toml` / `Cargo.lock` 零改动；测试只用已在依赖图中的 `tempfile`、
   现有 `common` 夹具与 `kiana_config` 公开 API。

## AC 与测试

### AC05（`crates/kiana-session/src/agent_definition/mod.rs` 的 `mod tests`）

新增 `#[test] fn default_roots_include_project_agents_only_when_trusted()`：

1. `let temp = tempfile::tempdir().expect("tempdir"); let cwd = temp.path();`
   `write_agent(&cwd.join(".kiana").join("agents"), "wp07_probe.md", "---\ndescription: WP07
   trust probe\n---\nprobe body\n");`
2. untrusted：`let untrusted = AgentDefinitionLoader::with_default_roots(cwd, false);`
   - `assert!(untrusted.roots.iter().all(|root| root.source != AgentDefinitionSource::Project));`
   - `assert!(untrusted.roots.iter().any(|root| root.source == AgentDefinitionSource::User));`
   - `#[cfg(unix)] assert!(untrusted.roots.iter().any(|root| root.source ==
     AgentDefinitionSource::Policy));`
   - `assert!(untrusted.load().get("wp07_probe").is_none());`
3. trusted：`let trusted = AgentDefinitionLoader::with_default_roots(cwd, true);`
   - 找到 `source == Project` 的 root，断言 `root.dir == cwd.join(".kiana").join("agents")`。
   - `assert!(trusted.roots.iter().any(|root| root.source == AgentDefinitionSource::User));`
   - `#[cfg(unix)]` 同样断言 Policy 存在。
   - `let definition = trusted.load().get("wp07_probe").expect("trusted project definition
     loads"); assert_eq!(definition.source, AgentDefinitionSource::Project);`
4. 不得断言任何来源的定义总数或全局名字列表；只用唯一名 `wp07_probe`。

### AC06（`crates/kiana-session/tests/subagent_runner.rs`）

新增 `#[tokio::test] async fn project_subagent_definition_requires_project_trust()`，整体包在
`common::run(async { ... }).await` 中：

1. 导入 `kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions}` 与
   `kiana_config::settings::schema::Settings`；`SubagentError` 从
   `kiana_session::subagent` 导入。
2. 未受信分支：
   ```rust
   let harness = common::create_harness(common::HarnessOptions {
       settings_manager: Some(SettingsManager::in_memory_with_options(
           Settings::default(),
           SettingsManagerCreateOptions { project_trusted: Some(false) },
       )),
       ..Default::default()
   })
   .await;
   ```
   写 `.kiana/agents/echoer.md`；`harness.set_responses(vec![text_message("must not be
   consumed")]);`；调用
   `spawn_named_subagent("echoer", SubagentRuntimeOptions::default(), "say something", None)`
   → 必须 `Err`。用 `match`/`let ... else` 取出 `SubagentError::Agent { message }`（不要依赖
   Display 拼接）：`assert!(message.starts_with("unknown subagent `echoer`; available: "))`；
   `let available = message.strip_prefix(...).expect(...)`，断言
   `!available.split(", ").any(|name| name == "echoer")`；
   `assert_eq!(harness.get_pending_response_count(), 1);`；`harness.cleanup();`。
3. 受信分支：同样的 `create_harness` + 项目定义文件，但
   `project_trusted: Some(true)`；`set_responses(vec![text_message("project subagent
   finished")]);`；调用同一入口 → `expect("trusted project definition loads")`；
   `assert_completed(&outcome).await;`；断言 `outcome.terminal.result.as_deref() ==
   Some("project subagent finished")`；`assert_eq!(harness.get_pending_response_count(), 0);`；
   `harness.cleanup();`。
4. 测试名与文件路径固定为上面的写法，便于验收命令精确匹配。

## 不得触碰

- `docs/guide/subagents.md`（S8 更新）、`docs/` 下任何其他文档；本切片的唯一文档产物是
  `docs/plans/slices/WP07-S2_result.md`。
- `schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`reference_project/`。
- `Cargo.toml`、`Cargo.lock`、`.config/nextest.toml`。
- `crates/kiana-config/` 的任何源码（信任 API 已由 S1 落地）。
- `crates/kiana-session/src/agent_definition/` 中除 `with_default_roots` 与新增单测外的逻辑；
  不得重构 `load()`、`add_root`、`add_plugin_dir`、`add_flag_json`。
- 既有测试与断言：不得删除、弱化、`#[ignore]` 化；不得改动
  `agent_session_spawn_named_subagent_runs_a_builtin_definition`。
