# WP07 项目信任门

## 目标与范围（含明确不做的内容）

把「项目信任」补成真正的项目级资源总开关：未受信仓库不加载项目 `.kiana/agents`、项目/祖先目录的指令文件（`AGENTS*.md`、`CLAUDE*.md`），并与已经门禁的 hooks、MCP、项目 settings、`SYSTEM.md`/`APPEND_SYSTEM.md`、扩展/技能/提示词/主题保持一致；headless 下给出可判定的行为（一行 stderr warning、stdout 不受污染、退出码不变）。首次进入仓库的信任提示与持久化已实现（七步判定、`trust.json`、父目录继承、会话级选项），本 WP 只补缺口、补测试、修文档，不重写这套机制。

### 实现内容

1. 触发范围：`TRUST_REQUIRING_PROJECT_CONFIG_RESOURCES` 增加 `"agents"`；新增项目指令候选常量与祖先链触发判断（kiana-config 单一真源）。
2. `.kiana/agents` 门禁：`AgentDefinitionLoader::with_default_roots(cwd, project_trusted)`，未受信不挂 Project root；`load_subagent_definition` 从 `SettingsManager` 读信任值。
3. 指令门禁：新增 `load_project_context_files_with_trust(cwd, agent_dir, project_trusted)`，未受信时跳过 cwd→根的祖先链，只保留全局 `<agent_dir>` 命中的那一个候选文件（不一定叫 `AGENTS.md`，按既有候选顺序取第一个）；2 参入口保持受信语义。
4. headless 行为：Print/Json/Rpc 且未受信且有需要信任的资源时，向 stderr 打一行固定文案；`--help`/`--list-models` 与 Interactive 不打。
5. 一致性清理：删除 `app.rs` 信任判定 else 分支里不可达的 store 读取；把「reload 自动信任候选」提成可测函数。
6. 测试与文档：补负例（损坏 `trust.json`、锁占用、UI 选择写盘失败）、兼容例（`trust.json` 字节、父目录继承、会话级选项、扩展覆盖顺序）与真实二进制 e2e。

### 明确不做

- 不引入新的信任存储格式、不做版本迁移；`trust.json` 的键序、缩进、尾换行、`null` 语义一律不变。
- 不改 `resolve_project_trusted` 的七步顺序；尤其第 2 步「无需要信任的资源 ⇒ `true`，且不读 store」保持不变。
- 不移植 Claude Code 的「home 目录 session-only 信任」。
- 不做 `trust.json` 原子写（temp + rename）。
- 不改变 hooks/MCP/项目 settings/`SYSTEM.md`/`APPEND_SYSTEM.md`/扩展/技能/提示词/主题的既有门禁语义。
- 不为未受信 headless 增加非零退出码；未受信不是错误。
- 不引入 git 根目录检测，也不为祖先指令链引入 `$HOME` 边界（见开放问题 1）。
- 不新增依赖（`Cargo.toml` 不动，ARCHITECTURE.md 附录 A 不动）。
- 不重写既有 TS 溯源注释（ADR-016）；仅在同文件内修正与实现矛盾的旧描述。

### 实现口径（codex 必须遵守）

| 编号 | 口径 | 理由/证据 |
|---|---|---|
| D1 | 任何写入磁盘、进入协议流、发给模型的 JSON 必须走 `kiana-json` | CLAUDE.md 硬约束 3；本 WP 不新增持久化 JSON，测试里构造 fixture 可用 `serde_json` |
| D2 | 不新增依赖；优先用现有 `std::fs`、`kiana_core::paths`、`Output` | CLAUDE.md 依赖约束 |
| D3 | 指令文件的触发判断用 `Path::is_file()`，`.kiana/<resource>` 沿用 `Path::exists()` | 目录名恰好叫 `AGENTS.md` 不应触发；既有资源条目语义不变 |
| D4 | `resolve_project_trusted` 第 2 步（`project_trust.rs:253-255`）不动：无资源直接 `Ok(true)`，不读 store | 否则任何空仓库都会读 `trust.json`，损坏文件会拖垮所有启动 |
| D5 | 信任结论只有一个出口：`SettingsManager::set_project_trusted` → `is_project_trusted()`；不允许 loader 再单独查 store | `loader/mod.rs:929-970` 在 reload 里设值；`SettingsManager` 的 `state` 是共享 `RwLock`（`settings/mod.rs:1048-1053,1363-1365,1655-1662`），克隆可见 |
| D6 | headless warning 文案由单一函数产出，字节精确、无 ANSI 颜色、一次一行；用 `Output::write_line_stderr` | 彩色输出随 `FORCE_COLOR`/`NO_COLOR` 变化，e2e 不可判定；现有 warning 先例 `app.rs:888` |
| D7 | 项目 agents 的过滤放在 `with_default_roots` 构造 roots 时，不放在 `load()` | `load()` 是纯加载器，`roots` 是私有字段；构造时过滤可被单测直接观察 |
| D8 | 2 参 `load_project_context_files` 保留且等价于 `project_trusted=true` | 它是 SDK/测试的既有入口，改动会波及 kiana-resources 之外 |
| D9 | 持久化格式变化 = 0；若测试需要新 fixture，放进 `tests/fixtures/` 并提交 | 已落盘数据依赖字节稳定 |
| D10 | 本 WP 的加载器都是同步路径，不引入 `CancellationToken`；`resolve_project_trusted` 的异步签名不变 | CLAUDE.md 硬约束 5 只约束新的可取消操作 |
| D11 | 测试统一 `cargo nextest run -p <crate> -E 'test(<name>)'`；快照用 insta；禁止 `cargo fmt` 改文件（只 `--check`） | CLAUDE.md 测试与格式约束 |

## 现状（证据）

审计报告的相关结论：`14-skills-agents-plugins.md` 指出项目 agents 与项目指令没有信任门禁；`13-hooks.md`、`12-mcp.md` 确认项目 hooks / 项目 MCP 已经门禁；`01-memory.md` 确认 memory 子系统不查信任（属设计，不在本 WP 范围）。下面每条都在当前工作树上逐行核对过（`agent_session` 已拆成目录模块）。

