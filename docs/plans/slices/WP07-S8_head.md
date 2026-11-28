## 目标

WP07 收尾切片：把用户指南改成与已实现的项目信任门一致，复跑 AC09 门禁回归，并完成
DoD 的 7 个 crate 全量测试、clippy 与格式检查。**本切片只改 Markdown 与模板报告，
不改任何代码、测试、夹具、依赖。**

## 现状事实（已核对，勿再推断）

- HEAD = `aa8339d`（WP07-S7）。WP07 S1–S7 已提交；本切片是 S8。
- **触发判定的实现**（`crates/kiana-config/src/trust/manager.rs`，勿改）：
  - `TRUST_REQUIRING_PROJECT_CONFIG_RESOURCES: [&str; 9]` =
    `settings.json`、`mcp.json`、`extensions`、`skills`、`prompts`、`themes`、
    `SYSTEM.md`、`APPEND_SYSTEM.md`、`agents`（相对 `<cwd>/.kiana`，目录存在即触发）。
  - `PROJECT_INSTRUCTION_FILE_CANDIDATES: [&str; 5]` =
    `AGENTS.override.md`、`AGENTS.md`、`AGENTS.MD`、`CLAUDE.md`、`CLAUDE.MD`，
    自 cwd 起沿祖先链逐级 `is_file()` 检查，碰到根为止。
  - 两者任一命中即「需要信任」；`settings.local.json` **不在**触发列表（但受信后才读取）。
  - `has_trust_requiring_project_resources(cwd)` 为假时七步判定第 2 步直接「受信」，
    不读 `trust.json`（坏 store 也不影响）。
- **headless warning 文案**（`crates/kiana-coding-agent/src/cli/project_trust.rs`，
  `format_untrusted_project_warning`，勿改）：
  `Warning: This project is not trusted. Project resources (including .kiana settings, agents, hooks, MCP servers, and instruction files) are ignored. Use --approve to trust it for this run, or /trust in interactive mode to save a decision.`
  其中 `.kiana` 由 `CONFIG_DIR_NAME` 插值。只写一次 stderr，stdout 不污染，退出码不变。
  `--help` / `--list-models` 与 Interactive 模式不输出（AC18 决策表）。
- **agents 加载器签名**（S2 已改）：
  `AgentDefinitionLoader::with_default_roots(cwd: impl AsRef<Path>, project_trusted: bool)`；
  `false` 时不加入 `<cwd>/.kiana/agents`，`spawn_named_subagent` 走同一判定。
- **trust 锁**：写 `trust.json` 前对 `dirname(trust.json)` 加目录锁，锁路径
  `<trust.json>.lock`；最多重试 10 次、间隔 20 ms，超时后以错误中止。
- **文档现行位置（行号会随编辑漂移，按标题与内容定位）**：
  - `docs/guide/settings.md` 的 `## 项目信任对项目设置的影响`（约 578–606 行）：
    目前是 6 条判定顺序 + 「有 UI 时弹出选择器」一句；效果表只有项目设置、
    `settings.local.json`、项目 MCP/扩展资源三列；无触发项清单、无 agents/指令。
  - `docs/guide/subagents.md`：约 38 行样例
    `AgentDefinitionLoader::with_default_roots(&cwd).load()`（1 参）；
    约 82 行「`spawn_named_subagent` 从默认目录（用户、项目、策略，加上内置定义）按名字查找」；
    约 97–98 行「`with_default_roots(cwd)` 只加入 user、project、policy 三个目录」与
    「默认加载器**不检查项目信任状态**：`<cwd>/.kiana/agents` 只要存在就会被读取」；
    约 371 行排查表「项目目录也不受信任检查影响」。
  - `docs/guide/headless.md` 的 `## 限制与排查`（约 326 行起）只有权限、模型、模式、
    退出码等条目，全文无项目信任内容。
  - `docs/guide/cli.md` 主 flag 表约 207–208 行：
    `--approve`/`-a`「本次运行信任项目本地文件」；`--no-approve`/`-na`「本次运行忽略项目本地文件」。
  - `docs/guide/troubleshooting.md`：约 322 行 MCP 未受信提示 bullet；
    约 453–460 行「磁盘与日志位置」表，`项目信任` 行只写
    `<agentDir>/trust.json`「目录 → 信任决定」，表内无 agents、指令、锁。
  - `docs/guide/memory.md` 约 346 行：「记忆子系统不检查项目信任状态」——实现未变，
    本切片只复核、**保持原文**。
- `ARCHITECTURE.md` 不需要改（本 WP 未新增 crate/模块）；不得改动。
- 既有文案中「项目信任对项目设置的影响」一节的判定顺序按
  `crates/kiana-config/src/trust/project_trust.rs` 模块文档的七步补全。

## 文档改动要求

### 1. `docs/guide/settings.md`

- 将「项目信任对项目设置的影响」的判定顺序补成完整七步：命令行覆盖 →
  无需要信任的资源 ⇒ 受信 → 扩展 `project_trust` 事件 → `trust.json` 最近父目录决定 →
  `defaultProjectTrust` → 无交互 UI ⇒ 不受信 → 有 UI 时弹出选择器并（按选择）保存。
