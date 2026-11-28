# WP07-S4：headless 未受信项目输出固定一行 warning

【上一切片已提交（全 hash）：469c1ec9a4fa1c082bdedd9589c934e6c8008901 feat(trust): skip project instruction files for untrusted projects (WP07-S3)】

## 目标

实现 `docs/plans/plan/WP07-project-trust.md` 的 WP07-AC15、WP07-AC16、WP07-AC17、WP07-AC18：

1. 在 `crates/kiana-coding-agent/src/cli/project_trust.rs` 新增三个公开函数：
   - `pub fn format_untrusted_project_warning() -> String`：固定文案构建器（逐字锁定）；
   - `pub fn should_warn_untrusted_project(is_initial_runtime: bool, mode: AppMode, help: bool, list_models: bool, has_resources: bool, project_trusted: bool) -> bool`：
     纯决策函数；
   - `pub fn warn_untrusted_project(output: &Output)`：把文案写一行到 `Output` 的 stderr。
2. 在 `crates/kiana-coding-agent/src/app.rs` 的 `create_runtime_factory` 中，`services`
   创建成功且 `project_trust_error` 已处理之后调用上述决策 + 输出（用最终
   `settings_manager.is_project_trusted()` 值）。
3. `crates/kiana-coding-agent/tests/product_e2e.rs` 新增四个真实二进制 E2E：
   AC15 `untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode`、
   AC16 `approve_flag_loads_project_instructions_without_warning`、
   AC17 `no_approve_overrides_stored_trust_true`、
   AC18 `help_and_list_models_never_print_the_untrusted_warning`。
4. `cli/project_trust.rs` 单测新增三个：
   `formats_untrusted_project_warning_verbatim`、
   `should_warn_untrusted_project_follows_the_decision_table`、
   `warn_untrusted_project_writes_one_line_to_stderr`。

## 现状事实（工作区 = HEAD `469c1ec`，已逐条核实）

### `crates/kiana-coding-agent/src/cli/project_trust.rs`（528 行）

- 导入区（:37-40）：
  ```rust
  use crate::cli::setup::{Output, Style};
  use crate::cli::startup_ui::{StartupSelectorOption, show_startup_input, show_startup_selector};
  ```
  同文件已导入 `kiana_config::trust::project_trust::{AppMode, ...}`（:42-47）。
  需要新增 `use kiana_core::config::CONFIG_DIR_NAME;`（同 crate 的
  `cli/startup_ui.rs:76` 已有同样导入先例；`CONFIG_DIR_NAME` 的值是 `.kiana`）。
- 文件末尾是 `#[cfg(test)] mod tests`（:394 起），已有 5 个测试：
  `maps_app_modes_to_extension_modes`、`non_interactive_select_confirm_input_short_circuit`、
  `non_interactive_notify_writes_to_stderr`、`interactive_notify_is_a_no_op`、
  `views_share_has_ui_and_mode`。新测试加到同一 `mod tests` 末尾。
- 本文件目前**没有**任何 `format_*_warning` / `should_warn_*` / `warn_*` 函数；新增函数放在
  `extension_mode_for_app_mode`（:50-60）之后、`SelectCallback` 类型别名之前即可。
- `Output::write_line_stderr(&self, text: &str)`（`cli/setup.rs:206`）写 stderr 并追加换行；
  `Output::capture()` 可用于单测，`captured_stderr()` 读取。
- `AppMode`（`crates/kiana-config/src/trust/project_trust.rs:61-78`）：
  `Interactive | Print | Json | Rpc`，派生 `Debug, Clone, Copy, PartialEq, Eq`。

### `crates/kiana-coding-agent/src/app.rs`

- 导入区（:154-157）：
  ```rust
  use crate::cli::project_trust::{
      ProjectTrustAdapter, ProjectTrustEmitterAdapter, ProjectTrustOptions,
      create_project_trust_context_views,
  };
  ```
  需要把 `should_warn_untrusted_project`、`warn_untrusted_project` 加进该列表。
- `create_runtime_factory`（:2272 起）关键局部变量：
  - `let is_initial_runtime = session_start_event.is_none();`（:2284）；
  - `let has_trust_requiring_resources = has_trust_requiring_project_resources(&cwd);`（:2299，
    在 `should_resolve_project_trust` 之前，整个函数内有效）；
  - `captures.app_mode` 是 `AppMode`（`CreateRuntimeCaptures` 字段）；
  - `captures.parsed.help: bool`、`captures.parsed.list_models: Option<ListModelsArg>`；
  - `captures.output: Output`（:2356 已 `clone()` 给信任回调；:2496-2503 profile warning 也
    用了它）。