1. **trust store 与锁已实现。** `crates/kiana-config/src/trust/manager.rs:106` 定义 `type TrustFile = IndexMap<String, Option<bool>>`；`:109-118` 是 `TRUST_REQUIRING_PROJECT_CONFIG_RESOURCES: [&str; 8]`（`settings.json`、`mcp.json`、`extensions`、`skills`、`prompts`、`themes`、`SYSTEM.md`、`APPEND_SYSTEM.md`）；`:293-325` 读、`:350-364` 渲染、`:381-395` 写出、`:415-429` 目录锁；`crates/kiana-config/src/auth/lock.rs:99-102` 为 10 次 × 20 ms，`:412` 的 `LockError::Locked` 文案是 `Lock file is already being held`，`:186` 的 `sync_default().stale_ms` 是 10_000，`:754` 的 `is_lock_stale` 按锁目录 mtime 严格小于判定过期。
2. **触发判断缺 agents 与指令。** `manager.rs:442-486` 的 `has_trust_requiring_project_resources`：先查 `<cwd>/.kiana/<8 项>`（`Path::exists()`，只看 cwd 一层），再从 cwd 到根查 `.agents/skills`（排除 `$HOME/.agents/skills`）。没有 `"agents"`，也没有 `AGENTS.md`/`CLAUDE.md` 等指令候选；因此「只含项目 agents 或只含项目 AGENTS.md」的仓库永远不触发信任判定。
3. **已门禁的资源（回归对象）。** 项目 hooks 在 `crates/kiana-hooks/src/runner.rs:114-131` 按 `source.requires_trust() && !trusted` 丢弃；项目 MCP 在 `crates/kiana-builtin-extensions/tests/mcp_config.rs:36,80-92` 有未受信断言；项目 settings 的写入在 `crates/kiana-config/src/settings/mod.rs:882`（setter 拒绝）与 `:942`（持久化队列拒绝）受信任门禁，加载在 `:3599` 直接返回默认值（`:1048` 为内部 getter）；`.kiana/SYSTEM.md` 与 `.kiana/APPEND_SYSTEM.md` 在 `crates/kiana-resources/src/loader/mod.rs:1946-1984` 读 `self.settings_manager.is_project_trusted()`；扩展/技能/提示词/主题在 `crates/kiana-resources/tests/resource_loader.rs:816-889` 有覆盖。
4. **项目 agents 未门禁。** `crates/kiana-session/src/agent_definition/mod.rs:469-486` 的 `with_default_roots(cwd)` 无条件加入 `User`（`<get_agent_dir()>/agents`）、`Project`（`<cwd>/.kiana/agents`）、`Policy`（`/etc/kiana/agents`）；`load` 从 `:521` 起只按来源排序并读 `.md`。生产调用点唯一：`crates/kiana-session/src/agent_session/subagent.rs:213-233`（`load_subagent_definition`，:218 构造 loader）。`docs/guide/subagents.md:98` 明说「默认加载器**不检查项目信任状态**」，`:371` 也把项目目录列为不受信任检查影响。
5. **项目/祖先指令未门禁。** `crates/kiana-resources/src/loader/context_files.rs:43-49` 私有常量 `CONTEXT_FILE_CANDIDATES: [&str; 5]`（`AGENTS.override.md`、`AGENTS.md`、`AGENTS.MD`、`CLAUDE.md`、`CLAUDE.MD`）；`:155-207` 的 `load_project_context_files(cwd, agent_dir)` 先读 `<agent_dir>` 的全局文件，再从 cwd 到根逐级 `find_shadowed_context_file`，没有信任参数；唯一调用点 `loader/mod.rs:1275-1288`（reload 第 24 步）按原样传入。
6. **七步判定已实现且顺序固定。** `crates/kiana-config/src/trust/project_trust.rs:1-56` 模块文档列出顺序（override → 无资源 ⇒ true → 扩展 `project_trust` 事件 → store → `defaultProjectTrust` → 无 UI ⇒ false → UI 选择并保存）；`:247-304` 是实现。`:253-255` 的无资源短路不读 store。`:193` 的提示文案由 `tests/fixtures/trust/prompt.json` 锁定。
7. **app 接线有一个不可达分支。** `crates/kiana-coding-agent/src/app.rs:2071` 定义 `is_initial_runtime`；`:2084-2088` 计算 `cached_project_trust`、`has_trust_requiring_resources`、`should_resolve_project_trust`；`:2090-2103` 的 else 分支（读 `captures.trust_store`）只有当 override、cache 都没有且 `!has_trust_requiring_resources` 时才可能进入，而这里的 `||` 短路已经返回 `true`，所以 store 读取永远不执行（死代码）。`:2105` 用初值构造 `SettingsManager`；`:2124` 构造 `ResourceLoaderReloadOptions`、`:2138` 安装 `resolve_project_trust` 回调（回调里调 `resolve_project_trusted`）；`:2156` 计算 `has_ui = is_initial_runtime && trust_prompt_mode == AppMode::Interactive`。
8. **headless 完全没有信任提示。** CLI 的 `Mode` 定义在 `crates/kiana-coding-agent/src/cli/args.rs:55-63`（`Text`/`Json`/`Rpc`，`--mode` 在 `:356`）；`AppMode`（`Interactive`/`Print`/`Json`/`Rpc`）定义在 `crates/kiana-config/src/trust/project_trust.rs:60-74`，由 `crates/kiana-coding-agent/src/app.rs:1103` 的 `resolve_app_mode` 在 `:423` 调用后得出。`app.rs:578-582` 把 `--help`/`--list-models` 的 `trust_prompt_mode` 压成 `Print`，但这两条路径仍然构造 runtime（`tests/regressions_gate_fixes.rs:160-188` 用 `--help` 证明坏 `trust.json` 会以 exit 1 中止），目前未受信时既不提示也不在文档里说明。
9. **默认信任导致既有 harness 不受影响。** `SettingsManager::create_with_options` 的 `project_trusted.unwrap_or(true)` 在 `settings/mod.rs:1244`；`crates/kiana-session/tests/common/mod.rs:264` 的 `HarnessOptions.settings_manager` 与 `:516-520` 的选用逻辑让测试可显式注入 false。
10. **交互态提示与自动信任已存在。** `crates/kiana-interactive/src/interactive_mode/render.rs:493-521` 的 `render_project_trust_warning_if_needed` 在「未受信且存在需要信任的资源」时显示 `This project is not trusted. Project .kiana resources and packages are ignored. Use /trust to save a trust decision, then restart kiana.`（`.kiana` 由 `kiana_core::config::CONFIG_DIR_NAME` 插值；无测试锁文案）；`crates/kiana-interactive/src/interactive_mode/session.rs:1003-1062` 的 `maybe_save_implicit_project_trust_after_reload` 只在自动信任候选匹配时落盘 `Some(true)`。
11. **测试现状。** `crates/kiana-config/tests/trust_manager.rs:116-149` 的 `detects_trust_requiring_project_resources` 没有 agents/指令断言；`:151` 的 `renders_trust_json_matching_ts_golden_fixtures`、`:75` 的写盘字节测试已锁定格式；`:44` 已覆盖 store 级父目录继承（`get_entry` 返回祖先 `path`），`:284` 的 `builds_project_trust_options_in_order` 已覆盖 `Trust parent folder` 选项写父删子。`crates/kiana-config/tests/project_trust.rs` 覆盖七步（`trust_override_wins_over_everything:87`、`returns_true_without_trust_requiring_resources:105`、`extension_event_outcome_is_applied:116`、`stored_decision_wins_over_defaults:194`、`default_project_trust_setting_is_applied:212`、`ask_without_ui_returns_false:228`、`ui_selection_saves_updates:243`、`formats_the_project_trust_prompt_verbatim:321`、`save_project_trust_prompt_result_only_writes_non_empty_updates:337`）。真实缺口是：resolve 级别没有「父目录决定继承到子目录」用例（store 级已测）、没有锁冲突、没有「agents-only 项目读 store」、没有 0 字节/崩溃遗留锁的恢复用例。`crates/kiana-resources/tests/resource_loader.rs:816-889` 的 `should_skip_project_resources_that_require_trust_when_project_is_not_trusted` **反向断言项目 `AGENTS.md` 被加载**（`:864` 的 `any(...cwd/AGENTS.md)`；全局 `<agent_dir>/AGENTS.md` 的 `any` 在 `:859`），改完门禁后必须翻转项目那一条。
12. **真实二进制 e2e 底座可用。** `crates/kiana-coding-agent/tests/product_e2e.rs:283-450` 的 `Workspace`（结构体 `:283-286`、`impl` `:288-450`；env_clear、`HOME`=root、`KIANA_CODING_AGENT_DIR`=root/agent、`--session`、30 s 超时，`run` 在 `:361-388`）与 `MockProvider`（`:25-83`，记录完整请求体、`wait_for_requests`、`taken`）；`session_args`（:616）自动前置 `--print`。`tests/regressions_gate_fixes.rs:42-118` 的 `prepare_cli`/`run_cli`（`run_cli` 在 `:96`）适合做坏 store、锁、`--help` 的启动级断言。
13. **文档已有不实描述。** `docs/guide/settings.md:439-466`（判定顺序与效果表、`--approve`、`/trust`、`trust.json` 说明）没有项目 agents 与指令文件；`docs/guide/subagents.md:97-98,371` 明确说项目 agents 不受信任检查；`docs/guide/troubleshooting.md:313`（MCP）与 `:444-449`（路径表）未提 agents/指令/`trust.json.lock`；`docs/guide/cli.md:186-187` 的 `--approve`/`--no-approve` 未说明覆盖范围；`docs/guide/headless.md` 全文无信任内容（章节在 `:83`、`:326`）；`docs/guide/memory.md:346` 的「memory 不查信任」仍然成立，不改。
14. **任务描述里的参照物有一处偏差。** `reference_project/ClaudeCode/src/utils/permissions/permissionSetup.ts` 里没有项目信任逻辑；Claude Code 的真实实现在 `src/utils/config.ts:705-761`（`computeTrustDialogAccepted` `:705-743`、`isPathTrusted` `:752-761`、会话级信任、祖先遍历）与 `src/components/TrustDialog/TrustDialog.tsx:174-179`（home 目录会话信任、`saveCurrentProjectConfig`）及 `:207-209`（提示文案）。其余参照点都存在，行号见下表；其中 `mcpServerApproval.tsx` 只是 MCP 服务器级逐个审批对话框（`handleMcpjsonServerApprovals`），不是项目信任门，归 WP17，不在本 WP 采用。

## 可抄来源