- 新增「什么会让项目需要信任」清单，明确满足任一即触发：
  - `<cwd>/.kiana/` 下存在 `settings.json`、`mcp.json`、`extensions`、`skills`、
    `prompts`、`themes`、`SYSTEM.md`、`APPEND_SYSTEM.md`、`agents` 任一项；
  - cwd 或其任一祖先目录存在 `AGENTS.override.md`、`AGENTS.md`、`AGENTS.MD`、
    `CLAUDE.md`、`CLAUDE.MD` 任一文件；
  - 补充：`settings.local.json` 不单独触发判定，但项目受信后才会读取；
    没有触发项时走第 2 步短路，不读 `trust.json`（坏文件也不影响启动）。
- 效果表补「项目 agents / 指令文件」列（或在表下补对应行）：受信读取、不受信忽略。
- 保留既有结构、措辞与链接，只做增补；不要重写整节。

### 2. `docs/guide/subagents.md`

- 加载样例改成 2 参签名，并给出 `project_trusted` 来源的注释，例如：

  ```rust
  // 生产路径使用 SettingsManager::is_project_trusted() 的最终值。
  let project_trusted = true;
  let report = AgentDefinitionLoader::with_default_roots(&cwd, project_trusted).load();
  ```

- 「目录与优先级」补充：`with_default_roots(cwd, project_trusted)` 在
  `project_trusted == false` 时不加入 `<cwd>/.kiana/agents`，只保留 user/policy 与内置定义；
  生产路径由 `SettingsManager::is_project_trusted()` 传入。
- 把「默认加载器不检查项目信任状态」改为「加载器自身不做判定，由调用方传入信任结果；
  生产路径未受信时跳过项目 agents」。
- 约 82 行 `spawn_named_subagent` 的目录描述补「项目目录仅在项目受信任时参与查找」
  （若该句与门禁矛盾则一并修正）。
- 排查表「项目目录也不受信任检查影响」改为「项目 agents 受信任门禁：未受信时
  `<cwd>/.kiana/agents` 不加载；用 `--approve` 或交互模式 `/trust` 解除」。

### 3. `docs/guide/headless.md`

在 `## 限制与排查` 内新增 `### 项目信任` 小节，至少覆盖：

- 无头模式没有交互 UI，`defaultProjectTrust` 为默认 `ask` 时未受信项目按不受信处理。
- 未受信时向 stderr 写一行 warning，逐字文案如上（含 `.kiana`）；stdout 不受污染，
  退出码不变（仍为 `0`）。
- `--approve` 让本次运行受信；`--no-approve` 强制本次忽略；都不写 `trust.json`。
- 被忽略的资源清单：项目 `.kiana` 设置、agents、hooks、MCP、扩展/技能/提示词/主题、
  `SYSTEM.md`/`APPEND_SYSTEM.md`，以及项目和祖先目录的指令文件。
- 项目没有需要信任的资源时不输出 warning；`--help` / `--list-models` 不输出该 warning；
  `--mode json` / `rpc` 的 warning 同样只写 stderr。
- 与既有条目风格一致（短句、加粗关键词、行内代码），不要复制大段 settings 文档。

### 4. `docs/guide/cli.md`

主 flag 表 `--approve` / `--no-approve` 两行补覆盖范围：项目 settings（含
`settings.local.json`）、项目 agents、hooks、MCP、扩展/技能/提示词/主题、
`SYSTEM.md`/`APPEND_SYSTEM.md`、项目及祖先目录的指令文件；只影响本次运行，不写
`trust.json`。其余子命令表（`install`/`remove`/`list`/`config`）保持原文。

### 5. `docs/guide/troubleshooting.md`

- MCP 未受信 bullet 附近补一条：项目 agents 与指令文件同样被忽略，解除方式同为
  `--approve` 或 `/trust`。
- 「磁盘与日志位置」表：
  - `项目信任` 行补锁文件与重试口径（`<agentDir>/trust.json.lock`，最多 10 次 × 20 ms）；
  - 新增 `项目 agents` 行：`<cwd>/.kiana/agents`，仅项目受信任时加载；
  - 新增 `项目指令` 行：`<cwd>/.kiana` 与祖先目录的 `AGENTS*.md` / `CLAUDE*.md`，
    仅项目受信任时加载。
- 「限制与排查」补两条：项目 agents/指令没加载（检查信任，`--approve`/`/trust`）；
  `trust.json.lock` 被占用（另一个 kiana 进程正在写信任决定，等待重试；持续失败再查残留锁）。

### 6. `docs/guide/memory.md`

只复核 346 行「记忆子系统不检查项目信任状态」；实现未变，保持原文。在报告第 1 节
记录复核结论。

## 语义口径

1. 文档描述必须与 S1–S7 的已实现行为一致；不得承诺未实现的行为（如 `--require-trust`、
   `$HOME` 边界、原子写）。
2. 七步判定顺序、触发项清单、warning 文案、锁重试参数以本任务书「现状事实」为准；
   不得改写 warning 文案。
3. 只改上述 5 个 Markdown；`memory.md` 不改。不得顺手改其它文档或 `README`。
4. 不得新增「TS 源：...」式溯源注释；文档中引用参考实现时用现有风格（如需）。
5. 中文文档用简体中文；代码标识符、路径、文案保持原样。
6. 报告与任务书其余要求同前。

## 不得触碰

- 任何 `crates/**`、`schemas/**`、`Cargo.toml`、`Cargo.lock`、`ARCHITECTURE.md`、
  `CLAUDE.md`、`docs/implementation/`、`docs/plans/plan/`、`spec/`、`reference_project/`；
- `docs/guide/memory.md` 及其它未列出的文档；
- 任何测试、夹具、`*.snap`；不得新增 `*.snap.new`。