- 插入点（:2469-2474，逐字）：
  ```rust
      // 项目信任解析抛错优先于 reload 自身的失败（TS 在 reload 中途抛出，后续步骤不再执行）。
      if let Some(message) = lock_option(&project_trust_error).take() {
          return Err(AgentSessionRuntimeError::Other(message));
      }
      let services = services.map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;

      let settings_manager = services.settings_manager.clone();
  ```
  **警告调用放在 `let settings_manager = ...;` 之后**：此时 `services` 已成功、
  `project_trust_error` 已优先抛出，且 `services.settings_manager.is_project_trusted()`
  是最终信任值（见下条）。
- 最终信任值的来源：资源加载器在 `reload` 第 3 步 resolve 之后调用
  `self.settings_manager.set_project_trusted(trusted)`（`crates/kiana-resources/src/loader/mod.rs:961-967`），
  所以 `services.settings_manager.is_project_trusted()` 反映 resolve 结果，而不是
  `runtime_settings_manager` 创建时传入的初值。
- 关键顺序事实：**`--help` / `--list-models` 也会走 `create_agent_session_runtime`**
  （app.rs:803-806 先创建 runtime；`--help` 处理在 :861，`--list-models` 在 :874）。
  因此“help/list-models 不输出”必须由决策函数参数抑制，不能靠“这条路径不会进工厂”。
- `--approve`/`--no-approve`（`cli/args.rs:250-251`、:736-739）映射到
  `parsed.project_trust_override: Option<bool>`；本切片不得改变其行为。

### `crates/kiana-coding-agent/tests/product_e2e.rs`（1118 行）

- 顶部已有 `MockProvider`（本地 TCP OpenAI-compatible mock，:25-83）、`Workspace`
  （:283-537）、`ChildResult`（:596-611）、`session_args`（:613-619）。
- `Workspace::new()` 创建 `root/agent`、`root/project`，写 `agent/models.json`
  （provider `e2e`、model id `e2e-model`）与 `root/session.jsonl`（v3 header，cwd = project）。
- `Workspace::command_for`（:337-359）设置子进程环境（逐字要点）：
  `.current_dir(self.project())`、`HOME=root`、`KIANA_CODING_AGENT_DIR=root/agent`、
  `KIANA_PACKAGE_DIR=tests/fixtures/package_root`、`KIANA_CONTINUITY=1`、
  `KIANA_CONTINUITY_DIR=root/continuity`、`KIANA_OFFLINE=1`、`KIANA_SKIP_VERSION_CHECK=1`、
  `FORCE_COLOR=0`、`TERM=dumb`，并始终先加 `--session root/session.jsonl`。
- `Workspace::run(&[&str]) -> ChildResult` 用真实 `env!("CARGO_BIN_EXE_kiana")`，30 秒超时；
  `ChildResult` 有 `code/stdout/stderr/command` 与 `assert_success()`。
- `session_args(_session, rest)` 返回 `["--print", ...rest]`（第一个参数只是可读标签）。
- mock 请求读取先例（:658-666）：`workspace.provider.wait_for_requests(1, Duration::from_secs(30));`
  再 `let requests = workspace.provider.taken(); let body = serde_json::to_string(&requests[0])...`。
- 既有测试都是普通 `#[test]`；新测试同样用 `#[test]`，追加到文件末尾。
- `kiana-coding-agent` 的 `[dependencies]` 已含 `kiana-config`，测试可直接用
  `kiana_config::trust::manager::ProjectTrustStore`。
- `ProjectTrustStore::new(agent_dir: &str)`；`set(&self, cwd: &str, decision: Option<bool>)`
  内部 `normalize_cwd` 并写盘；`get(&self, cwd: &str) -> Result<Option<bool>, TrustError>`
  （`crates/kiana-config/src/trust/manager.rs:508-551`）。`crates/kiana-config/src/trust/mod.rs`
  有 `pub mod manager; pub mod project_trust;`。
- `--help` 输出含 `Usage:`（`cli/args.rs:836`）；`--list-models` 表格 stdout 含 model id
  （`e2e-model`），见 `cli/list_models.rs` 模块文档。

## 语义口径（必须严格按此实现）

1. **文案逐字固定**（AC15）：
   ```text
   Warning: This project is not trusted. Project resources (including {CONFIG_DIR_NAME} settings, agents, hooks, MCP servers, and instruction files) are ignored. Use --approve to trust it for this run, or /trust in interactive mode to save a decision.
   ```
   `{CONFIG_DIR_NAME}` 用 `format!` 插值（值 `.kiana`），单行、无 ANSI 转义、无前后空白。
   这是 WP07 规格逐字锁定的用户可见文案，**不要翻译成中文、不要改标点**。