路径均相对 `/home/ctyun/code/kiana/reference_project/`。许可只做记录，不影响采纳（用户口径：能抄就抄）。ClaudeCode 仓库没有 LICENSE 文件。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `codex/codex-rs/config/src/loader/mod.rs:1115-1120` | Apache-2.0 | `ProjectTrustDecision`：`Option<TrustLevel>` 表达「未决定」，与显式 `Untrusted` 区分 | Kiana 用 `Option<bool>` 已等价；只借语义写注释，不改类型 | `crates/kiana-config/src/trust/manager.rs:106` 附近注释 |
| `codex/codex-rs/config/src/project_trust.rs:9-71` | Apache-2.0 | `ProjectTrustPath` + `ProjectTrustLookup::from_paths`：同一目录的原始/规范化两种拼写，cwd 键先于仓库根键 | 只借「同一路径可能有多种拼写、比较前必须规范化」；Kiana 的 `normalize_cwd`（`manager.rs:180`）单键方案不引入 repo root 查找 | `crates/kiana-config/src/trust/manager.rs:180` 注释 |
| `codex/codex-rs/config/src/loader/mod.rs:1137-1154` | Apache-2.0 | `decision_for_dir`：从目录逐级向上取最近的有效决定 | Kiana `find_nearest_trust_entry` 已实现；补「父目录继承」独立测试 | `crates/kiana-config/tests/project_trust.rs`（AC12） |
| `codex/codex-rs/config/src/loader/mod.rs:1156-1174` | Apache-2.0 | `disabled_reason_for_decision`：显式不受信 vs 未决定的措辞区分 | 本期只用一种 warning 文案，不区分；避免多分支文案 | `crates/kiana-coding-agent/src/cli/project_trust.rs`（不采用分支） |
| `codex/codex-rs/config/src/config_toml.rs:641` | Apache-2.0 | `is_untrusted()`：只有显式 `Untrusted` 才跳过项目配置 | 与 Kiana 的 `Some(false)` 对齐；`None` 表示未决定 | `crates/kiana-config/src/trust/manager.rs` 文档 |
| `codex/codex-rs/core/src/agents_md.rs:67` | Apache-2.0 | 未受信项目跳过 `AGENTS.md` 加载 | 直接照搬判定点：在指令加载入口按信任值过滤，而不是加载后过滤 | `crates/kiana-resources/src/loader/context_files.rs:155-207`（AC07） |
| `codex/codex-rs/exec/src/approval_warning.rs:6-29` | Apache-2.0 | `warn_if_human_approval`：非交互模式下需要人工审批时，第一次向 stderr 打一条解释 + 解法 | 与 `exec/src/lib.rs:686-698` 同构但更近；取「只在真正无 UI 时打、一次、stderr」的结构，文案压成一行 | `crates/kiana-coding-agent/src/cli/project_trust.rs`（AC15） |
| `codex/codex-rs/exec/src/lib.rs:572-600` | Apache-2.0 | `--trust` 覆盖项目配置；显式不受信项目不会被 `--trust` 静默翻转 | **不要照搬**：Kiana 的 CLI override 是最高优先级（既有契约 `trust_override_wins_over_everything`）；只借「显式决定要能被用户看见」的思路 | 无（有意分歧，写进 AC22 说明） |
| `codex/codex-rs/exec/src/lib.rs:686-698` | Apache-2.0 | 项目层因不受信被禁用时，向 stderr 打一条 `warning: ... --trust ...` 长文案 | 取「一次、stderr、无前缀装饰」结构；文案换成 Kiana 单行版本 | `crates/kiana-coding-agent/src/cli/project_trust.rs`（AC15） |
| `codex/codex-rs/exec/src/cli.rs:60-63` | Apache-2.0 | `--trust` 的 flag 定义与帮助语 | Kiana 已有 `--approve`/`-a`、`--no-approve`/`-na`（`cli/args.rs:665-668`），只改文档 | `docs/guide/cli.md:186-187` |
| `codex/codex-rs/git-utils/src/trust.rs:12-24` | Apache-2.0 | `resolve_root_git_project_for_trust`：按 git 主仓库根（含 worktree）做信任键 | **不采用**：Kiana 以 cwd/祖先目录为键，且「明确不做」git 根检测；记录差异，避免后续误抄 | 无 |
| `ClaudeCode/src/utils/config.ts:705-743` | 无 LICENSE 文件（仓库未声明） | `computeTrustDialogAccepted`：项目级 dialog 记录、home 目录会话信任、祖先目录逐级检查 | 祖先遍历与「最近决定胜出」用于 AC12 对照；home 会话信任不移植 | `crates/kiana-config/tests/project_trust.rs`（AC12/AC13） |
| `ClaudeCode/src/utils/config.ts:752-761` | 无 LICENSE 文件 | `isPathTrusted`：按路径聚合判定 | 与 Kiana `get_entry` 语义对照，补注释 | `crates/kiana-config/src/trust/manager.rs:520` 附近注释 |
| `ClaudeCode/src/components/TrustDialog/TrustDialog.tsx:174-179` | 无 LICENSE 文件 | home 目录走 `setSessionTrustAccepted(true)`，否则 `saveCurrentProjectConfig` 持久化 | 只借「会话级 vs 持久化」两类选项的分层；Kiana 已实现 | `crates/kiana-config/tests/project_trust.rs:243`（AC13） |
| `ClaudeCode/src/components/TrustDialog/TrustDialog.tsx:207-209` | 无 LICENSE 文件 | 信任对话框的标题/正文文案 | 不照抄英文文案（Kiana 文案已冻结在 fixture），只用于 AC23 判断哪些字串不能动 | `crates/kiana-config/tests/fixtures/trust/prompt.json` |
| `gemini-cli/packages/core/src/utils/trust.ts:47-83` | Apache-2.0 | `checkPathTrust`：非法信任文件视为致命错误；环境变量/IDE 可覆盖 | 借鉴「坏文件不可降级为 warning」；Kiana 已有 exit 1 行为，补负例 | `crates/kiana-coding-agent/tests/regressions_gate_fixes.rs`（AC19） |
| `gemini-cli/packages/core/src/utils/trust.ts:157-197` | Apache-2.0 | 最长匹配的祖先规则 + `TRUST_PARENT` 作用于父目录 | 与 Kiana「最近祖先决定」等价；`Trust parent folder` 的写父删子语义可对照 | `crates/kiana-config/tests/project_trust.rs`（AC12） |
| `gemini-cli/packages/cli/src/config/trustedFolders.ts:32` | Apache-2.0 | `isFolderTrustEnabled`：功能开关与策略读入 | 不引入开关；只用于确认「信任检查应在资源加载前」 | 无 |
| `qwen-code/packages/cli/src/config/trustedFolders.ts:35-64` | Apache-2.0 | `trustedFolders.json`、`TrustLevel {TRUST_FOLDER, TRUST_PARENT, DO_NOT_TRUST}` | 三态映射到 Kiana `Option<bool>` + 父目录继承；不新增文件 | `crates/kiana-config/src/trust/manager.rs` 文档 |
| `qwen-code/packages/cli/src/config/trust-precedence.ts:75-103` | Apache-2.0 | 最深规则胜出；同深度时 `untrusted` 优先 | 用于 AC12「子目录显式决定覆盖父目录」的断言设计 | `crates/kiana-config/tests/project_trust.rs`（AC12） |
| `ClaudeCode/src/utils/permissions/permissionSetup.ts` | 无 LICENSE 文件 | 无项目信任逻辑（任务描述误列） | 不采用；真实位置见上面两行 ClaudeCode 条目 | 无 |
| `ClaudeCode/src/services/mcpServerApproval.tsx:15-40` | 无 LICENSE 文件 | 项目 MCP 服务器逐个审批（pending 状态），不是项目信任 | 不采用；Kiana 的项目 MCP 已由信任门统一门禁（`mcp_config.rs`） | 无 |


## 验收条件

通用约定：所有涉及信任存储字节的断言，先 `fs::read`/`fs::read_to_string` 再逐字节比较，禁止先 parse 再比较；新测试一律 `cargo nextest run -p <crate> -E 'test(<name>)'`；真实二进制断言用 `tests/product_e2e.rs` 的 `Workspace`/`MockProvider` 或 `tests/regressions_gate_fixes.rs` 的 `run_cli`；快照用 insta（`*.snap` 提交，`*.snap.new` 不入库）。反向触发用例（期望 `false`）依赖运行环境的祖先目录不含指令候选文件：本机 `/`、`/tmp` 均无 `AGENTS*.md`/`CLAUDE*.md`（已核对），测试需用 `TempDir` 内的嵌套目录自造祖先，不得假设 `/home` 下真实文件。

### A. 触发范围

**WP07-AC01 `.kiana/agents` 计入触发资源**

- 场景：Given 临时 cwd 下只有 `.kiana/agents/`（空目录），When `has_trust_requiring_project_resources(cwd)`，Then 返回 `true`；Given 只有 `.kiana/agents/x.md`，Then 同样 `true`；Given cwd 没有任何 `.kiana` 资源且无指令文件，Then `false`。
- 验证方式：扩展 `crates/kiana-config/tests/trust_manager.rs:116` 的 `detects_trust_requiring_project_resources`，新增 `fs::create_dir_all(cwd/.kiana/agents)` 与写 `.md` 两组断言；运行 `cargo nextest run -p kiana-config -E 'test(detects_trust_requiring_project_resources)'`。
- 通过判据：三组断言全绿；`TRUST_REQUIRING_PROJECT_CONFIG_RESOURCES.len() == 9` 且包含 `"agents"`（同测试内断言）。

**WP07-AC02 项目/祖先指令文件计入触发资源**

- 场景：Given cwd 下分别只有 `AGENTS.override.md`、`AGENTS.md`、`AGENTS.MD`、`CLAUDE.md`、`CLAUDE.MD` 之一，Then 每种都返回 `true`；Given 只有父目录（`TempDir` 内自造）有 `AGENTS.md`，When 检查子目录，Then `true`；Given cwd 下存在**名为 `AGENTS.md` 的目录**，Then `false`；Given 只有 `README.md`，Then `false`。
- 验证方式：`crates/kiana-config/tests/trust_manager.rs` 新增 `detects_project_instruction_files_as_trust_requiring`；运行 `cargo nextest run -p kiana-config -E 'test(detects_project_instruction_files_as_trust_requiring)'`。
- 通过判据：5 个候选逐一为 `true`；目录同名用例为 `false`（证明用了 `is_file()`）；父目录用例为 `true`；`README.md` 用例为 `false`。

**WP07-AC03 指令候选单一真源，跨 crate 不漂移**

