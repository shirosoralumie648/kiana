# WP07-S2：未受信项目不加载 `.kiana/agents` 定义

【上一切片已提交（全 hash）：26f4c24d3cec69e0d4980a0920646a9fff41cba1 docs(permissions): document glob, domain, diagnostics and boundary keys (WP04-S7)】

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

## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，手动按
   rustfmt 风格修正；`kiana-session` 存在**开工前就有的**基线差异，不得顺手格式化别的文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试超时。
5. **`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、
   `reference_project/` 零改动**。
6. **只改下列文件**：
   - `crates/kiana-session/src/agent_definition/mod.rs`（`with_default_roots` 签名与实现、
     文档注释、新增 AC05 单测）
   - `crates/kiana-session/src/agent_session/subagent.rs`（`load_subagent_definition` 传信任值、
     文档注释）
   - `crates/kiana-session/tests/subagent_runner.rs`（新增 AC06 集成测试与导入）
   - `docs/plans/slices/WP07-S2_result.md`（新建，结果报告）
   `git diff --stat` 应只出现上述前三个文件；不得顺手格式化、不得改无关内容。
7. **JSON 与协议**：本切片不写磁盘 JSON、不发模型 JSON、不改协议；若新增日志/错误文本，
   保持纯字符串，不引入 `serde_json` 序列化。
8. **单线程约束**：不新增 `spawn` / 线程 / `Send` 改造；集成测试沿用 `common::run`（LocalSet）。
9. **取消语义**：本切片不新增异步等待点；不引入超时替代取消。
10. **注释语言**：简体中文注释与文档；测试名、错误码、标识符保持英文。不得写
    「TS 源：...」式历史溯源注释。
11. **测试隔离**：不得用 `std::env::set_var` 改进程环境变量；不得读写真实用户 agent 目录或
    `/etc/kiana/agents` 的内容做断言；全部用临时目录与唯一文件名。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-session
cargo check -p kiana-coding-agent -p kiana-interactive
cargo nextest run -p kiana-session -E 'test(/default_roots_include_project_agents_only_when_trusted|project_subagent_definition_requires_project_trust/)'
cargo nextest run -p kiana-session
cargo clippy -p kiana-session
cargo fmt --check -p kiana-session
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --stat
git diff --check
git status --porcelain
```

期望：

- 两个 `cargo check` 退出 0（第二个证明下游 crate 不受签名变更影响）。
- 定向 nextest 恰好运行 2 个用例、2 个通过（记录 `Summary ... 2 tests run: 2 passed`）。
- `cargo nextest run -p kiana-session` 全绿；若有个别已知时序 flake，重跑一次确认并在报告
  如实记录测试名与两轮结果。
- `cargo clippy -p kiana-session` 退出 0；warning 数量与开工前基线一致，不新增 warning，
  不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check -p kiana-session`：**开工前先跑一次记录基线文件清单**（预计 18 个文件、
  54 处差异，来自既有代码与 rustfmt 1.10.0）。改动后再跑，退出码可为 1（基线差异仍在），
  但报告必须给出两轮输出对比，证明三个被改文件没有新增格式差异；若有，手动修正并复跑。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --stat` 只出现三个代码/测试文件（外加结果报告为未跟踪）。
- `git diff --check` 退出 0（无空白错误）。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

已知环境限制：全量 workspace nextest 的 daemon/socket 限制不在本切片范围内。

## 报告要求（写入 `docs/plans/slices/WP07-S2_result.md`）

六节，简体中文：

1. **目标达成**：AC05、AC06 逐条对照——签名、过滤位置、调用点传值、两个测试名与断言口径；
   同时说明 User/Policy root 未受影响。
2. **改动清单**：逐文件给出位置（函数名或行号区间）、增删行数、改动摘要；文档注释改动逐条
   列出文件:行、原文与改后。
3. **验证输出**：上面每条命令的退出码与关键输出（两个 check、定向 nextest Summary、全量
   kiana-session Summary、clippy 结论、fmt 两轮基线对比、`git diff --stat` 范围）。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
5. **未做/偏离**：明确列出未覆盖内容（例如文档更新归 S8、loader 缓存归 WP12、技能与 hooks
   的门禁归各自 WP）与发现的后续建议（只记录，不改）。
6. **风险**：签名变更对 WP12 新增调用入口的传导、未受信时 available 列表变化对用户提示的
   影响、项目定义与其他项目资源（skills/hooks）门禁不一致的窗口期。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