2. `format_untrusted_project_warning()` 无参数，返回上述 `String`；不要在函数里读环境变量或
   信任状态。
3. `should_warn_untrusted_project` 返回值为：
   `is_initial_runtime && mode != AppMode::Interactive && !help && !list_models && has_resources && !project_trusted`。
   参数顺序固定为 `(is_initial_runtime, mode, help, list_models, has_resources, project_trusted)`；
   不要改签名、不要加选项结构体。
4. `warn_untrusted_project(output: &Output)` 函数体只做一件事：
   `output.write_line_stderr(&format_untrusted_project_warning());`
   **不得**用 `Style` 染色、不得 `eprintln!`、不得写 stdout。
5. `app.rs` 调用点唯一：`create_runtime_factory` 内、`let settings_manager = services.settings_manager.clone();`
   之后。调用条件逐字传：
   ```rust
   if should_warn_untrusted_project(
       is_initial_runtime,
       captures.app_mode,
       captures.parsed.help,
       captures.parsed.list_models.is_some(),
       has_trust_requiring_resources,
       settings_manager.is_project_trusted(),
   ) {
       warn_untrusted_project(&captures.output);
   }
   ```
   可加简体中文注释说明“只在首次创建、headless、有资源且未受信时提示；交互模式有自己的
   信任对话框；help/list-models 不提示”。**不要**在 `main`、信任回调或其它位置重复输出。
6. 不改信任决策：不读 `Settings`/环境变量，不改 `should_resolve_project_trust`、七步顺序、
   `project_trust_by_cwd` 缓存、`set_project_trusted` 调用；`--approve`/`--no-approve` 行为不变。
7. 不新增依赖；不新增 `serde_json` 序列化（AC17 的 `trust.json` 必须走生产
   `ProjectTrustStore::set`，禁止手拼 JSON）。
8. 不新增线程/`spawn`；不加 `#[ignore]`、不改既有测试、不加 `#[allow(...)]` 压制新告警。

## AC 与测试

### AC15 `untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode`

`crates/kiana-coding-agent/tests/product_e2e.rs`，普通 `#[test]`：

1. `let workspace = Workspace::new();`
   `std::fs::write(workspace.project().join("AGENTS.md"), "WP07_UNTRUSTED_MARKER project instructions")`。
2. `let result = workspace.run(&session_args("e2e-trust", &["--model", "e2e/e2e-model", "hello"]));`
   `result.assert_success();`
3. `workspace.provider.wait_for_requests(1, Duration::from_secs(30));`
   `let requests = workspace.provider.taken();`
   `let body = serde_json::to_string(&requests[0]).expect("request json");`
4. `let warning = kiana_coding_agent::cli::project_trust::format_untrusted_project_warning();`
   断言：
   - `result.code == 0`（`assert_success` 已覆盖）；
   - `result.stderr.matches(&warning).count() == 1`；
   - `result.stderr.contains(&format!("{warning}\n"))`（该行以换行结束）；
   - `!result.stdout.contains("Warning:")`；
   - `!body.contains("WP07_UNTRUSTED_MARKER")`。

失败信息里带上 `result.stderr` / `body` 便于复查。

### AC16 `approve_flag_loads_project_instructions_without_warning`

同文件，`#[test]`：

1. 同 AC15 的 `AGENTS.md` 夹具。
2. `workspace.run(&session_args("e2e-trust", &["--approve", "--model", "e2e/e2e-model", "hello"]))`。
3. `assert_success`；等待 1 个请求；`body` 断言 `body.contains("WP07_UNTRUSTED_MARKER")`；
   `!result.stderr.contains("This project is not trusted")`。

### AC17 `no_approve_overrides_stored_trust_true`

同文件，`#[test]`：

1. 同 AC15 的 `AGENTS.md` 夹具。
2. 生产路径写盘：
   ```rust
   let store = kiana_config::trust::manager::ProjectTrustStore::new(
       &workspace.root.path().join("agent").display().to_string(),
   );
   let project = workspace.project().display().to_string();
   store.set(&project, Some(true)).expect("write trust");
   assert_eq!(store.get(&project).expect("read trust"), Some(true));
   ```
   （`Workspace.root`、`MockProvider::wait_for_requests`/`taken` 都是同文件私有项；
   新测试也在 `tests/product_e2e.rs` 根模块内，可直接访问。）
3. 第一段：`--no-approve` 运行 → 等待请求 1 → body **不含**标记；
   `result.stderr.contains("This project is not trusted")`。