- 场景：Given `kiana-config` 暴露 `pub const PROJECT_INSTRUCTION_FILE_CANDIDATES: [&str; 5]`，`kiana-resources` 的私有 `CONTEXT_FILE_CANDIDATES` 必须是它的绑定（`const CONTEXT_FILE_CANDIDATES: [&str; 5] = kiana_config::trust::manager::PROJECT_INSTRUCTION_FILE_CANDIDATES;`）；When 任一侧被修改，Then 编译期即跟随，顺序断言能发现手写复制。
- 验证方式：`crates/kiana-config/tests/trust_manager.rs` 新增 `project_instruction_candidates_are_frozen`，断言等于逐字数组 `["AGENTS.override.md","AGENTS.md","AGENTS.MD","CLAUDE.md","CLAUDE.MD"]`；`crates/kiana-resources/src/loader/context_files.rs` 新增 `#[cfg(test)] mod tests`（该文件当前没有测试模块）与 `context_file_candidates_are_shared_with_trust_trigger`，断言 `CONTEXT_FILE_CANDIDATES == kiana_config::trust::manager::PROJECT_INSTRUCTION_FILE_CANDIDATES`——必须放在 `src/` 内的单元测试，因为 `CONTEXT_FILE_CANDIDATES` 是私有项，`tests/` 下的集成测试看不到它。运行 `cargo nextest run -p kiana-config -E 'test(project_instruction_candidates_are_frozen)'` 与 `cargo nextest run -p kiana-resources -E 'test(context_file_candidates_are_shared_with_trust_trigger)'`。
- 通过判据：两条测试均绿；`grep -n '"AGENTS\.override\.md"' crates/kiana-resources/src` 无命中（字面量只允许出现在 `kiana-config`）；`cargo check -p kiana-resources` 通过（绑定写错会直接编译失败）。

**WP07-AC04 无资源的项目不读 `trust.json`**

- 场景：Given `agent/trust.json` 内容为 `{not-json`，cwd 为空目录（无 `.kiana` 资源、无指令文件），When `resolve_project_trusted`（`default_project_trust=Ask`、`has_ui=false`），Then 返回 `Ok(true)`，不返回 `TrustError`；Given cwd 只有 `.kiana/agents/x.md`，Then 返回 `Err`（证明触发后确实读 store）。
- 验证方式：`crates/kiana-config/tests/project_trust.rs` 新增 `no_resources_short_circuits_without_reading_trust_store`；运行 `cargo nextest run -p kiana-config -E 'test(no_resources_short_circuits_without_reading_trust_store)'`。
- 通过判据：第一段 `Ok(true)`；第二段 `Err(e)` 且 `e.message` 含 `Expected property name`（与 `regressions_gate_fixes.rs:180` 的 v8 解析文案一致）。

### B. 加载门禁

**WP07-AC05 `with_default_roots` 按信任过滤 Project root**

- 场景：Given `<cwd>/.kiana/agents/wp07_probe.md` 存在，When `AgentDefinitionLoader::with_default_roots(cwd, false)` 后 `load()`，Then 结果中不存在 `wp07_probe` 定义；When `with_default_roots(cwd, true)`，Then 存在；两种情况 User/Policy root 行为不变。
- 验证方式：`crates/kiana-session/src/agent_definition/mod.rs` 的 `mod tests`（`:1413` 起，`write_agent` helper 可复用）新增 `default_roots_include_project_agents_only_when_trusted`；运行 `cargo nextest run -p kiana-session -E 'test(default_roots_include_project_agents_only_when_trusted)'`。
- 通过判据：断言按名字过滤后的集合：untrusted 不含、trusted 含 `wp07_probe`；不得对全局 `~/.kiana/agents` 的总数做断言（开发机可能有真实定义）。

**WP07-AC06 子代理：未受信时项目定义不可见也不可运行**

- 场景：Given harness 的 cwd 写入 `.kiana/agents/echoer.md`，且注入 `project_trusted: Some(false)` 的 `SettingsManager`，When `session.spawn_named_subagent("echoer", ...)`，Then 返回 `Err`，消息含 `unknown subagent \`echoer\``；Given 同一 fixture 注入 `Some(true)`，Then 子代理成功运行并产生一次模型请求。
- 验证方式：`crates/kiana-session/tests/subagent_runner.rs`（参考 `:348-380` 的 `agent_session_spawn_named_subagent_runs_a_builtin_definition`）新增 `project_subagent_definition_requires_project_trust`；运行 `cargo nextest run -p kiana-session -E 'test(project_subagent_definition_requires_project_trust)'`。
- 通过判据：untrusted 分支 `Err` 且消息精确匹配 `unknown subagent \`echoer\`; available: ...` 前缀；trusted 分支 `Ok` 且 `harness.get_pending_response_count()` 递减一次（或 provider 侧收到一次请求）。

**WP07-AC07 未受信项目指令不加载，全局指令仍加载**

- 场景：Given `.kiana/SYSTEM.md`、全局 `SYSTEM.md`、全局 `<agent_dir>/AGENTS.md`、项目 `AGENTS.md` 同时存在，`SettingsManager` 以 `project_trusted: Some(false)` 创建，When 资源加载器 reload，Then 系统提示用全局 `SYSTEM.md`（既有断言），`agents_files` 只含全局 `<agent_dir>/AGENTS.md`，不含项目 `AGENTS.md`。
- 验证方式：翻转 `crates/kiana-resources/tests/resource_loader.rs:816-889` 的 `should_skip_project_resources_that_require_trust_when_project_is_not_trusted`：`:864` 的项目 `AGENTS.md` 断言从 `any` 改为 `!any`；`:859` 的全局 `<agent_dir>/AGENTS.md` `any` 断言已经存在，保持不变；同测试中 `SYSTEM.md` 的既有断言不动。运行 `cargo nextest run -p kiana-resources -E 'test(should_skip_project_resources_that_require_trust_when_project_is_not_trusted)'`。
- 通过判据：测试绿；断言同时覆盖「项目 AGENTS.md 不在」（翻转后的 `!any`）与「全局 AGENTS.md 在」（既有 `any`）；`SYSTEM.md` 既有断言不动。

**WP07-AC08 受信时 3 参入口与旧 2 参入口结果完全一致**

- 场景：Given 一个 fixture 同时包含 cwd 的 `AGENTS.override.md`、父目录 `AGENTS.md`、`<agent_dir>/AGENTS.md`，When 分别调用 `load_project_context_files_with_trust(cwd, agent_dir, true)` 与 `load_project_context_files(cwd, agent_dir)`，Then 返回的 `Vec<ContextFile>` 的路径顺序与内容逐项相等；When 第三参为 `false`，Then 只返回 `<agent_dir>/AGENTS.md` 一项。
- 验证方式：`crates/kiana-resources/tests/resource_loader.rs` 新增 `trusted_context_file_loading_matches_the_legacy_two_arg_entry`；运行 `cargo nextest run -p kiana-resources -E 'test(trusted_context_file_loading_matches_the_legacy_two_arg_entry)'`。
- 通过判据：受信两路结果 `assert_eq!`；未受信结果 length == 1 且路径等于 `agent_dir/AGENTS.md`；shadow 逻辑（符号链接遮蔽）不受影响（同测试保留一个 shadow 用例或另测）。

**WP07-AC09 既有门禁全部不回归**

- 场景：Given 本 WP 只新增 agents/指令两个门禁，When 跑既有信任相关测试，Then hooks、MCP、项目 settings、`SYSTEM.md`、扩展/技能/提示词/主题的行为不变。
- 验证方式：依次运行
  `cargo nextest run -p kiana-hooks -E 'test(untrusted_project_and_local_sources_are_not_loaded)'`、
  `cargo nextest run -p kiana-builtin-extensions -E 'test(merges_global_and_trusted_project_servers_and_validates_entries)'`、
  `cargo nextest run -p kiana-config -E 'test(should_skip_project_settings_when_project_is_not_trusted)'`、
  `cargo nextest run -p kiana-resources -E 'test(/should_skip_project_resources_that_require_trust|should_discover_system_md_from_cwd_kiana|should_discover_append_system_md|should_load_user_extensions_before_trust_and_reuse_them_after_trust_resolves|should_apply_project_built_in_extension_overrides_after_trust_resolves/)'`、
  `cargo nextest run -p kiana-coding-agent -E 'test(/trust_store_read_error_aborts_startup_instead_of_warning|trust_store_write_error_aborts_startup/)'`。
- 通过判据：五条命令 0 failed；`kiana-resources` 的筛选至少命中 5 个测试（nextest 过滤器不允许空匹配）且全绿；`kiana-coding-agent` 至少命中 2 个（坏 store 读、EACCES 写）且全绿。

### C. 判定与持久化

**WP07-AC10 七步判定顺序对 agents-only 项目同样成立**

- 场景：Given cwd 只有 `.kiana/agents/x.md`，When 依次设置 override、无资源、扩展事件、store、default、无 UI、UI 选择，Then 每一步的结果与既有七步测试一致（agents-only 不再走「无资源 ⇒ true」短路）。
- 验证方式：`crates/kiana-config/tests/project_trust.rs` 新增 `agents_only_project_follows_the_seven_step_order`，用 `project_agents_only` helper（写 `.kiana/agents/x.md`）重复 `trust_override_wins_over_everything`、`extension_event_outcome_is_applied`、`ask_without_ui_returns_false` 的关键断言；运行 `cargo nextest run -p kiana-config -E 'test(agents_only_project_follows_the_seven_step_order)'`。
- 通过判据：override `Some(true)`/`Some(false)` 分别返回对应值；无扩展时 default `Never` 返回 `false`；`has_ui=false` 返回 `false`；扩展 `remember:true` 后 `store.get` 为 `Some(true)`。

**WP07-AC11 store 决定优先于 default（agents-only）**