4. 第二段：不带 `--no-approve` 运行 → 等待请求 2 → `taken()[1]` 的 body **含**标记；
   `!result.stderr.contains("This project is not trusted")`。
   两段都 `assert_success()`。

### AC18 `help_and_list_models_never_print_the_untrusted_warning`

同文件，`#[test]`：

1. 同 AC15 夹具（未受信、含 `AGENTS.md`）。
2. `let help = workspace.run(&["--help"]);` —— `assert_success()`；断言
   `help.stdout.contains("Usage:")` 且 `!help.stderr.contains("This project is not trusted")`。
3. `let listed = workspace.run(&["--list-models"]);` —— `assert_success()`；断言
   `listed.stdout.contains("e2e-model")` 且 `!listed.stderr.contains("This project is not trusted")`。

### 单测（`cli/project_trust.rs` 的 `mod tests`）

1. `formats_untrusted_project_warning_verbatim`：用带 `.kiana` 字面量的完整字符串
   `assert_eq!(format_untrusted_project_warning(), "Warning: This project is not trusted. Project resources (including .kiana settings, agents, hooks, MCP servers, and instruction files) are ignored. Use --approve to trust it for this run, or /trust in interactive mode to save a decision.");`
   并断言不含 `'\n'`、不含 `'\u{1b}'`。
2. `should_warn_untrusted_project_follows_the_decision_table`：表驱动 `for (index, case)`，
   顺序固定（断言失败信息带 case 序号）：
   | # | is_initial | mode | help | list_models | has_resources | trusted | 期望 |
   |---|---|---|---|---|---|---|---|
   | 0 | true | Print | false | false | true | false | true |
   | 1 | true | Json | false | false | true | false | true |
   | 2 | true | Rpc | false | false | true | false | true |
   | 3 | true | Print | true | false | true | false | false |
   | 4 | true | Print | false | true | true | false | false |
   | 5 | true | Interactive | false | false | true | false | false |
   | 6 | false | Print | false | false | true | false | false |
   | 7 | true | Print | false | false | false | false | false |
   | 8 | true | Print | false | false | true | true | false |
3. `warn_untrusted_project_writes_one_line_to_stderr`：`Output::capture()` →
   `warn_untrusted_project(&output)` → `captured_stderr() == format!("{}\n", format_untrusted_project_warning())`
   且 `captured_stdout().is_empty()`。

## 不得触碰

- `crates/kiana-config/`（信任决策、store、`AppMode` 定义）、`crates/kiana-resources/`
  （S3 的加载门禁）。
- `cli/project_trust.rs` 既有 5 个测试、`create_project_trust_context*`、`ProjectTrustAdapter`、
  `ProjectTrustEmitterAdapter`。
- `create_runtime_factory` 的信任解析、诊断、迁移、profile warning 逻辑；只在指定位置插入
  警告调用与必要导入。
- `tests/product_e2e.rs` 的 `MockProvider`/`Workspace`/`ChildResult`/`session_args` 与既有 6 个测试。
- `schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`spec/`、
  `reference_project/`；`Cargo.toml`、`Cargo.lock`、`.config/nextest.toml`。
- `docs/` 下任何既有文档；本切片唯一文档产物是 `docs/plans/slices/WP07-S4_result.md`。

## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，手动按
   rustfmt 风格修正；不得顺手格式化无关文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试超时。
   本切片只新增测试与函数，不改既有用例。
5. **`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`spec/`、
   `reference_project/`、`docs/plans/plan/` 零改动**。
6. **只改下列文件**：
   - `crates/kiana-coding-agent/src/cli/project_trust.rs`（三个新函数与三个单测、必要导入）
   - `crates/kiana-coding-agent/src/app.rs`（import 列表、`create_runtime_factory` 内一处调用）
   - `crates/kiana-coding-agent/tests/product_e2e.rs`（四个 E2E，追加到文件末尾）
   - `docs/plans/slices/WP07-S4_result.md`（新建，结果报告）
   `git diff --stat` 应只出现上述前三个文件；不得顺手格式化、不得改无关内容。
7. **JSON 规则**：生产代码不得新增 `serde_json` 序列化；磁盘 JSON 只能走既有 API
   （AC17 的 `trust.json` 必须经 `ProjectTrustStore::set` 写入，禁止手拼 JSON）。
   E2E 测试内可用 `serde_json::to_string(&requests[0])` 把已收到的请求体转成字符串做
   `contains` 断言（仅测试断言用途，与既有 e2e 一致）。
8. **单线程约束**：生产代码不新增 `spawn` / 线程；E2E 用普通 `#[test]`（测试自带进程隔离）。
9. **取消语义**：生产代码不新增异步等待点；不引入超时替代取消。
10. **文案语言**：注释与报告用简体中文；标识符、测试名、错误码用英文。AC15 的 warning
    文案是规格逐字锁定的英文，**不得翻译、不得改标点或空格**；不要新增「TS 源：...」式
    历史溯源注释。
11. **测试隔离**：生产代码与测试都不得用 `std::env::set_var` 改进程环境变量；E2E 只通过
    `Workspace` 的临时目录与 `command_for` 的显式环境运行，不得读写真实 `~/.kiana` 或
    `/etc/kiana` 做断言。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-coding-agent
cargo nextest run -p kiana-coding-agent -E 'test(/formats_untrusted_project_warning_verbatim|should_warn_untrusted_project_follows_the_decision_table|warn_untrusted_project_writes_one_line_to_stderr/)'
cargo nextest run -p kiana-coding-agent -E 'test(/project_trust/)'
cargo nextest run -p kiana-coding-agent -E 'test(/untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode|approve_flag_loads_project_instructions_without_warning|no_approve_overrides_stored_trust_true|help_and_list_models_never_print_the_untrusted_warning/)'
cargo nextest run -p kiana-coding-agent --test product_e2e
cargo nextest run -p kiana-coding-agent
cargo clippy -p kiana-coding-agent
cargo fmt --check -p kiana-coding-agent
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --stat
git diff --check
git status --porcelain
```

期望：

- `cargo check -p kiana-coding-agent` 退出 0。
- 三个新单测定向运行恰好 3 个用例、3 个通过（`Summary ... 3 tests run: 3 passed`）。
- `project_trust` 筛选覆盖 `cli/project_trust.rs` 既有 5 个单测 + 新增 3 个，全绿。
- 四个新 E2E 定向运行 4 个用例全绿；`--test product_e2e` 全绿。
- `cargo nextest run -p kiana-coding-agent`：全绿优先；若出现失败，必须逐条记录测试名、
  错误文本与判定（环境限制 / 真实回归），已知时序 flake 重跑一次再报。
- `cargo clippy -p kiana-coding-agent` 退出 0；warning 数量不高于开工基线，不新增 warning，
  不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check -p kiana-coding-agent`：**开工前先跑一次记录基线**；改动后再跑，报告给出
  两轮对比，证明被改文件没有新增格式差异；若有，手动修正并复跑。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --stat` 只出现三个代码/测试文件（外加结果报告为未跟踪）。
- `git diff --check` 退出 0（无空白错误）。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

**已知环境限制（重要）**：codex 沙箱内不能创建 socket，`TcpListener::bind(("127.0.0.1", 0))`
返回 `EPERM`。`product_e2e.rs` 的 `MockProvider::start()` 依赖该调用，因此四个新 E2E 与既有
e2e 在沙箱内**必然**失败。处理方式：

- 照常执行上述命令，在报告中如实记录失败用例名与 `Operation not permitted` 错误文本，
  并明确标注“环境限制，待审查方在本机复跑”；
- **不得**为规避该限制而修改 `MockProvider`、`Workspace`、测试结构，或把用例 `#[ignore]`；
- 单测与 `cargo check`/`clippy`/`fmt` 必须真实跑通，不得跳过。

## 报告要求（写入 `docs/plans/slices/WP07-S4_result.md`）

六节，简体中文：

1. **目标达成**：AC15、AC16、AC17、AC18 逐条对照——三个函数签名与文案逐字形态、决策表
   9 条、app.rs 插入位置与实参、四个 E2E 的断言口径；说明信任值与 `has_resources` 的取值
   来源。
2. **改动清单**：逐文件给出位置（函数名或行号区间）、增删行数、改动摘要；新函数与调用点
   贴出关键代码；新增测试列出测试名与断言要点。
3. **验证输出**：上面每条命令的退出码与关键输出（check、三组定向 nextest 的 Summary、
   `--test product_e2e` 与全量 `kiana-coding-agent` 的结果、clippy 结论、fmt 两轮基线对比、
   `git diff --stat` 范围）。沙箱 socket 失败按上节要求记录。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
5. **未做/偏离**：明确列出未覆盖内容（S5–S8 的范围）与发现的后续建议（只记录，不改）。
6. **风险**：warning 只在首次创建 runtime 时输出的语义边界（例如会话中途信任状态变化不会
   再次提示）；`--help`/`--list-models` 依赖参数抑制而非路径分叉的脆弱点；其它既有 headless
   输出通道（JSON/RPC）收到 stderr warning 的兼容性。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