- 场景：Given agents-only 项目，store 写入 `Some(true)`，`default_project_trust=Never`，When resolve，Then `true`；store 写入 `Some(false)`，`default_project_trust=Always`，Then `false`。
- 验证方式：`crates/kiana-config/tests/project_trust.rs` 新增 `stored_decision_wins_over_defaults_for_agents_only_projects`；运行 `cargo nextest run -p kiana-config -E 'test(stored_decision_wins_over_defaults_for_agents_only_projects)'`。
- 通过判据：两次断言与「store 优先」一致；同测试断言 `store.get(&cwd)` 分别等于 `Some(true)`/`Some(false)`。

**WP07-AC12 父目录继承与 `Trust parent folder` 写父删子**

- 场景：**子目录自身必须带触发项才能测到 store 路径**——`has_trust_requiring_project_resources` 对 `<cwd>/.kiana/*` 只看 cwd 一层（`manager.rs:442-486`），空子目录会走「无资源 ⇒ `Ok(true)`」短路，测不出继承。fixture：`TempDir` 父目录有 `AGENTS.md`（AC02 的祖先指令触发）、子目录为空且无自己的 `.kiana` 资源。第一段：父目录在 store 中写入 `Some(false)`，When `store.get_entry(child)` 与 `resolve_project_trusted(child, ...)`（`default_project_trust=Always`、`has_ui=false`），Then `entry.path == normalize_cwd(parent)`、`entry.decision == Some(false)`，且 resolve 返回 `false`（短路会返回 `true`、default `Always` 也会返回 `true`，故该断言只能由「读 store 并继承父目录决定」解释）；第二段：在子目录选择 `Trust parent folder (<parent>)`（`get_project_trust_options`，`manager.rs:227`）并经 `save_project_trust_prompt_result` 落盘，Then 落盘文件含父目录键、不含 child 键，且 `store.get_entry(child)` 返回 `path == normalize_cwd(parent)`、`decision == Some(true)`（注意 `store.get(child)` 会继承父目录返回 `Some(true)`，不能断言为 `None`）；第三段：子目录显式写入 `Some(false)` 且父目录 `Some(true)`，Then resolve 返回 `false`（最近决定胜出）。
- 验证方式：`crates/kiana-config/tests/project_trust.rs` 新增 `inherits_parent_decision_and_trust_parent_writes_parent_removing_child`；store 级祖先继承已有 `crates/kiana-config/tests/trust_manager.rs:44`、`Trust parent folder` 选项更新已有 `:284`，新测试只补 resolve 级别与端到端写盘（`save_project_trust_prompt_result` 在 `project_trust.rs:220`）。运行 `cargo nextest run -p kiana-config -E 'test(inherits_parent_decision_and_trust_parent_writes_parent_removing_child)'`。
- 通过判据：三段全绿；父目录标签用 `kiana_config::trust::manager::get_project_trust_parent_path(&cwd).unwrap()`（`manager.rs:205`）拼出并逐字匹配；写盘后 `fs::read_to_string(store.trust_path())` 不含 `normalize_cwd(child)` 键（写父删子）。

**WP07-AC13 会话级选项不落盘，`trust.json` 字节格式不变**

- 场景：Given 全新的 `TempDir`、`trust.json` 不存在、项目只有 `.kiana/agents/x.md`，When UI 选择 `Trust (this session only)` 或 `Do not trust (this session only)`，Then resolve 返回后 `trust.json` 不存在且 `store.get(&cwd).unwrap() == None`；Given 另一个全新的同形项目选择 `Trust`，Then `trust.json` 字节等于 `{\n  "<normalize_cwd(cwd)>": true\n}\n`；既有黄金 fixture 测试不变。
- 验证方式：**必须新建测试，不能扩展 `ui_selection_saves_updates`（`:243`）**：该测试先选 `Trust` 已创建 `trust.json`，后续 `store.set(None)` 只删键不删文件，追加 `!trust_path.exists()` 必然失败。在 `crates/kiana-config/tests/project_trust.rs` 新增 `session_only_selection_leaves_no_trust_file`（每个分支各自 `TempDir` + 自己的 `ProjectTrustStore`）与 `trust_file_bytes_stay_stable_after_persisted_trust`（用生产 `store.set` 写盘后逐字节比较）；`ui_selection_saves_updates` 与 `crates/kiana-config/tests/trust_manager.rs:151` 的 `renders_trust_json_matching_ts_golden_fixtures` 不改。运行 `cargo nextest run -p kiana-config -E 'test(/session_only_selection_leaves_no_trust_file|trust_file_bytes_stay_stable|ui_selection_saves_updates|renders_trust_json/)'`。
- 通过判据：四条测试全绿；`tests/fixtures/trust/` 下文件无 diff（`git status --porcelain crates/kiana-config/tests/fixtures/trust` 为空）。

**WP07-AC14 扩展 `project_trust` 事件与 remember 写回不受新触发项影响**

- 场景：Given agents-only 项目 + `RecordingEmitter` 返回 `{trusted:"yes", remember:true}`，When resolve，Then 返回 `true` 且 `store.get(cwd) == Some(true)`；Given 返回 `{trusted:"no", remember:false}`，Then 返回 `false` 且 store 不变；Given 扩展报错，Then `on_extension_error` 收到 `Extension "<path>" project_trust error: <msg>` 且流程继续。
- 验证方式：`crates/kiana-config/tests/project_trust.rs` 新增 `extension_event_applies_and_remembers_for_agents_only_projects`（复用 `StaticEmitter`，参考 `:116` 的 `extension_event_outcome_is_applied`）；运行 `cargo nextest run -p kiana-config -E 'test(extension_event_applies_and_remembers_for_agents_only_projects)'`。
- 通过判据：三段断言全绿；错误回调文案逐字等于既有格式。

### D. headless 行为

**WP07-AC15 默认 headless：一行 warning、stdout 干净、项目指令不进请求**

- 场景：Given 项目根有 `AGENTS.md`（内容含唯一标记 `WP07_UNTRUSTED_MARKER`）、无 `trust.json`，When `kiana --print --model e2e/e2e-model "hello"`，Then 退出码 0，stderr 恰好包含一行 `format_untrusted_project_warning()`，stdout 不含该 warning，发给模型的请求体不含 `WP07_UNTRUSTED_MARKER`。
- 验证方式：`crates/kiana-coding-agent/tests/product_e2e.rs` 新增 `untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode`，复用 `Workspace`/`MockProvider`/`session_args`；另在 `cli/project_trust.rs` 单测 `formats_untrusted_project_warning_verbatim` 锁定逐字文案。函数必须是 `pub fn format_untrusted_project_warning() -> String`，集成测试经 `kiana_coding_agent::cli::project_trust::format_untrusted_project_warning` 引用（`lib.rs` 已 `pub mod cli;`，`cli/mod.rs` 已 `pub mod project_trust;`）。文案固定为 `Warning: This project is not trusted. Project resources (including .kiana settings, agents, hooks, MCP servers, and instruction files) are ignored. Use --approve to trust it for this run, or /trust in interactive mode to save a decision.`（`.kiana` 用 `CONFIG_DIR_NAME` 插值，单行、无 ANSI）。运行 `cargo nextest run -p kiana-coding-agent -E 'test(/untrusted_project_warns_once_and_skips|formats_untrusted_project_warning_verbatim/)'`。
- 通过判据：`result.code == 0`；`result.stderr.matches(format_untrusted_project_warning()).count() == 1`（且 `stderr` 行尾为 `\n`）；`!body.to_string().contains("WP07_UNTRUSTED_MARKER")`（`body` 是 `serde_json::Value`，不能直接调 `contains`）；`result.stdout` 不含 `Warning:`；文案单测逐字相等。

**WP07-AC16 `--approve`：加载项目指令且不告警**

- 场景：Given 同 AC15 的项目，When `kiana --print --approve --model e2e/e2e-model "hello"`，Then 退出码 0，请求体包含 `WP07_UNTRUSTED_MARKER`，stderr 不含该 warning。
- 验证方式：同文件 `approve_flag_loads_project_instructions_without_warning`；运行 `cargo nextest run -p kiana-coding-agent -E 'test(approve_flag_loads_project_instructions_without_warning)'`。
- 通过判据：`code == 0`；`body.to_string().contains("WP07_UNTRUSTED_MARKER")`；`!result.stderr.contains("This project is not trusted")`。

**WP07-AC17 `--no-approve` 优先于 `trust.json` 的 true**

- 场景：Given `agent/trust.json` 经生产 store 写入 `{ "<normalize_cwd(项目路径)>": true }`，项目有 `AGENTS.md`，When `kiana --print --no-approve ...`，Then 请求体不含标记，stderr 有 warning；When 去掉 `--no-approve`，Then 请求体含标记且无 warning（证明 store 本身有效）。
- 验证方式：`crates/kiana-coding-agent/tests/product_e2e.rs` 新增 `no_approve_overrides_stored_trust_true`；写 `trust.json` **必须走生产写入路径** `kiana_config::trust::manager::ProjectTrustStore::new(agent_dir).set(project_path, Some(true))`（`set` 内部 `normalize_cwd` 键并对齐字节格式），先断言 `store.get(project_path) == Some(true)` 再启动子进程；禁止用 `serde_json` 拼 JSON。运行 `cargo nextest run -p kiana-coding-agent -E 'test(no_approve_overrides_stored_trust_true)'`。
- 通过判据：两段对照全绿；第一段 `!body.to_string().contains("WP07_UNTRUSTED_MARKER")` 且 stderr 命中 warning；第二段 `body.to_string().contains("WP07_UNTRUSTED_MARKER")` 且 stderr 无 warning。

**WP07-AC18 `--help`/`--list-models` 不打印 warning**

- 场景：Given 未受信且含 `AGENTS.md` 的项目，When `kiana --help` 或 `kiana --list-models`，Then 退出码 0，stdout 是既有帮助/模型列表文本，stderr 不含 `This project is not trusted`。
- 验证方式：`crates/kiana-coding-agent/tests/product_e2e.rs` 新增 `help_and_list_models_never_print_the_untrusted_warning`（两条 `workspace.run`）；另在 `crates/kiana-coding-agent/src/cli/project_trust.rs` 的单测 `should_warn_untrusted_project_follows_the_decision_table` 里覆盖纯函数决策表。函数签名：`should_warn_untrusted_project(is_initial_runtime: bool, mode: AppMode, help: bool, list_models: bool, has_resources: bool, project_trusted: bool) -> bool`。表驱动用例（顺序固定）：
  1. `(true, Print, false, false, true, false)` → `true`；
  2. `(true, Json, false, false, true, false)` → `true`；
  3. `(true, Rpc, false, false, true, false)` → `true`；
  4. `(true, Print, true, false, true, false)` → `false`（`--help`）；
  5. `(true, Print, false, true, true, false)` → `false`（`--list-models`）；
  6. `(true, Interactive, false, false, true, false)` → `false`（交互模式有自己的 banner）；
  7. `(false, Print, false, false, true, false)` → `false`（会话替换，非首次运行）；
  8. `(true, Print, false, false, false, false)` → `false`（无需要信任的资源）；
  9. `(true, Print, false, false, true, true)` → `false`（已受信）。

  运行 `cargo nextest run -p kiana-coding-agent -E 'test(/help_and_list_models_never_print|should_warn_untrusted_project_follows_the_decision_table/)'`。
- 通过判据：e2e 两条 `code == 0` 且 stderr 无该字串；决策表 9 个分支全部返回预期值（表驱动 `for` 循环，断言失败信息带 case 序号）。

### E. 失败与并发

**WP07-AC19 agents-only 项目 + 损坏 `trust.json`：启动中止**

- 场景：Given `agent/trust.json` 为 `{not-json`，项目只有 `.kiana/agents/probe.md`（没有 extensions/settings），When `kiana --help`，Then 退出码 1、stdout 为空、stderr 以 `Error: Failed to read trust store ` 开头且含 `Expected property name`，不含 `Warning:`。
- 验证方式：`crates/kiana-coding-agent/tests/regressions_gate_fixes.rs` 新增 `agents_only_project_reads_trust_store_and_aborts_on_corrupt_file`（照抄 `:160-188` 的 `trust_store_read_error_aborts_startup_instead_of_warning`，把 extensions 换成 `.kiana/agents/probe.md`）；运行 `cargo nextest run -p kiana-coding-agent -E 'test(agents_only_project_reads_trust_store_and_aborts_on_corrupt_file)'`。
- 通过判据：`code == 1`；`stdout.is_empty()`；stderr 前缀与关键字如上；无 `Warning:`。

**WP07-AC20 信任锁被占用：get/set 报固定文案**

- 场景：Given 先创建目录 `<trust.json>.lock`（刚创建、未过期），When `store.get(cwd)` 或 `store.set(cwd, Some(true))`，Then 返回 `Err`，`message` 含 `Lock file is already being held`。
- 验证方式：`crates/kiana-config/tests/trust_manager.rs` 新增 `reports_lock_contention_for_reads_and_writes`；`lock_path = format!("{}.lock", store.trust_path())`，`std::fs::create_dir_all` 后立即调用。运行 `cargo nextest run -p kiana-config -E 'test(reports_lock_contention_for_reads_and_writes)'`。
- 通过判据：两个调用都 `Err` 且文案命中；测试结束删除锁目录（`TempDir` 清理前显式 `remove_dir_all` 可选）；不得断言耗时（避免 CI 抖动）。

**WP07-AC21 UI 选择后在写盘阶段失败：resolve 返回 `Err`，不静默受信**

- 场景：Given 项目有需要信任的资源、`trust.json` 不存在，When UI 在 `select` 回调里创建 `<trust.json>.lock` 并返回 `"Trust"`，Then `resolve_project_trusted` 返回 `Err`（而不是 `Ok(true)`），且 `store.get(&cwd).unwrap()` 为 `None`。
- 验证方式：`crates/kiana-config/tests/project_trust.rs` 新增 `ui_selection_propagates_trust_store_write_failure`，定义 `LockOnSelectUi { lock_path, selected }` 实现 `ProjectTrustUi`（在 `select` 内 `create_dir_all(&self.lock_path)`）；运行 `cargo nextest run -p kiana-config -E 'test(ui_selection_propagates_trust_store_write_failure)'`。
- 通过判据：`Err(e)` 且 `e.message` 含 `Lock file is already being held`；`store.get`（在删除锁目录后调用）为 `None`，证明没有写盘。

**WP07-AC22 损坏 `trust.json` + `--approve`：不读 store，启动成功**

- 场景：Given `agent/trust.json` 为 `{not-json`，项目有 `AGENTS.md`，When `kiana --help --approve`，Then 退出码 0，stderr 不含 `Failed to read trust store`，stdout 含 `Usage:`；说明 override 在七步第 1 步短路，显式用户决定优先于坏文件。
- 验证方式：`crates/kiana-coding-agent/tests/regressions_gate_fixes.rs` 新增 `approve_flag_skips_corrupt_trust_store`，复用既有 `create_workspace`（`:33`）与 `prepare_cli`/`run_cli`（`run_cli` 在 `:96`），调用 `run_cli(&["--help", "--approve"], &root, None, "approve-corrupt-store")`；**不要加 `--print`**：`--help` 与 `--print` 同用时帮助会走 stderr，见 `docs/guide/headless.md:331`。运行 `cargo nextest run -p kiana-coding-agent -E 'test(approve_flag_skips_corrupt_trust_store)'`。
- 通过判据：`code == 0`；`!result.stderr_text().contains("Failed to read trust store")`；`result.stdout_text().contains("Usage:")`（`prepare_cli` 已设 `FORCE_COLOR=0`，无 ANSI）。

### F. 兼容与收尾

**WP07-AC23 选择器标签、顺序与提示文案保持逐字不变**

- 场景：Given 任意可交互项目，When 打开信任选择器，Then 标签序列为 `Trust`、`Trust parent folder (<parent>)`、`Trust (this session only)`、`Do not trust`、`Do not trust (this session only)`；`format_project_trust_prompt` 与 fixture 逐字相等。
- 验证方式：`ui_selection_saves_updates`（`:243`）与 `formats_the_project_trust_prompt_verbatim`（`:321`）保持通过；`cargo nextest run -p kiana-config -E 'test(/ui_selection_saves_updates|formats_the_project_trust_prompt_verbatim/)'`。
- 通过判据：两个测试 0 diff 通过；`crates/kiana-config/tests/fixtures/trust/prompt.json` 无改动。

**WP07-AC24 reload 自动信任候选：有项目资源时为 `None`**

- 场景：Given `project_trust_override=None`，When `auto_trust_candidate(None, cwd)` 对空目录求值，Then `Some(cwd)`；When cwd 只有 `.kiana/agents/x.md` 或只有 `AGENTS.md`，Then `None`；When override `Some(false)`，Then `None`。
- 验证方式：把 `crates/kiana-coding-agent/src/app.rs:575-577` 的表达式提成 `crates/kiana-coding-agent/src/cli/project_trust.rs` 的 `pub fn auto_trust_candidate(project_trust_override: Option<bool>, cwd: &str) -> Option<String>`，app 改为调用；在 `cli/project_trust.rs` 的单测新增 `auto_trust_candidate_requires_no_trust_requiring_resources`。运行 `cargo nextest run -p kiana-coding-agent -E 'test(auto_trust_candidate_requires_no_trust_requiring_resources)'`。
- 通过判据：四段断言全绿；`grep -c 'auto_trust_candidate' crates/kiana-coding-agent/src/app.rs` 输出 `1`（仅调用点），`grep -c '!has_trust_requiring_project_resources(&session_cwd)' crates/kiana-coding-agent/src/app.rs` 输出 `0`（旧内联表达式已消失），两条均可脚本判定。

**WP07-AC25 交互模式的信任提示不重复、文案不变**

- 场景：Given 未受信且有资源的项目，When 以 Interactive 模式启动并选择 `Do not trust (this session only)`，Then TUI 内显示既有 banner（`This project is not trusted. Project .kiana resources and packages are ignored. Use /trust ...`），stderr 不再额外打印 headless warning。
- 验证方式：把 `crates/kiana-interactive/src/interactive_mode/render.rs:493-521` 的文案提成 `pub(crate) fn format_untrusted_project_banner() -> String`，在 `render.rs` 新增 `#[cfg(test)] mod tests`（该文件当前没有测试模块）的 `formats_untrusted_project_banner_verbatim`，逐字断言（`.kiana` 处用 `CONFIG_DIR_NAME` 插值后比较）；`should_warn_untrusted_project` 的决策表（AC18）覆盖 `AppMode::Interactive => false`。真机截图降级为可选人工证据，不作为通过判据。
- 通过判据：`cargo nextest run -p kiana-interactive -E 'test(formats_untrusted_project_banner_verbatim)'` 绿；AC18 决策表 Interactive 分支为 `false`。

### G. 崩溃恢复

**WP07-AC26 kill -9 遗留的过期锁目录可被接管**

- 场景：Given `<trust.json>.lock` 目录已存在且 mtime 被设为 `UNIX_EPOCH`（模拟进程持锁时被 `kill -9`、心跳停止超过 `sync_default().stale_ms = 10_000`，`lock.rs:186`/`:754` 的 `is_lock_stale` 按锁目录 mtime 严格小于判定），When `store.set(cwd, Some(true))`，Then 调用成功（内部删除锁目录后重试一次，`lock.rs:960-1012`），锁目录被清理；随后 `store.get(cwd) == Some(true)`。
- 验证方式：`crates/kiana-config/tests/trust_manager.rs` 新增 `takes_over_stale_lock_left_by_killed_process`，`#[cfg(unix)]`；沿用 `crates/kiana-config/tests/auth_lock.rs:352-366` 的写法：`std::fs::File::open(&lock_dir)` + `set_times(std::fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))`，不要引入可注入时钟，也不要 `sleep`。运行 `cargo nextest run -p kiana-config -E 'test(takes_over_stale_lock_left_by_killed_process)'`。
- 通过判据：`set` 返回 `Ok(())`；`!Path::new(&lock_dir).exists()`；`store.get(cwd).unwrap() == Some(true)`；不断言耗时（避免 CI 抖动）。未过期锁仍报错由 AC20 覆盖。

**WP07-AC27 0 字节 / 截断的 `trust.json`：fail-closed，删除后可恢复**

- 场景：Given `agent/trust.json` 为 0 字节（崩溃截断的典型形态），项目只有 `.kiana/agents/probe.md`，When `kiana --help`，Then 退出码 1、stdout 为空、stderr 以 `Error: Failed to read trust store ` 开头且含 `Unexpected end of JSON input`（`kiana-json` 的 V8 语义，见 `crates/kiana-json/src/js_parse.rs:235`），不含 `Warning:`；When 删除 `trust.json` 后重跑 `kiana --help`，Then 退出码 0 且 stdout 含 `Usage:`（不残留坏文件即恢复）。
- 验证方式：`crates/kiana-coding-agent/tests/regressions_gate_fixes.rs` 新增 `zero_byte_trust_store_aborts_and_recovers_after_delete`，照 `:160-188` 的 `trust_store_read_error_aborts_startup_instead_of_warning`：先 `fs::write(agent/trust.json, "")` 跑 `run_cli(&["--help"], &root, None, "zero-byte-trust")`，再 `fs::remove_file` 后以不同 `name` 第二次运行（`run_cli` 的输出文件名不能复用）。运行 `cargo nextest run -p kiana-coding-agent -E 'test(zero_byte_trust_store_aborts_and_recovers_after_delete)'`。
- 通过判据：第一次 `code == 1`、`stdout.is_empty()`、stderr 前缀与关键字如上、无 `Warning:`；第二次 `code == 0`、stdout 含 `Usage:`；两次都不修改 `trust.json` 本身（删除由测试显式执行，不依赖启动路径自愈）。

### 完成定义（DoD）

1. WP07-AC01 ~ WP07-AC27 全部通过；每条 AC 的 nextest 命令在 PR 描述中列出执行结果。
2. 以下 crate 的测试零失败：`kiana-config`、`kiana-resources`、`kiana-session`、`kiana-coding-agent`、`kiana-interactive`、`kiana-builtin-extensions`、`kiana-hooks`（`cargo nextest run -p <crate>`；全量前先 `cargo build -p kiana-env`）。
3. `cargo clippy -p kiana-config -p kiana-resources -p kiana-session -p kiana-coding-agent -p kiana-interactive` 无新增 warning（与改动前基线逐条对比）；`cargo fmt --check` 对改动 crate 全部通过（禁止用 `cargo fmt` 改文件）。
4. 文档更新：`docs/guide/settings.md:439-466`（触发项补 `.kiana/agents` 与 `AGENTS*/CLAUDE*`，效果表补「项目 agents/指令被忽略」）、`docs/guide/subagents.md:38,97-98,371`（`:38` 的代码样例改 2 参签名；`:97-98`、`:371` 改为「项目 agents 受信任门禁」）、`docs/guide/headless.md`（在 `:326` 的「限制与排查」新增「项目信任」小节：默认 Ask + 无 UI ⇒ 未受信、warning 文案、`--approve`/`--no-approve`、退出码仍为 0）、`docs/guide/cli.md:186-187`（`--approve` 覆盖范围）、`docs/guide/troubleshooting.md:313,444-449`（agents/指令被忽略、`trust.json.lock` 占用提示）。`docs/guide/memory.md:346` 复核后保持原文。`ARCHITECTURE.md` 无需改（不新增 crate/模块）；若 codex 新建文件，必须同步 §5 模块树。`docs/history/porting/*` 属历史记录（ADR-016），不改。
5. `Cargo.toml` 与 `ARCHITECTURE.md` 附录 A 无 diff；`trust.json` fixture 无 diff；未提交任何 `*.snap.new`。
6. 未修改 `/home/ctyun/code/kiana/reference_project/` 下任何文件；TS 溯源注释只增不减（ADR-016 允许但不要求）。

## 任务切片

### S1 触发范围（1.5 d）

- 目标：让「只含项目 agents」或「只含项目/祖先指令」的仓库进入信任判定，同时保持无资源短路不读 store。
- 抄写来源：`codex/codex-rs/config/src/loader/mod.rs:1137-1174`（最近祖先决定 + 显式/未决区分）、`qwen-code/packages/cli/src/config/trust-precedence.ts:75-103`（最深规则胜出）、`gemini-cli/packages/core/src/utils/trust.ts:157-197`（最长匹配祖先）。
- Kiana 改动落点：`crates/kiana-config/src/trust/manager.rs:109-118`（数组 8→9，追加 `"agents"`）、新增 `pub const PROJECT_INSTRUCTION_FILE_CANDIDATES: [&str; 5]` 与祖先链 `is_file()` 检查（并入 `:442-486` 的循环，复用 `join_path`/`dirname`）；`crates/kiana-config/src/trust/project_trust.rs:1-56` 文档补「第 2 步不读 store」与重试次数 10；`crates/kiana-config/tests/trust_manager.rs:116` 扩测。
- 对应 AC：WP07-AC01、AC02、AC03（config 侧）、AC04。
- 前置切片：无。

### S2 `.kiana/agents` 门禁（1 d）

- 目标：未受信项目不加载、不可调用项目 agents 定义。
- 抄写来源：`codex/codex-rs/core/src/agents_md.rs:67`（未受信跳过项目文件）、`ClaudeCode/src/utils/config.ts:705-743`（目录级决定的应用点）。
- Kiana 改动落点：`crates/kiana-session/src/agent_definition/mod.rs:469-486` 改为 `with_default_roots(cwd, project_trusted: bool)`（false 时不加 Project root，D7）；`crates/kiana-session/src/agent_session/subagent.rs:218` 传 `self.settings_manager().is_project_trusted()`（accessor 在 `agent_session/accessors.rs:26`）；同步 `agent_definition/mod.rs` 单测与 `tests/subagent_runner.rs`。
- 对应 AC：WP07-AC05、AC06。
- 前置切片：S1（触发范围决定 agents-only 仓库是否走到判定）。

### S3 指令门禁（1.5 d）

- 目标：未受信时不加载项目及祖先目录的指令文件，全局 `<agent_dir>` 候选文件（第一个命中）仍加载。
- 抄写来源：`codex/codex-rs/core/src/agents_md.rs:67`；`codex/codex-rs/config/src/loader/mod.rs:1156-1174`（被禁用项目的诊断措辞，仅参考）。
- Kiana 改动落点：`crates/kiana-resources/src/loader/context_files.rs:43-49` 改为绑定 kiana-config 常量；`:155-207` 新增 `load_project_context_files_with_trust`，2 参入口委托 `true`（D8）；`crates/kiana-resources/src/loader/mod.rs:1275-1288` 传 `self.settings_manager.is_project_trusted()`；翻转 `tests/resource_loader.rs:816-889` 的项目 AGENTS.md 断言；`context_files.rs` 新增 `mod tests` 做跨 crate 常量绑定断言（AC03）。
- 对应 AC：WP07-AC07、AC08；AC03（resources 侧）。
- 前置切片：S1。

### S4 headless warning（1.5 d）

- 目标：Print/Json/Rpc 未受信时输出固定一行 stderr warning；help/list-models 与 Interactive 不输出；`--approve`/`--no-approve` 行为不变。
- 抄写来源：`codex/codex-rs/exec/src/lib.rs:686-698` 与 `codex/codex-rs/exec/src/approval_warning.rs:6-29`（stderr 单条 warning 的结构与「只在无 UI 时打一次」）、`codex/codex-rs/exec/src/cli.rs:60-63`（flag 帮助语）、`ClaudeCode/src/components/TrustDialog/TrustDialog.tsx:207-209`（文案语气，不照抄英文）。
- Kiana 改动落点：`crates/kiana-coding-agent/src/cli/project_trust.rs` 新增 `format_untrusted_project_warning()`、`should_warn_untrusted_project(is_initial_runtime, mode, help, list_models, has_resources, project_trusted)`、`warn_untrusted_project(&Output)`；`crates/kiana-coding-agent/src/app.rs` 在 `services` 成功且 `project_trust_error` 检查之后调用（用 `settings_manager.is_project_trusted()` 的最终值）；`tests/product_e2e.rs` 新增 AC15-AC17/AC18 的 e2e。
- 对应 AC：WP07-AC15、AC16、AC17、AC18。
- 前置切片：S1（触发范围决定「有无资源」）；S2/S3 决定 e2e 中被忽略的内容。

### S5 失败与并发负例（1 d）

- 目标：坏 store、锁占用、UI 选择写盘失败、崩溃遗留的过期锁与 0 字节 store 都有可判定行为，不静默降级。
- 抄写来源：`gemini-cli/packages/core/src/utils/trust.ts:47-83`（非法信任文件是致命错误）、`codex/codex-rs/config/src/loader/mod.rs:1115-1154`（未决定 vs 显式不受信）、既有 `tests/regressions_gate_fixes.rs:160-230` 与 `crates/kiana-config/tests/auth_lock.rs:352-366`（过期锁接管的写法）。
- Kiana 改动落点：`crates/kiana-config/tests/trust_manager.rs` 锁冲突测试（AC20）与过期锁接管测试（AC26，`FileTimes` 把锁目录 mtime 设成 `UNIX_EPOCH`）；`crates/kiana-config/tests/project_trust.rs` 的 `LockOnSelectUi`（AC21）；`crates/kiana-coding-agent/tests/regressions_gate_fixes.rs` 的 agents-only + 坏 store（AC19）、坏 store + `--approve`（AC22）、0 字节 store + 删除后恢复（AC27）。
- 对应 AC：WP07-AC19、AC20、AC21、AC22、AC26、AC27。
- 前置切片：S1（AC19 需要 agents 触发）、S2（AC19 的 fixture 用 `.kiana/agents` 证明门禁）。

### S6 判定与持久化回归补测（1 d）

- 目标：把七步判定在 agents-only/指令场景下补齐负例与兼容例，锁死 `trust.json` 字节与父目录继承。
- 抄写来源：`ClaudeCode/src/utils/config.ts:705-761`（祖先遍历、会话级信任）、`qwen-code/packages/cli/src/config/trustedFolders.ts:35-64` 与 `trust-precedence.ts:75-103`（三态与最深规则）、`ClaudeCode/src/components/TrustDialog/TrustDialog.tsx:174-179`（会话级 vs 持久化）。
- Kiana 改动落点：`crates/kiana-config/tests/project_trust.rs` 新增 AC10-AC14 测试与 helper（`project_agents_only`、`LockOnSelectUi` 之外不引入生产代码）；`trust_manager.rs` 只加测试；不碰 `tests/fixtures/trust/`。
- 对应 AC：WP07-AC10、AC11、AC12、AC13、AC14、AC23。
- 前置切片：S1。

### S7 app 清理、自动信任候选与交互回归（1 d）

- 目标：去掉死代码分支，自动信任候选可单测，交互 banner 不重复。
- 抄写来源：`codex/codex-rs/config/src/loader/mod.rs:1137-1154`（先缓存/短路再读定的结构）、`ClaudeCode/src/utils/config.ts:752-761`（路径判定聚合）。
- Kiana 改动落点：`crates/kiana-coding-agent/src/app.rs:575-577` 提取 `auto_trust_candidate` 到 `cli/project_trust.rs`；`:2090-2103` 的 else 分支改为 `true` 并写注释（else 只在 `!has_trust_requiring_resources` 时到达，见现状 7，行为等价）；`:2250-2256` 之间（`services` 成功之后、阶段 4 汇总诊断 `:2256-2258` 之前）挂 warning；`crates/kiana-interactive/src/interactive_mode/render.rs:493-521` 提取 `format_untrusted_project_banner()` + `mod tests`。
- 对应 AC：WP07-AC24、AC25（AC15-AC18 的接线回归在 S4 已覆盖）。
- 前置切片：S4（warning 调用点与决策函数）。

### S8 文档与全量验收（1 d）

- 目标：文档与实现一致，全量门禁通过。
- 抄写来源：自写（文档任务，无代码可抄）；措辞参考 codex `exec/src/lib.rs:696` 的「明确说明被忽略的项目配置与如何解除」。
- Kiana 改动落点：`docs/guide/settings.md:439-466`、`docs/guide/subagents.md:38,97-98,371`、`docs/guide/headless.md`（`:326` 附近新增小节）、`docs/guide/cli.md:186-187`、`docs/guide/troubleshooting.md:313,444-449`；`docs/guide/memory.md:346` 复核；按 DoD 跑 7 个 crate 测试、clippy、fmt check。
- 对应 AC：WP07-AC09（回归）、DoD 全部。
- 前置切片：S1-S7。

## 依赖与开放问题

| WP | 依赖性质 | 说明 |
|---|---|---|
| WP01 | 软前置 | 配置单一真源。本 WP 依赖 `SettingsManager::is_project_trusted`/`set_project_trusted` 与 project 层跳过语义（`settings/mod.rs:882,942,1048,1244,1655`）；若 WP01 改动这些 API 或构造函数，需 rebase 并按 D5 重新确认「唯一出口」。 |
| WP03 | 软前置 | 配置诊断与热加载。warning 走 `Output::write_line_stderr`（`cli/setup.rs:204`），诊断排序在 `app.rs:2256-2258`；若 WP03 改动诊断汇总顺序或 Output，S4 的插入点与 DoD 的 e2e 断言需同步。 |
| WP10 | 下游消费 | 项目指令。本 WP 先在 kiana-config 定 `PROJECT_INSTRUCTION_FILE_CANDIDATES` 与祖先链触发；WP10 若引入 git 根/`$HOME` 边界或新增候选文件，必须同步改触发判断（开放问题 1）。 |
| WP12 | 下游消费 | 多代理。`with_default_roots(cwd, project_trusted)` 的签名变更会传导到所有子代理定义加载入口；WP12 新增加载器时必须传信任值，不得回退到 `with_default_roots` 旧行为。 |
| WP17 | 下游消费 | MCP 治理。复用同一信任判定与 `has_trust_requiring_project_resources`；不得在 MCP 侧重复实现触发/持久化。 |
| WP13 | 协调 | 若并行修改 `tests/product_e2e.rs` 或 `tests/regressions_gate_fixes.rs`，按 S4/S5 的文件块划分避免冲突（e2e 测试各自独立 `#[test]`，helper 只在必要时新增）。 |

1. **`$HOME/AGENTS.md` 及祖先目录指令是否算「项目指令」？** 现状加载器会从 cwd 一路读到根（`context_files.rs:155-207`），因此默认按全祖先链处理，包含 `$HOME/AGENTS.md`；这意味着用户在 home 放的全局指令在未受信项目里会被忽略。反过来，因为本 WP 的触发判断共用同一祖先链且不设 `$HOME` 边界（D3、明确不做第 7 条），只要 `$HOME/AGENTS.md` 存在，`$HOME` 下的**所有**仓库都会变成「需要信任」，未受信时连全局 `<agent_dir>/AGENTS.md` 之外的项目指令一并忽略，headless 也会因触发行而多一行 warning。这是当前实现的已知副作用；若判定不妥，由 WP10 引入「到 `$HOME` 为止」的边界，并同步修改本 WP 的触发判断与 AC02。
2. **未受信 headless 是否应非零退出？** 默认否：exit 0 + 一行 warning，保持 `--print`/`--help` 既有契约；若 CI 需要「未受信即失败」，后续加显式开关（如 `--require-trust`），不在本 WP 引入。
3. **`defaultProjectTrust=Never` 时每次 headless 都告警是否噪音？** 默认是（资源确实被忽略，且文案只有一行）；若用户抱怨，后续在 CLI 层加 `--quiet` 统一抑制 warning，不在本 WP。
4. **`trust.json` 是否改为原子写（temp + rename）？** 默认否：当前 semantics 与 TS 一致，目录锁已提供并发保护；崩溃留下半文件的行为保持现状，若要改必须走版本化迁移与回滚方案。
5. **是否移植 Claude Code 的「home 目录 session-only 信任」？** 默认否：Kiana 没有对应的 home 级 TUI 概念，且会扩大未受信判定面；需要时单独立项。
6. **`.kiana/agents` 空目录是否算触发？** 默认算（与其它资源条目统一用 `Path::exists()`，D3/AC01）；若认为误报，可改为「目录非空」但必须同步 AC01 与 `docs/guide/settings.md` 的效果表。
7. **`kiana install` / package_manager_cli 在含指令或 agents 的项目上现在会触发信任提示，是否接受？** 默认接受（fail-closed，复用现有文案 `Project is not trusted. Use --approve to modify local resource config.`，`crates/kiana-coding-agent/src/package_manager_cli.rs:2144`）；若提示过于频繁，由 WP17/包管理专项决定是否对只读命令豁免。
