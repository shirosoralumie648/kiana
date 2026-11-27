# WP04 统一权限规则解析

> 目标仓库：`/home/ctyun/code/kiana`（Rust workspace，MIT，分支 `integration-hardening`）。
> 读者：codex。按本文件的「可抄来源」直接取参考实现，按「改造要点」落到 Kiana；验收以「验收条件」为准。
> 本工作包只做权限规则的解析、匹配、诊断与三个边界键，不重写审批 UI，也不改 `evaluate` 之外的安全策略。

## 目标与范围（含明确不做的内容）

把目前分散在 settings、CLI、skills、TUI 面板里的四套规则解析合并为一个解析器，补齐 Claude 风格括号规则、命令规则、路径 glob、域名规则，并保证「写错的规则一定可见且不会被静默忽略」。

1. **单一解析入口**：新增 `crates/kiana-permissions/src/rule_parse.rs`，统一处理 `Tool` / `Tool(content)` 括号语法、转义、工具别名、`Bash(cmd:*)` / `Bash(cmd *)` / `Bash(cmd)` 三种命令形态，以及 CLI 旧前缀（`tool:` / `command:` / `path:`）。settings 的 `permissions.allow/deny/ask` 字符串、`permissions.rules` 对象、CLI flag、skills `allowedTools`、TUI 添加/展示全部走它。
2. **路径 glob**：新增 `PermissionRule::PathGlob`，用 `ignore 0.4.33` 的 gitignore 语义匹配；支持 `Read(./src/**)`、`Edit(src/**)`、`Write(package.json)`；根前缀支持 `//`（主机绝对路径）、`~/`（home）、`./` 与裸路径（工作区根）、`/`（本工作包定为工作区根）；规则解析与匹配都**不得回退到进程 cwd**。
3. **域名规则**：新增 `PermissionRule::Domain` 与 `PermissionRequest.hosts`，支持 `WebFetch(domain:example.com)`；域名按 codex 的规范化规则比较（小写、去端口、拒绝通配符与 URL 片段），非 ASCII 域名两侧经 punycode 归一后比较（D8）。Domain Allow 只作用于 `ActionKind::Network`，不允许借它放行 shell 里的 `curl`。
4. **诊断与 fail-closed**：新增 `RuleDiagnostic`（`key_path` / `raw` / `code` / `message` / `severity` / `disposition`）与 `PermissionEngine::rule_diagnostics()`。非法 deny/ask 规则降级为对应动作的 Tool-wide 规则；无法恢复工具名的降级为全局 Deny/Ask；非法 allow 规则丢弃并告警。所有原先 `filter_map` / `Option` 静默丢规则的路径必须留下诊断。
5. **三个边界键**：解析 `permissions.blockReadsOutsideWorkingDirectories`、`permissions.blockWritesOutsideWorkingDirectories`、`permissions.denyInsteadOfPrompting`（camelCase 与 snake_case 都接受），映射为引擎私有字段；读/写越界直接 Deny，不可被会话批准覆盖；`denyInsteadOfPrompting` 把最终 Ask 统一转 Deny。
6. **配置与写回**：`permission_rule_schema` 接受 `glob` / `domain` 对象；`to_settings_value()` 与解析可往返；写回仍走 `kiana-json`；旧规则格式继续可读。新增 `ignore`、`url` 两个 crate 依赖（workspace 已精确 pin，不升级）。
7. **文档**：更新 `docs/guide/permissions.md`、`docs/guide/settings.md`；核对 `ARCHITECTURE.md`（内部依赖图不变，附录 A pin 表已有 `ignore`/`url`）。

规则写法与解析结果（本工作包要实现的全部用户可见语法）：

| 写法 | 解析结果 | 说明 |
|---|---|---|
| `Bash`、`Bash()`、`Bash(*)` | `Tool { pattern: "bash" }` | 工具级规则；大小写与别名先规范化 |
| `Bash(git status:*)` | `CommandPrefix { prefix: "git status" }` | Claude 旧前缀语法；`:*` 只在末尾生效 |
| `Bash(git status)` | `ExactCommand { command: "git status" }` | 无 `:*`、无 `*` 时为精确命令 |
| `Bash(git *)` | `CommandWildcard { pattern: "git *" }` | 含未转义 `*` |
| `Read(./src/**)`、`Glob(src/**)` | `PathGlob { actions: [Read], glob: "..." }` | `Glob` 别名到 Kiana `find` 的读动作 |
| `Edit(src/**)`、`Write(package.json)` | `PathGlob { actions: [Write], glob: "..." }` | 动作由工具别名决定 |
| `WebFetch(domain:example.com)` | `Domain { host: "example.com" }` | 端口会被剥离；不支持下述通配符 |
| `mcp__*` | `Tool { pattern: "mcp__*" }` | 沿用现有 `tool_matches` 的前后缀 `*` 语义 |
| `{"glob": "src/**", "actions": ["read"], "decision": "allow"}` | `PathGlob` | settings 对象形态 |
| `{"domain": "example.com", "decision": "deny"}` | `Domain` | settings 对象形态 |

**明确不做**

- 不实现 Claude 全部工具名语义：`Task`、`TodoWrite`、`NotebookEdit`、`BashOutput` 等在 Kiana 没有对应工具的名字只保留为惰性 Tool 规则，不报错、不猜测映射。
- 不引入正则规则或 RE2 引擎；gemini-cli 只借「编译失败必须可见」的失败模型。
- 不实现域名通配符 / 子域匹配（`domain:*.example.com` 报诊断并按 fail-closed 处理）。
- 不实现 Codex `approval_policy` 五档、sandbox 层强制、MCP 参数级规则；这些属于 WP05 / WP07 / WP12。
- 不改 `evaluate` 的既有判定顺序，只在 Deny 规则之后插入「边界 Deny」，并在最外层包一层 `denyInsteadOfPrompting`。
- 不做旧规则 JSON 的版本迁移：settings 是用户手写配置、当前没有格式版本字段；新键是追加的可选键，旧文件继续读；旧二进制读新文件会把新键当 `UnknownField` fail-closed，回滚方式是删除新键。这满足「旧数据可读、可回滚」，不引入迁移脚本；若 WP01 后续给 settings 加版本号，本工作包的新键随后续版本迁移处理。
- 不实现命令通配符里 `\*` 的字面星号转义：Kiana 现有 `wildcard_match`（`shell.rs:549`）只有 `*` 通配，没有转义；本工作包不改匹配器语义，只把规则解析到现有 `CommandWildcard`。
- 不运行 `cargo fmt` 修改文件（只能 `cargo fmt --check`），不重排无关代码。

### 实现口径（codex 必须遵守）

| # | 决策 | 理由 |
|---|---|---|
| D1 | `rule_parse.rs` 是唯一解析入口；`parse_cli_rule`、`rule_from_settings_value`、skills 的 `parse_allowed_tool`、面板的 `parse_settings_rule_value` / `parse_shorthand_rule_value` 都改为薄封装，不得保留第二套语法 | 现状四套解析各有过期分支，行为已经不一致（见现状 1） |
| D2 | 保留 Claude 的括号切分算法：第一个未转义 `(`、最后一个未转义 `)`、右括号必须是字符串末尾；但**畸形恢复改为 fail-closed**：deny/ask 能识别出工具名时降级为该工具 Tool-wide，识别不出时 deny→GlobalDeny、ask→GlobalAsk；allow 一律 Dropped，并产生诊断 | Claude 的「整串当工具名」在 Kiana 会静默让 Deny 失效，与「写错必须可见」冲突；allow 绝不能在解析失败时扩大 |
| D3 | 工具名先做别名映射再小写：`Bash→bash`、`Read→read`、`Edit→edit`、`Write→write`、`Grep→grep`、`Glob→find`、`LS→ls`、`WebFetch→web_fetch`、`WebSearch→web_search`；其他名字小写保留。Tool 匹配保持现有大小写敏感（线格式全小写） | 兼容 Claude 配置；Kiana `ToolName::as_str` 全是小写（`crates/kiana-tools/src/index.rs:136-175`） |
| D4 | 未知工具带内容时：deny/ask 降级为 Tool-wide + Warning（宁严勿松），allow 丢弃 + Warning；纯 Tool 名不报错 | 未知工具的 allow 若扩成 Tool-wide，未来该工具出现时会过度放行 |
| D5 | 路径根：`//x` 是主机绝对路径（Windows `//C:/x` 转 `C:/x`）；`~/x` 用 home（不可得则失败关闭）；`/x`、`./x`、`x` 都是**工作区根**相对。规则里禁止 `..`、反斜杠、`!`、`#`、空串、>1024 字节、>64 段 | 规则在 merge 后已丢失 settings 来源，无法实现 Claude 的「按 settings 文件目录解析 `/`」；固定为工作区根可预测且不依赖 cwd。该偏差列为开放问题 6 |
| D6 | glob 语义：显式根前缀（`//`、`~/`、`/`、`./`）一律锚定到对应根；只有裸模式（无根前缀）按 gitignore：无 `/` 匹配任意深度、带 `/` 锚定工作区根。末尾 `/**` 表示「目录本身 + 子树」，用 `src/` 形式锚定，不采用 Claude 的任意深度扩张。匹配前必须 `strip_prefix(root)`，只把相对路径交给 `matched_path_or_any_parents`：它先 `strip` 再 `assert!(!path.has_root())`，路径不在 matcher root 下会 panic（`ignore-0.4.33/src/gitignore.rs:234-256`），不是「传绝对路径就 panic」。**与 Claude 的偏差**：Claude `patternWithRoot` 会剥掉显式 `./` 并返回 `root: null`（`filesystem.ts:853-935`），即 `./package.json` 与 `package.json` 同义（任意深度）；Kiana 有意让显式 `./` 锚定根，AC04 锁定该偏差 | 复用 gitignore 语义；显式根锚定让 `./package.json` / `~/notes.txt` 符合「精确路径」直觉，同时避免 Claude 的 `src/**` 匹配到任意 `src/` 目录 |
| D7 | PathGlob 动作：`actions` 含 read 时检查 `read_paths`（Read 动作时也检查 `paths`）；含 write 时检查 `paths`；Allow 还要求请求动作是 Read/Write、路径非空且全部匹配、且 `allow_rule_blocked` 为假；**Execute 永远不被 PathGlob Allow 放行**；Deny/Ask 在 `analysis_incomplete` 的 Execute 请求上直接命中（fail-closed） | 与现有 `PathPrefix::matches` 的安全性质保持一致（`policy.rs:412-530`） |
| D8 | Domain：规则 host 与请求 host 都先规范化（trim、拒绝空/`://`/`/`/`?`/`#`/空白/`*`、剥离单个数字端口、IPv6 去括号）；ASCII 大小写不敏感；非 ASCII 域名两侧都经 `url::Host::parse` 转 punycode 后比较（codex `normalize_network_rule_host` 只做 `to_ascii_lowercase`、**没有** IDNA/punycode，这一步是 Kiana 的扩展，不要声称照抄了 codex）。规则解析失败（通配符、URL 片段、空 host）报 `invalid-domain`。请求侧 `web_fetch` 的 `url`/`urls` 用 `url` crate 解析取 `host_str()`；shell 的 `url_host` 保持现有手写解析。Allow 只对 `ActionKind::Network` 生效；Deny/Ask 对 Network 与 Execute（`ShellAnalysis` 里的 `VirtualOperation::WebFetch`）生效；请求没有 host 时不匹配 | 抄 codex `normalize_network_rule_host`（`rule.rs:170-222`）的校验与端口处理；`WebFetch(domain:)` 的 Allow 不应变成对 `curl` 的放行 |
| D9 | 诊断：`RuleDiagnostic` 的 `key_path` 用点号路径（`permissions.deny.2`、`permissions.rules.0`）；`Display` 固定为 `"{key_path}: {message}"`；`raw` 截断到 200 字符。settings 的 `allow/deny/ask` 接受字符串与对象；`rules` 只接受对象（字符串由 strict schema 报 InvalidType，引擎同时给 `invalid-entry-type`，session 按 `key_path` 去重）。数组上下文决定 decision；对象内 decision 若与之冲突，报 `invalid-rule-decision` 并采用数组的 decision。`settings_engine` 的「是否有配置」判定必须把三个边界键以及只含 glob/domain 的 rules 算进去，否则只写边界键的配置会被当成空配置 | 统一来源，且不允许 `deny` 数组里的对象把自己写成 allow；避免「设置写了但引擎没加载」的第二个静默回退点 |
| D10 | 边界键只放在 `permissions` 对象内；私有字段放在 `PermissionEngine`，不扩 `PermissionPolicy` 的公开字面量；边界 Deny 插在 Deny 规则 / virtual Deny 之后、`.git`/`.kiana` Ask 之前，判定复用 `base_decision` 的同一谓词（Read 用 `paths_strictly_within_workspace`、Write 用 `paths_inside`、Execute 用 `paths_within_workspace`），因此 `/dev/null` 只在 Execute 上豁免；`denyInsteadOfPrompting` 在 `evaluate` 返回前把所有 Ask 改写成 Deny。`evaluate` 在 bypass 下不是短路返回：Deny 规则与 virtual operation Deny 仍生效（安全地板 `request_floor_denial` 另由调用方的 `allow_bypass` 关闭，边界键不沿用该旁路），所以边界 Deny 同样在 bypass 下生效（见开放问题 2） | 代价可控：`PermissionFlags` 加 `ask` 只影响 9 处字面量中的 2 处全字段字面量（`app.rs:2490`、`tests/permission_cli.rs:26`），其余 7 处有 `..Default::default()`；`PermissionRequest` 只有 1 处真实构造（`memory_wiring.rs:1250`）需要补 `hosts`。边界 Deny 与 Deny 规则同级，保持「显式拒绝对任何模式都有效」 |
| D11 | 新增依赖只用 `ignore = { workspace = true }`、`url = { workspace = true }`（`Cargo.toml:124`、`:102` 已 pin）；不升级任何已有依赖；不新增第三个依赖 | 硬约束「依赖精确 pin、新增依赖同步 ARCHITECTURE」 |
| D12 | `PermissionRule` 仍可 `Clone + PartialEq + Eq`：`PathGlobPattern` 手写 `PartialEq`/`Eq` 只比较 `source`/`root`/`pattern`/`actions`，不比较 `Option<Arc<Gitignore>>` | 现有大量测试与 `remove_rule_value_in_place`（`crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:445`）依赖 `PartialEq`；`Gitignore` 不实现 `PartialEq` |
| D13 | `display_text()` 是规范文本，`parse_rule_spec` 必须能解析回来：既有变体保持 `tool:`/`command:`/`path:`/`exact:`/`wildcard:`/`argv:`/`approved:` 前缀（`exact:`/`wildcard:`/`argv:` 目前只有输出、没有输入，本工作包补上）；新增 `glob:actions=<a,b>:<pattern>`（actions 固定顺序 read,write,execute,network,mcp,other）与 `domain:<host>`；`PathPrefix` 的 actions 非 None 时写成 `path:actions=<a,b>:<prefix>`。`reason` 不进入文本：带 reason 的规则只保证 settings 写回保留（AC08），文本往返断言以 `reason == None` 的规则为准。`Approved` 的 `approved:` 只输出、解析返回 `None` + `approved-not-creatable` | 面板与 `remove_rule_value_in_place` 都靠文本形态；输出必须可逆，否则「删除后再添加」会得到不同规则 |

---

## 现状（证据）

### 1. 解析入口四套并存，行为已经分叉

- skills 有自己的括号解析：`crates/kiana-resources/src/skills/activation.rs:31-133`（`ParsedAllowedTools`、`parse_allowed_tools`、`parse_allowed_tool`、`path_rule`）。它只认 `Bash` 的 `:*`、`read/ls/grep/glob/find` 的路径规则和 `edit/write/apply_patch`，未知内容返回 `None` 静默丢弃。
- CLI 只认三种前缀：`crates/kiana-permissions/src/policy.rs:1696-1771`（`parse_cli_rule`：`path:` / `path=`、`command:` / `command=`、`tool:` / `tool=`）。`--allow` / `--deny` 在 `crates/kiana-coding-agent/src/cli/args.rs:192-194`，解析校验在 `:501-531`；没有 `--ask`。
- settings 对象解析在 `crates/kiana-permissions/src/policy.rs:1811-1931`（`rule_from_settings_value`），只接受对象，且不认 `glob` / `domain`。
- TUI 面板又有一套：`crates/kiana-interactive/src/components/permissions_dialog.rs:503`（`parse_settings_rule_value`）、`:523`（`parse_shorthand_rule_value`）、`:551`（`display_rule_text`）；`crates/kiana-session/src/panel_commands.rs:761` 还有一份同名 `display_rule_text`。

### 2. 没有路径 glob 与域名规则

- `PermissionRule` 只有 7 个变体：`crates/kiana-permissions/src/policy.rs:39-134`（Tool / CommandPrefix / PathPrefix / ExactCommand / CommandWildcard / ExactArgv / Approved），没有 PathGlob、Domain。
- `PermissionRequest` 没有 hosts 字段：`crates/kiana-permissions/src/request.rs:44-90`。`classify_with`（`:383`）把 `web_fetch` / `web_search` 归为 `ActionKind::Network`，但 `from_tool_call_with`（`:101-200`）的 Network 分支不提取任何 URL/host。
- shell 侧只有 `ShellAnalysis` 的 `VirtualOperation::WebFetch { url, host }`（`crates/kiana-permissions/src/shell.rs:135-158`）和仅供网络启发式的 `url_host`（`:1722`），没有把 host 放进权限请求。
- `matches()` 的分支只处理 `PathPrefix` 的前缀比较（`policy.rs:412-530`），没有 glob 匹配。

### 3. 相对路径规则会回退到进程 cwd

`normalize_rule_paths`（`policy.rs:785-796`）的基点是：

```rust
let base = policy.workspace_roots.first().cloned()
    .or_else(|| std::env::current_dir().ok())
    .unwrap_or_default();
```

`workspace_roots` 为空时，`./src/**` 这类规则会按启动进程的 cwd 解析；同一份 settings 在不同目录启动会得到不同授权结果。path 规则只在 `normalize_rule_paths` 里重写 `PathPrefix`（`:785-796`），没有 glob 的编译步骤。

### 4. 非法规则在四个位置被静默丢弃

- `settings_engine`（`policy.rs:912-1005`）对 `rules`、`allow`、`deny`、`ask` 使用 `filter_map`，解析失败直接跳过；`apply_flags`（`:1013-1042`）同样。
- `rule_from_settings_value`（`:1811-1931`）全程返回 `Option`，未知字段、缺 decision、非法 origin 都是 `None`。
- 面板自己生成通用文案：`permissions_dialog.rs:329`「Ignored malformed {scope} rule: {raw}」、`:354`、`:362`；这些字符串既没有 key path，也没有和 session 的诊断合并，可能重复或互相矛盾。
- CLI 的 session 覆盖路径也是 `filter_map`：`crates/kiana-coding-agent/src/app.rs:2421-2428` 的 `apply_cli_permission_overrides`。只有 args 解析阶段（`args.rs:501-531`）会把非法值记成 `diagnostics` 并最终退出 1（`app.rs:364-382`）。

### 5. 没有三个边界键

全仓 grep `blockReadsOutsideWorkingDirectories` / `blockWritesOutsideWorkingDirectories` / `denyInsteadOfPrompting` 无命中。现有近似行为只在 `base_decision`（`policy.rs:1468-1592`）：ReadOnly 模式越界读/写 Deny（`:1474-1496`）、Workspace 模式越界读 Ask（`:1498-1518`）、越界写 Ask（`:1519-1546`）、越界 shell/网络 Ask（`:1547-1577`）；非文件内建工具 Allow、扩展工具 Ask（`:1578-1592`）。安全地板 `request_floor_denial` 在 `crates/kiana-session/src/agent_session/tool_policy.rs:516` 用 `allow_bypass` 调用，bypass 下跳过。`add_workspace_root` 在 `:1161`。没有独立开关，也不能阻止会话批准覆盖。

### 6. 诊断没有引擎通道

- 引擎构造点在 `crates/kiana-session/src/agent_session/core_init.rs:199-206`，`permission_settings` 是 merge 后的 `permissions` 对象（`:192-196`），失败时回退 Workspace 引擎（`:208-212`）。
- `session_config_diagnostics`（`crates/kiana-session/src/agent_session/setup.rs:128-136`）只返回 layer errors + effective strict diagnostics；`core_init.rs:243-273` 拼装 `config_diagnostics` 时也没有引擎规则诊断。
- 对外 API 只有 `permission_mode` / `permission_policy` / `settings_config_diagnostics` / `add_permission_rules`：`crates/kiana-session/src/agent_session/permissions_api.rs:41`、`:232`、`:243`、`:305`。`PermissionEngine` 没有 `rule_diagnostics()`。

### 7. 配置 schema、merge 与写回的基础

- `permissions` 对象字段与 `permission_rule_schema`：`crates/kiana-config/src/settings/strict.rs:239-287`、`:325-343`；`allow/deny/ask` 是 `array(any)`，`rules` 是 `array(permission_rule_schema())`。
- `array_merge_mode` 对 `permissions.rules/allow/deny/ask/addDirs` 用 `ConcatDedup`：`crates/kiana-config/src/settings/layers.rs:212-241`；origin key path 由 `record_tree_origins`（`:708-735`）和 `index_key_path`（`crates/kiana-config/src/settings/key_path.rs:30-36`）生成，形如 `permissions.deny.2`。
- 写回与去重：`crates/kiana-config/src/settings/permissions.rs`（`append_rule_to_permissions`、`update_permissions_file`，symlink 拒绝、锁、`kiana-json` pretty 输出）。
- 写回是原子的：`write_settings_atomic`（`crates/kiana-config/src/settings/storage.rs:329-356`）用 `NamedTempFile` + `sync_all` + `persist`（rename），进程中断不会留下半截文件；`invalid_json_is_an_error_instead_of_overwriting`（`crates/kiana-config/src/settings/permissions.rs:380`）锁定解析失败不覆盖原文件。
- 现有测试：`crates/kiana-config/tests/settings_permissions.rs`、`config_schemas.rs`；`crates/kiana-permissions/tests/{read_boundary,security_baseline,dynamic_shell_access,exact_argv_rule,extension_authz,shell_analysis}.rs`；`crates/kiana-coding-agent/tests/args.rs:1086`（`invalid_permission_rule_is_an_error`）、`tests/permission_cli.rs`；`crates/kiana-interactive/tests/permissions_dialog.rs`；`crates/kiana-session/tests/permissions_integration.rs`。

---

## 可抄来源

> 路径除特别注明外相对 `reference_project/`；许可按各仓库根 LICENSE 记录，ClaudeCode 根目录无 LICENSE（记为「无」）。许可只作记录，不影响本工作包抄写。行号以当前 checkout 为准。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/utils/permissions/permissionRuleParser.ts:21-152` | 无 | `Tool(content)` 语法：`LEGACY_TOOL_NAME_ALIASES`（`:21-29`）、`normalizeLegacyToolName`（`:31-33`）、转义/反转义（`:55-60`、`:74-79`）、`permissionRuleValueFromString`（`:93-133`：第一个未转义 `(`、最后一个未转义 `)`、右括号必须在末尾、空内容/`*` 视为工具级）、`permissionRuleValueToString`（`:144-152`） | 语法与转义照抄；删掉 KAIROS/Brief 条件别名；别名表换成 Kiana 的 D3 映射；畸形恢复从「整串当工具名」改为 D2 的 fail-closed 降级；字符串化改成 `PermissionRule::display_text()`（D13 的规范文本，`exact:`/`wildcard:`/`argv:` 需同时补输入解析） | `crates/kiana-permissions/src/rule_parse.rs`；`policy.rs` 的 `display_text` |
| `ClaudeCode/src/utils/permissions/shellRuleMatching.ts:43-190` | 无 | `permissionRuleExtractPrefix`（`:43`，`/^(.+):\*$/`）、`hasWildcards`（`:54`，排除结尾 `:*` 与转义 `*`）、`matchWildcardPattern`（`:90-157`）、`parsePermissionRule`（`:159`） | 用 `permissionRuleExtractPrefix` 判定 `CommandPrefix`，用 `hasWildcards` 在 `CommandWildcard` 与 `ExactCommand` 之间分流；通配符匹配不复制 TS，落盘匹配复用 Kiana 现有 `shell.rs:549` 的 `wildcard_match` / `policy.rs` 的 `command_pattern_matches` | `rule_parse.rs` |
| `ClaudeCode/src/utils/permissions/filesystem.ts:746-1023` | 无 | `rootPathForSource`（`:746-759`）、`patternWithRoot`（`:853-935`：`//`、`~/`、`/`、`./`、裸路径）、`matchingRuleForInput`（`:955-1023`：去掉末尾 `/**`、`ignore().add`、`relativePath(root ?? cwd)`、跳过 `..`/空、`ig.test`、回填 `/**`） | 根映射按 D5 固定为「`/`/`./`/裸路径→工作区根」，不抄 `rootPathForSource` 的 settings-source 语义；**不要照抄 `patternWithRoot` 里剥掉 `./` 并返回 `root: null` 的分支**——那是「`./x` 与裸 `x` 同义」的来源，Kiana 按 D6 让显式 `./` 锚定；末尾 `/**` 按 D6 用 `src/` 锚定；`GitignoreBuilder` 的用法照抄，但必须传相对路径并加 `strip_prefix` 守卫；禁止任何 `cwd` 回退 | `crates/kiana-permissions/src/path_glob.rs`；`policy.rs` 的 `normalize_rule_paths` |
| `ClaudeCode/src/tools/WebFetchTool/WebFetchTool.ts:50-180` | 无 | `webFetchToolInputToPermissionRuleContent`（`:50`，`domain:${new URL(url).hostname}`）；`checkPermissions`（`:104-180`）的 preapproved-host → deny → ask → allow → 默认 ask 顺序 | 只抄「从 URL 取 hostname 生成规则内容」；不抄 preapproved 域名表；规则判定接入 Kiana `evaluate` 的通用顺序，Domain Allow 限定 Network；host 规范化另抄 codex | `rule_parse.rs`；`request.rs` 的 hosts；`policy.rs` 的 Domain 分支 |
| `ClaudeCode/src/utils/permissions/permissionsLoader.ts:91-296` | 无 | `settingsJsonToRules`（`:91-115`，遍历 allow/ask/deny 字符串数组）、`loadAllPermissionRulesFromDisk`（`:120`）、`addPermissionRulesToSettings`（`:229-296`：managed-only 拒绝、parse→serialize 去重、追加） | settings 数组遍历与去重思路照抄；把「跳过坏项」改为诊断 + fail-closed；写回继续用 Kiana 现有 `append_rule_to_permissions`（kiana-json、锁、symlink 检查） | `policy.rs` 的 `settings_engine`；`crates/kiana-config/src/settings/permissions.rs` |
| `codex/codex-rs/execpolicy-rules/src/rule.rs:17-222` | Apache-2.0 | `PrefixRule::canonical_key`（`:17`）、`PatternToken`（`:23`）、`PrefixPattern`（`:40`）、`matches_prefix`（`:55`）、`PrefixRule`（`:124`）、`normalize_network_rule_host`（`:170-222`：trim、拒绝空/`://`/`/`/`?`/`#`、IPv6 端口处理、host:port 剥端口、去尾点、小写、拒绝 `*`/空白） | 命令前缀的规范化/去重思路用于 CommandPrefix 的相等与去重；移植 host 校验与端口处理到 Rust 版 `normalize_domain_host`（非 ASCII 的 punycode 归一为 Kiana 扩展，codex 没有，见 D8），错误类型换成 `RuleDiagnostic` code `invalid-domain` | `rule_parse.rs`；`path_glob.rs` 不需要 |
| `codex/codex-rs/execpolicy-rules/src/decision.rs:9-29` | Apache-2.0 | `Decision`：Allow / Prompt / PromptUser / Forbidden，解析只接受 allow/prompt/forbidden | 映射 `Allow→RuleDecision::Allow`、`Prompt/PromptUser→Ask`、`Forbidden→Deny`；未识别值必须报错而不是默认 Allow（fail-closed） | `rule_parse.rs` |
| `codex/codex-rs/execpolicy/src/amend.rs:66-115` | Apache-2.0 | 追加规则前校验：空前缀报错、network host 先规范化再写、prompt-user 不允许 amend | 写回/面板添加规则前先走统一解析与校验；非法 glob/domain 拒绝写入并显示诊断；空规则拒绝；去重按规范化后的 key | `crates/kiana-config/src/settings/permissions.rs`；`permissions.rs` 命令处理 |
| `codex/codex-rs/protocol/src/permissions.rs:308-441,1118-1240` | Apache-2.0 | `ReadDenyMatcher`/`PreparedReadDenyMatcher`（`:308-321`）、`InvalidDenyReadGlobBehavior::{FailClosed,ReturnError}`（`:436-440`）、`prepare_deny_read_matcher`（`:1118-1173`：一次编译 deny glob，非法模式按策略二选一）、`matches_prepared_read_deny`（`:1175-1207`：`invalid_pattern` 为真时一律命中）、`deny_read_globs`（`:1209`） | 比 TS 更贴近 Kiana 的 Rust 实现：`PathGlobPattern` 在构造时编译一次；运行期非法 glob 按 fail-closed 处理（匹配一切）；启动校验期用 `ReturnError` 让 `RuleDiagnostic` 报错。`invalid_pattern` 的「命中一切」语义直接对应 AC06/AC14 的 deny 降级 | `crates/kiana-permissions/src/path_glob.rs`；`rule_parse.rs` |
| `codex/codex-rs/protocol/src/permissions/deny_read_validator.rs:17-102`、`enforcement.rs:36-45`、`windows_glob.rs:10-44` | Apache-2.0 | `DenyReadValidator`（`:17`）用 `ReturnError` 预编译必选 deny 规则并返回 `DenyReadViolation::{MissingRequiredDeny,ReadablePath}`（枚举定义 `:24-28`，`validate` 的违规返回 `:81-87`）；`ResolvedFileSystemPermissions { unreadable_roots, unreadable_globs, glob_scan_max_depth }`（`enforcement.rs:36-45`）；Windows deny glob 的字面前缀/最大深度计算（`windows_glob.rs:10-44`） | 借「校验期严格、运行期 fail-closed」两套入口和 `unreadable_roots/globs` 的结果结构，用于 `rule_diagnostics()` 与边界键的 Deny 展示；Windows 前缀深度用于 `//C:/` 规则的段数上限（D5 的 64 段）；不抄 sandbox profile | `path_glob.rs`；`policy.rs` 诊断 |
| `codex/codex-rs/config/src/permissions_toml.rs:113-119` | Apache-2.0 | `PermissionProfileToml { description, extends, workspace_roots, filesystem, network, credentials }`（`:113-119`）及同文件 filesystem/network/credentials 的字段命名（作为 JSON schema 对照） | 只借「workspace_roots / filesystem / network.domains 的类型化 shape」作为 `permission_rule_schema` 的对照；不引入 TOML、profile、extends（Kiana 用 JSON settings + 分层 merge，WP01 已定） | `crates/kiana-config/src/settings/strict.rs` |
| `gemini-cli/packages/core/src/policy/safe-regex.ts:18-64` | Apache-2.0 | `SafeRegExp` 编译抛错，使用 RE2 线性匹配 | 不引入正则；只借「编译失败必须成为用户可见反馈」的模型 | `rule_parse.rs` 的 glob/domain 编译失败路径 |
| `gemini-cli/packages/core/src/policy/config.ts:65-82` | Apache-2.0 | `compileGeneratedPattern` 捕获编译错误、`emitFeedback` 报错、返回 `undefined` 跳过规则；因为只用于 ALLOW，跳过等价于「不自动放行」 | 把「跳过」升级为带 disposition 的诊断：allow→Dropped/Warning，deny/ask→Tool-wide 或 GlobalDeny/GlobalAsk；不允许只写日志 | `rule_parse.rs`；`policy.rs` 的 `settings_engine` |
| `ignore-0.4.33/src/gitignore.rs:31,202-256,460-533`（`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ignore-0.4.33/`） | Unlicense OR MIT | `Gitignore`/`GitignoreBuilder`（Clone+Debug）、`matched`（`:202-212`）、`matched_path_or_any_parents`（`:234-256`：先 `strip` 再 `assert!(!path.has_root())`，路径不在 matcher root 下会 panic）、`add_line`（`:460-533`：`!` 白名单、`#` 注释、前导 `/` 锚定、尾 `/` 目录限定、无 `/` 加 `**/` 前缀、末尾 `/**` 改成 `/**/*` 只匹配目录内部） | 直接用 crate，不抄源码；在 `PathGlobPattern.matcher` 存 `Option<Arc<Gitignore>>`；`add_line` 前拒绝 `!`/`#`，避免权限规则被反转为放行；匹配只传 `strip_prefix(root)` 后的相对路径；末尾 `/**` 先在 Kiana 侧改写成 `src/` 目录锚定（覆盖目录本身，与 crate 的「只匹配内部」不同） | `path_glob.rs`；`Cargo.toml` 新增 `ignore` 依赖 |
| `crates/kiana-resources/src/skills/activation.rs:31-133` | MIT（本仓库） | Kiana 已有的 skills 括号解析：`ParsedAllowedTools`、`parse_allowed_tools`、`parse_allowed_tool`、`path_rule`；`Bash` 的 `:*`、`read/ls/grep/glob/find` 路径规则、`edit/write/apply_patch` 写规则 | 保留 `ParsedAllowedTools` 结构与调用点（`:162`），内部改为调用 `rule_parse`；未知内容不再 `None`，而是返回诊断并由 skills 激活层 `tracing::warn!`（skills 只有 allow 语义，丢弃即不授权）；已有 `skills_extended` 测试必须继续通过 | `crates/kiana-resources/src/skills/activation.rs` |

**没有可抄源、必须自写**：

- 三个边界键（`blockReadsOutsideWorkingDirectories` / `blockWritesOutsideWorkingDirectories` / `denyInsteadOfPrompting`）：在 ClaudeCode 参考树内 grep 无任何实现（只有外部文档描述），必须自写。行为口径见 D10 与 AC20-AC24。
- `RuleDiagnostic` 的 disposition 模型、`settings_engine` 的降级/全局规则、`PermissionRequest.hosts` 的填充与 `ShellAnalysis` 的 host 收集：参考实现没有等价结构，必须自写。
- `PermissionRule::display_text()` 与所有写回路径的往返一致性：Kiana 内部约定，自写。

另：`reference_project/opencode/packages/core/src/permission/policy.ts`（MIT）实现了 last-match-wins / `deny > ask > allow` 的格，与 Kiana 现有的 Deny-first 顺序（`policy.rs:1186-1355`）冲突，本工作包**不抄**，只作为评审时的对照材料。

---

## 验收条件

`通用约定`

- 命令默认在仓库根执行；测试文件与测试名按各 AC 固定，codex 不得改名或合并，便于逐条验收。
- `cargo nextest run -p <crate> --test <file>` 必须 0 failed；`kiana-permissions` 不新增 insta dev-dependency，断言用 `assert_eq!` / `matches!`。
- 既有测试（尤其 `security_baseline`、`read_boundary`、`exact_argv_rule`、`settings_permissions`、`permissions_dialog`、`args`）不得删除或放宽；行为变化只能通过本文件声明的 AC 解释。
- 负例与兼容例同样计入；只写正例不算通过。
- 负例覆盖声明：非法输入见 AC06/AC14/AC15/AC16/AC24；权限拒绝见 AC15/AC21/AC23；崩溃/杀进程见 AC08 的原子写与 `invalid_json_is_an_error_instead_of_overwriting`；headless 无 UI 见 AC17 的 `--print` 进程测试；旧数据迁移/回滚见 AC25（本工作包不改格式版本，故无迁移脚本，回滚=删除新键）。`evaluate` 是同步纯计算、无 I/O，不存在超时路径，故不设超时 AC（外部工具超时属 WP05/WP16）。
- 任何用户可见文案用中文；诊断 message 允许中英混排，但 `key_path`、`code`、`disposition` 必须是下面固定的英文/点号形式。

### A. 统一语法与匹配

**WP04-AC01 括号语法、转义与工具级规则**

- 场景：`parse_rule_spec` 输入 `Bash`、`Bash()`、`Bash(*)`、`Bash(git status)`、`Bash(git status:*)`、`Bash(git *)`、`Bash(python -c "print\\(1\\)")` 七种合法写法，以及 `Bash(git status:*)` 的 `display_text()` 往返。
- 验证：`crates/kiana-permissions/tests/rule_parse.rs`，测试 `bracket_syntax_and_escaping`。
- 通过：前三者都是 `PermissionRule::Tool { pattern: "bash" }`；后三者分别是 `ExactCommand`、`CommandPrefix`、`CommandWildcard`；转义内容解析为 `python -c "print(1)"`，`display_text()` 再解析与原规则 `PartialEq` 相等；合法输入 `rule_diagnostics()` 为空。

**WP04-AC02 Bash 三种形态的判定差异**

- 场景：同一批请求下，`Bash(npm run test:*)`、`Bash(npm run test)`、`Bash(npm *)` 分别对 `npm run test`、`npm run test -- --watch`、`npm run testing`、`npm install`、裸 `npm`、`pnpm install` 的 Allow/Deny 结果。
- 验证：`crates/kiana-permissions/tests/rule_parse.rs`，测试 `bash_prefix_exact_wildcard_dispatch`。
- 通过：`:*` 规则按现有 `CommandPrefix` 的 token 段前缀匹配 `npm run test` 与 `npm run test -- --watch`，不匹配 `npm run testing`；精确规则只匹配完全相同的命令（trim 后）；通配符规则匹配 `npm install`，并按 `command_pattern_matches` 的既有规则匹配裸 `npm`（末尾 ` *` 可省略），不匹配 `pnpm install`；三种规则都只在简单命令上允许（`simple_command == false` 时 Allow 不生效），与 `security_baseline` 现有断言一致。

**WP04-AC03 旧前缀与 Claude 工具别名兼容**

- 场景：CLI/面板旧写法 `tool:read`、`command:git status`、`path:/src`、`tool:mcp__*` 继续可用；Claude 写法 `Read(./src/**)`、`Edit(src/**)`、`LS`、`Grep(foo)`、`Glob(src/**)`、`WebFetch(domain:EXAMPLE.com)` 解析到对应小写 Kiana 工具；`Task(*)`、`Task(**)` 解析为 `Tool { pattern: "task" }` 且不产生 Error（纯 Tool 名）。
- 验证：`crates/kiana-permissions/tests/rule_parse.rs`，测试 `legacy_prefixes_and_tool_aliases`。
- 通过：旧前缀解析结果与改动前逐项相同（`tool:mcp__*` 仍是 Tool 模式）；别名映射符合 D3；`Task(*)` 的 `rule_diagnostics()` 为空（未知工具纯 Tool 名不算错误）；`Task(**)` 的 deny 产生 `unknown-tool-content` Warning 且降级为 Tool-wide `task`，allow 则 Dropped。

**WP04-AC04 路径 glob 的基本匹配**

- 场景：工作区根为临时目录，`Read(./src/**)` 对 `src`、`src/a.rs`、`src/a/b.rs`、`srcx/a.rs`、`../src/a.rs`；`Read(src/*.rs)` 对 `src/a.rs`、`src/sub/a.rs`；`Read(*.rs)` 对 `src/a.rs`、`a.rs`、`src/sub/a.rs`；`Edit(package.json)` 与 `Edit(./package.json)` 对 `package.json`、`sub/package.json`。
- 验证：`crates/kiana-permissions/tests/path_glob.rs`，测试 `glob_matching_semantics`。
- 通过：`./src/**` 匹配前三个、不匹配 `srcx/` 与 `../`（后者应先被拒绝或不在 root 下而不匹配）；`src/*.rs` 只匹配 `src/a.rs`；`*.rs` 匹配任意深度的 `.rs`；裸 `Edit(package.json)` 按 gitignore 匹配根下与 `sub/` 下的 `package.json`，而 `Edit(./package.json)` 只匹配根下 `package.json`（显式 `./` 锚定）；无 panic。该显式锚定是 Kiana 对 Claude 的有意偏差（Claude 把 `./` 归一为 root-null 的裸模式），`glob_matching_semantics` 同时锁定偏差。

**WP04-AC05 路径根的解析（且不依赖进程 cwd）**

- 场景：分别解析 `//etc/hosts`（Linux）、`//C:/Windows/System32`（Windows）、`~/notes.txt`、`/src/a.rs`、`./src/a.rs`、`src/a.rs`；home 不可得时解析 `~/notes.txt`；工作区根未设置时解析 `./src/a.rs`。
- 验证：`crates/kiana-permissions/tests/path_glob.rs`，测试 `glob_roots_resolution`；另跑 `rg -n "current_dir" crates/kiana-permissions/src`。
- 通过：`//` 保持主机绝对（Windows `//C:/Windows/System32` 转 `C:/Windows/System32`）；`~/` 展开为 home；`/`、`./`、裸路径的根都等于工作区根（锚定语义不同，见 AC04）；home 不可得产生 `home-unavailable` Error 且该规则不 Allow；工作区根为空产生 `workspace-root-unavailable` Error 且该规则不 Allow；`rg -n "current_dir" crates/kiana-permissions/src` 只允许零命中（改动前唯一命中是 `policy.rs:790` 的 cwd 回退，S2 删除后归零）。

**WP04-AC06 非法 glob 与危险模式 fail-closed**

- 场景：deny/allow 分别解析 `!src/**`、`#src`、`src/../x`、`src\\x`、空串、1025 字节模式、65 段模式。
- 验证：`crates/kiana-permissions/tests/path_glob.rs` 同文件测试 `invalid_glob_patterns_are_rejected`（与 AC04 同文件）。
- 通过：每个输入都产生 `invalid-glob`（或对应 code）；deny 规则降级为对应动作的 Tool-wide Deny 并 disposition `downgraded-to-tool-wide`；allow 规则 disposition `dropped` 且 severity `Warning`；`evaluate` 不会因为这些输入 panic 或放行；`!` 绝不触发 whitelist 语义。

**WP04-AC07 域名规则与 host 规范化**

- 场景：`WebFetch(domain:Example.COM:443)`、`WebFetch(domain:example.com)`、`WebFetch(domain:*.example.com)`、`WebFetch(domain:https://example.com/x)`、`WebFetch(domain:例え.jp)`；请求 host 为 `example.com`、`EXAMPLE.com`、`sub.example.com`、`[::1]`、`xn--r8jz45g.jp`；`web_fetch` 带 `url` / `urls` 参数；shell 里 `curl https://example.com`。
- 验证：`crates/kiana-permissions/tests/domain_rules.rs`，测试 `domain_rule_parse_match_and_shell`。
- 通过：前两者规范化为 `example.com`；端口被剥离；`*.` 与含 `://`/路径的写法产生 `invalid-domain`，deny/ask 降级为 `web_fetch` Tool-wide，allow Dropped；`example.com` 规则匹配大小写不同的同域，不匹配 `sub.example.com`；`例え.jp` 与 `xn--r8jz45g.jp` 两侧 punycode 相等而匹配；Network 请求的 Allow 生效；Deny Domain 同时拦住 `curl` 且来自 Execute 的 host；Domain Allow **不**放行 `curl`；IPv6 两侧用同一 canonical 形式比较。

**WP04-AC08 settings 往返与写回**

- 场景：把 `PathGlob` 和 `Domain` 规则写入 `permissions.rules`，经 `to_settings_value()` 序列化、`kiana-json` 落盘、重新加载，再解析回规则；同时验证 `append_rule_to_permissions` 去重。
- 验证：`crates/kiana-config/tests/settings_permissions.rs` 新增测试 `glob_and_domain_rule_roundtrip`；`crates/kiana-permissions/tests/path_glob.rs` 测试 `settings_roundtrip_preserves_data`。
- 通过：写出的对象只含 `glob`/`actions`/`decision`/`reason` 或 `domain`/`decision`/`reason`；`display_text` 与重新解析的规则 `PartialEq`（reason 为 None 的样本，D13）；文件字节由 `kiana-json` 生成且键序稳定；同一规则追加两次只保留一份；旧规则（tool/command/path/argv）写回格式不变；目标是只读目录中的文件时（`#[cfg(unix)]`，父目录 `chmod 0o555`，以 root 运行时测试自行 skip）`append_rule_to_permissions` 返回 Err 且原文件字节不变（`failed_write_leaves_original_intact`；只读文件本身不构成失败——原子写 rename 会替换它，必须让父目录不可写），`invalid_json_is_an_error_instead_of_overwriting` 继续通过；写回走 `NamedTempFile` + `persist`，进程在写回中被 kill 不会留下半截 settings。

**WP04-AC09 skills 解析统一**

- 场景：skills `allowedTools` 含 `Bash(git status:*)`、`Read(./src/**)`、`Edit(src/**)`、`WebFetch(domain:example.com)`、`Task(**)`、非法 `Read(**)`。
- 验证：`crates/kiana-resources/tests/skills_extended.rs` 新增/保留测试 `allowed_tools_use_unified_parser`。
- 通过：前四者分别得到 CommandPrefix、PathGlob(read)、PathGlob(write)、Domain；`Task(**)` 因只有 allow 语义被 Dropped；非法 `Read(**)` 被 Dropped；skill 激活不 panic；现有 skills 测试全部通过；`activation.rs` 不再包含自己的括号切分实现（只保留 `ParsedAllowedTools` 封装）。

**WP04-AC10 display_text 与解析往返**

- 场景：对 `reason == None` 的 Tool、CommandPrefix、PathPrefix（actions=None）、ExactCommand、CommandWildcard、ExactArgv（每个 token 不含空白）、PathGlob（read 与 write 两组 actions）、Domain 执行 `display_text()` → `parse_rule_spec()`；对 `Approved` 执行 `display_text()` → 解析；对带 reason 的规则与 actions 非 None 的 `PathPrefix` 另测「settings 写回保留、display_text 不丢关键字段」。
- 验证：`crates/kiana-permissions/tests/rule_parse.rs`，测试 `display_text_roundtrip` 与 `display_text_with_reason_and_actions`。
- 通过：前九种往返后与原规则 `PartialEq` 相等（PathGlob 文本形如 `glob:actions=read,write:src/**`，Domain 为 `domain:example.com`）；`Approved` 的 `display_text()` 仍以 `approved:` 开头，但解析返回 `None` 并产生 `approved-not-creatable`（会话内部规则不可由用户文本重建）；带 reason 的规则经 `to_settings_value()` / `rule_from_settings_value` 往返保留 reason（AC08），`display_text()` 不承诺携带 reason；`panel_commands.rs:761` 与 `permissions_dialog.rs:551` 的 `display_rule_text` 都委托 `PermissionRule::display_text()`（源码中不再有第二份前缀匹配）。

**WP04-AC11 Deny / Ask / Allow 的优先级不被新变体破坏**

- 场景：同一路径同时命中 Deny PathGlob、Ask PathGlob、Allow PathGlob；同一命令同时命中 Deny CommandPrefix 与 Allow CommandWildcard；`.git` 路径的既有 Ask 与 PathGlob Allow。
- 验证：`crates/kiana-permissions/tests/security_baseline.rs` 新增测试 `new_rule_variants_keep_deny_first_order`。
- 通过：Deny 永远先于 Ask 先于 Allow；Approved/session allow 不能覆盖 Deny；`.git`/`.kiana` 的 Ask 在 PathGlob Allow 之前；`analysis_incomplete` 时任何 Allow 规则（含 PathGlob/Domain）都不生效；结果与改动前同场景的判定顺序一致。

**WP04-AC12 PathGlob 在 Execute 请求上的安全语义**

- 场景：`Bash` deny 规则携带 `Read(./src/**)`（actions=read）对 `cat src/a.rs`、`cat secret/a.rs`；`Bash` allow 规则携带 `Read(./src/**)`；`analysis_incomplete == true` 的 bash 请求；Domain 的 Deny/Allow 对 shell `curl`。
- 验证：`crates/kiana-permissions/tests/path_glob.rs` 测试 `execute_requests_use_read_and_write_paths`；Domain 部分在 `domain_rules.rs`。
- 通过：read 动作的 PathGlob Deny 检查 `read_paths` 并拦住读 `secret/a.rs`；write 动作检查 `paths`；PathGlob Allow 对 Execute 永不生效；`analysis_incomplete` 时 Deny/Ask 规则直接命中，Allow 全部失效；Domain Deny 对 shell curl 生效、Domain Allow 不生效。

### B. 诊断与 fail-closed

**WP04-AC13 类型化诊断通道**

- 场景：settings `permissions.deny[0] = "Bash(git *"`（缺右括号），构造引擎后读取 `rule_diagnostics()`。
- 验证：`crates/kiana-permissions/tests/rule_diagnostics.rs`，测试 `diagnostics_have_key_path_code_and_disposition`。
- 通过：恰好 1 条诊断；`key_path == "permissions.deny.0"`；`code == "unbalanced-bracket"`；`severity == Error`；`disposition == DowngradedToToolWide`；`raw` 含原串且长度 ≤ 200；`Display` 等于 `permissions.deny.0: ...`；多次调用顺序稳定且不重复。

**WP04-AC14 非法 deny/ask 降级为对应动作的 Tool-wide**

- 场景：deny `Read(**/[)`、ask `Bash(git *`、deny `WebFetch(domain:*)`；随后分别对 read/ls/grep/find、bash、web_fetch 以及无关的 write 发请求。
- 验证：`crates/kiana-permissions/tests/rule_diagnostics.rs`，测试 `invalid_deny_ask_downgrade_to_action_tool_wide`。
- 通过：读类规则降级后对 read/ls/grep/find 的越界读全部 Deny（不再是 Ask）；`write` 不受读规则影响；`Bash(git *` 降级为 bash Tool-wide Ask；`domain:*` 降级为 web_fetch Tool-wide Deny；诊断 code 分别为 `invalid-glob` / `unbalanced-bracket` / `invalid-domain`，disposition 均为 `downgraded-to-tool-wide`。

**WP04-AC15 非法 allow 只丢弃、不放行**

- 场景：allow `Read(**/[)`、allow `Edit(./secret/**`、allow `WebFetch(domain:*)`；对原本会 Ask 的越界写/网络请求求值。
- 验证：`crates/kiana-permissions/tests/rule_diagnostics.rs`，测试 `invalid_allow_is_dropped_and_never_grants`。
- 通过：三条规则均 disposition `dropped`、severity `Warning`；对应请求的最终 decision 不是 Allow（保持 base Ask/Deny）；`rule_diagnostics()` 全部可读；不存在「Tool-wide allow」扩大。

**WP04-AC16 数组/对象类型错误与 decision 冲突**

- 场景：`permissions.deny = [42, null]`、`permissions.ask = [{}]`、`permissions.allow = [true]`、`permissions.rules = ["Bash"]`、`permissions.deny = [{"tool":"bash","decision":"allow"}]`、对象缺 `decision`。
- 验证：`crates/kiana-permissions/tests/rule_diagnostics.rs`，测试 `entry_type_and_decision_errors`。
- 通过：deny 数组的非字符串/对象条目 → `invalid-entry-type` + `GlobalDeny`，之后任何请求都 Deny；ask → `GlobalAsk`；allow → Dropped/Warning；`rules` 字符串 → `invalid-entry-type` + Dropped/Error（不影响其他规则）；deny 数组对象写 `decision:"allow"` → `invalid-rule-decision`，最终仍按 deny 生效（不得放行）；缺 decision 的对象按数组 decision 处理并产生诊断；以上均无 panic。

**WP04-AC17 session 与 CLI 可见性**

- 场景：项目 settings 里 `permissions.deny = ["Bash(git *"]` 启动会话；CLI `--deny "Bash(git *"` 和新增 `--ask "Read(./src/**)"`。
- 场景补充：headless 无 UI（`--print` / `-p`，非 TTY）下同一非法规则。
- 验证：`crates/kiana-session/tests/permissions_integration.rs` 新增测试 `malformed_permission_rule_is_reported`；`crates/kiana-coding-agent/tests/args.rs` 扩展 `invalid_permission_rule_is_an_error`；`crates/kiana-coding-agent/tests/permission_cli.rs` 新增进程级测试 `invalid_permission_rule_exits_1_in_print_mode`（用 `env!("CARGO_BIN_EXE_kiana")`，参照 `tests/cli_smoke.rs:92` 的启动方式，传 `--print` 与非法 `--deny`）。
- 通过：`session.settings_config_diagnostics()` 含 `permissions.deny.0` 与 `unbalanced-bracket`；CLI 非法 `--deny` 在解析阶段记 Error、进程退出码 1 且 stderr 含原规则；`--print` 下同样退出 1 且不进入审批等待（无 UI 不阻塞）；`--ask` 被解析进 `permission_ask` 并进入引擎 flags；合法 `--ask "Read(./src/**)"` 不报错；`--allow`/`--deny` 旧测试全部通过。

**WP04-AC18 面板诊断去重与展示**

- 场景：同一份含非法规则的 settings，打开权限面板；session 已有 `settings_config_diagnostics`。
- 验证：`crates/kiana-interactive/tests/permissions_dialog.rs` 新增测试 `permission_snapshot_dedupes_rule_diagnostics`。
- 通过：面板错误列表对同一 `key_path` 只出现一次；文案来自 `RuleDiagnostic::Display`（含 key_path 与 message），不再出现「Ignored malformed ...」通用文案；合法规则正常展示；`display_rule_text` 输出与引擎一致；没有重复解析导致的规则数量翻倍。

**WP04-AC19 没有静默丢弃点**

- 场景：对 AC06/AC14/AC15/AC16 的全部非法输入逐个调用公开解析入口（settings 三条数组 + rules、CLI `parse_rule_spec`、skills 封装）。
- 验证：`crates/kiana-permissions/tests/rule_diagnostics.rs`，测试 `every_invalid_rule_produces_a_diagnostic`；另跑 `rg -n "Ignored malformed" crates`（期望零命中）与 `rg -n "parse_cli_rule\(" crates --glob '*.rs'`（期望只剩 `rule_parse.rs` 薄封装、`policy.rs` 的 `apply_flags`/`settings_engine` 调用点与测试；`apply_flags`/`settings_engine` 不得再把解析结果喂给 `filter_map` 丢弃）。
- 通过：每个非法输入都得到至少 1 条诊断，且规则计数满足「Applied + Downgraded + Dropped + Global」守恒；`rg "Ignored malformed"` 零命中；CLI 覆盖路径不再用 `filter_map` 丢弃解析失败（改为先收集诊断再决定退出，`app.rs:2421-2428` 的 `apply_cli_permission_overrides` 同步改造）；严重度只有 Error/Warning 两档并符合 D9。

### C. 边界键

**WP04-AC20 blockReadsOutsideWorkingDirectories**

- 场景：Default 与 Workspace 模式下 Read 动作读工作区外 `../secret/a`、工作区内 `./src/a`；Execute 动作读工作区外（`cat ../secret/a`）与 `cat /dev/null`；先前 session 批准覆盖越界读；BypassPermissions 模式下的越界读。
- 验证：`crates/kiana-permissions/tests/boundaries.rs`，测试 `block_reads_outside_workspace_is_deny`。
- 通过：开启后 Read 越界一律 Deny（不是 Ask，谓词 `paths_strictly_within_workspace`，`/dev/null` 的 Read 不算区内）；Execute 的读路径用 `paths_within_workspace`，`/dev/null` 仍豁免；工作区内读保持原判定；session allow 不能把边界 Deny 改回 Allow；BypassPermissions 下边界 Deny 仍生效（与 Deny 规则同级，先例 `tests/permission_cli.rs::runtime_rule_decisions_still_respect_deny`）；关闭时 `security_baseline::{reads_and_writes_outside_the_workspace_are_asked, read_only_mode_denies_reads_outside_the_workspace}` 与 `read_boundary` 全部通过。

**WP04-AC21 blockWritesOutsideWorkingDirectories**

- 场景：Default/Workspace 模式下写 `../out/a`、读工作区外但写区内、bash 重定向到工作区外、`> /dev/null`、`.git/config`；BypassPermissions 下的工作区外写。
- 验证：`crates/kiana-permissions/tests/boundaries.rs`，测试 `block_writes_outside_workspace_is_deny`。
- 通过：开启后写越界 Deny——Write 动作用 `paths_inside`（`/dev/null` 不豁免），Execute 的写路径用 `paths_within_workspace`（`> /dev/null` 豁免）；读越界不因该键变 Deny（由 blockReads 管）；`.git` 路径仍走既有 Ask（若在区内）；BypassPermissions 下边界 Deny 仍生效；关闭时 `security_baseline::reads_and_writes_outside_the_workspace_are_asked` 等原测试通过。

**WP04-AC22 analysis_incomplete 与边界键**

- 场景：`analysis_incomplete == true` 的 bash 请求，分别在 blockReads=true / blockWrites=true / 两者都 false 下求值。
- 验证：`crates/kiana-permissions/tests/boundaries.rs`，测试 `incomplete_analysis_denies_when_boundary_enabled`。
- 通过：任一开关开启时 Deny（fail-closed）；两者关闭时保持既有 Ask；`reason` 含触发键名（`blockReadsOutsideWorkingDirectories` 或 `blockWritesOutsideWorkingDirectories`）与「分析不完整」语义；不会因空 paths 而误放行。

**WP04-AC23 denyInsteadOfPrompting**

- 场景：Default 模式下会 Ask 的动态 shell、写越界、`.git` Ask；已有 Allow 规则命中的简单命令；已有 Deny 规则。
- 验证：`crates/kiana-permissions/tests/boundaries.rs`，测试 `deny_instead_of_prompting_wraps_ask`。
- 通过：所有 Ask 都变 Deny，reason 含 `denyInsteadOfPrompting`；Allow 仍 Allow；Deny 仍 Deny；这些请求的 `approval_can_persist` 返回 false，且 `evaluate` 不再产出 `PermissionDecision::Ask`（调用方没有可弹出的审批）。

**WP04-AC24 边界键解析与非法值**

- 场景：camelCase 与 snake_case 六种写法；`"yes"`、`1`、`null` 等非法值；键出现在 `permissions` 之外的顶层。
- 验证：`crates/kiana-permissions/tests/boundaries.rs`，测试 `boundary_keys_parsing`。
- 通过：六种合法写法都生效；非法值产生 `invalid-boundary-value` Error 并按「开启」处理（fail-closed）；顶层同名键在本工作包不生效（留给开放问题 1），且不产生引擎错误；字段不出现在公开 `PermissionPolicy` 结构体字面量中。

### D. 兼容与健壮

**WP04-AC25 配置 schema 与旧格式兼容**

- 场景：strict 校验含 `glob` / `domain` / 三个边界键的 permissions 对象；含未知键 `{"globx": ...}` 的规则；旧的 tool/command/path/argv 规则；`allow/deny/ask` 的字符串与对象混排。
- 验证：`crates/kiana-config/tests/config_schemas.rs` 新增测试 `permission_rule_schema_accepts_glob_domain_boundaries`；`settings_permissions.rs` 的旧测试。
- 通过：新键被 schema 接受；未知字段仍产生 `UnknownField` StrictDiagnostic；旧规则不被改写；`allow/deny/ask` 的任意元素仍进入引擎统一解析；`rules` 非对象由 strict 报 InvalidType，session 按 key_path 只保留一条诊断；旧数据不需要迁移：格式版本不变，旧规则继续读；新键对旧版本是 `UnknownField`（strict fail-closed），回滚时删除新键即可；`cargo nextest run -p kiana-config` 0 failed。

**WP04-AC26 规则解析与匹配不依赖进程 cwd**

- 场景：在仓库根启动测试，engine 的 workspace root 是另一个临时目录；规则 `./src/**`、`/src/**`、`src/**`、`~/x`；请求路径分别在 workspace 内与仓库根内。
- 验证：`crates/kiana-permissions/tests/path_glob.rs`，测试 `rule_paths_do_not_follow_process_cwd`；另跑 `rg -n "current_dir" crates/kiana-permissions/src`。
- 通过：只有 workspace 内的路径匹配；仓库根下的同名路径不匹配；`rg -n "current_dir" crates/kiana-permissions/src` 零命中（改动前唯一命中 `policy.rs:790`）；engine 构造不读取环境变量或 cwd。

**WP04-AC27 有界与无 panic**

- 场景：1024/1025 字节模式、64/65 段路径、200 字符 raw、超长 URL、绝对路径请求、root 之外的路径、空相对路径、`matched_path_or_any_parents` 的边界。
- 验证：`crates/kiana-permissions/tests/path_glob.rs` 测试 `path_glob_is_bounded_and_never_panics`；`rule_diagnostics.rs` 测试 `raw_is_truncated`。
- 通过：长度边界按 D5 接受/拒绝；对 root 外路径返回「不匹配」而不是 panic；空相对路径安全；`raw` 截断到 200 字符；所有循环输入直接调用均不 panic（由测试断言保证，不以 `catch_unwind` 兜底）。

**WP04-AC28 回归、文档与依赖记录**

- 场景：全部相关 crate 的测试与文档变更。
- 验证：
  - `cargo nextest run -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent`
  - `cargo clippy -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent`
  - `cargo fmt --check -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent`
  - `rg -n "^kiana-permissions\s+->" ARCHITECTURE.md`（期望命中 `:115`，内容仍是 `kiana-core, kiana-sandbox`）
  - `rg -n "^\| (ignore|url) \|" ARCHITECTURE.md`（附录 A pin 表，期望分别命中 `ignore 0.4.33` 与 `url 2.5.8`）
- 通过：测试 0 failed（已知时序 flake 按仓库惯例重试并确认非本工作包引入）；clippy 无新增 warning；fmt check 通过且未修改文件；`docs/guide/permissions.md` 含括号语法、glob、domain、诊断、三个边界键五节；`docs/guide/settings.md` 含新键与示例；`ARCHITECTURE.md` 的内部依赖图只列内部 crate，**不因新增外部依赖改变**（`:115` 保持 `kiana-core, kiana-sandbox`）；附录 A pin 表已含 `ignore 0.4.33`、`url 2.5.8`，本工作包只核对、不改表；工作区 `Cargo.toml` 版本未改动。

### DoD（本工作包完成定义）

1. `WP04-AC01` 至 `WP04-AC28` 全部通过，且负例、兼容例、CLI/session/panel 可见性用例都在对应测试文件中。
2. `kiana-permissions` 新增的单元/集成测试全绿；`kiana-config`、`kiana-session`、`kiana-interactive`、`kiana-resources`、`kiana-coding-agent` 的既有权限相关测试零失败。
3. `cargo clippy` 六个相关 crate 无新增 warning；`cargo fmt --check` 通过且未运行 `cargo fmt` 改文件。
4. 所有原先静默丢规则的路径（`settings_engine`、`apply_flags`、`rule_from_settings_value`、CLI overrides、面板、skills）都有诊断或显式丢弃记录，`rg "Ignored malformed"` 无命中。
5. `docs/guide/permissions.md`、`docs/guide/settings.md` 已更新；`ARCHITECTURE.md` 已核对（内部依赖图不变，附录 A 已 pin `ignore`/`url`）；文档明确 `/` 与 `./` 根和 Claude 的差异、Domain 不支持通配符、边界键在 bypass 下的待定行为。
6. 没有新增依赖版本变化，只有 `ignore` / `url` 两个 workspace 已 pin 的 crate 被 `kiana-permissions` 引用；没有写入除 `/tmp/kplan/plan/WP04-permission-rules.md` 之外的规划文件。

## 任务切片

> 每个切片不超过 2 天。切片按依赖顺序执行；后一片可以先用前一片的测试桩，但不得提前实现未列的 AC。

### S1 统一解析器、Bash 三形态、别名与 display（2 d）

- **目标**：新增 `rule_parse.rs`，实现括号语法/转义/别名、Bash 三种形态、CLI 旧前缀兼容、`PermissionRule::display_text()`；`parse_cli_rule` 与会话面板的显示函数改为委托。
- **抄**：`reference_project/ClaudeCode/src/utils/permissions/permissionRuleParser.ts:21-152`；`reference_project/ClaudeCode/src/utils/permissions/shellRuleMatching.ts:43-190`。
- **自写**：`exact:` / `wildcard:` / `argv:` 的输入解析（当前只有输出、没有输入）与 `glob:actions=<a,b>:<pattern>` / `domain:<host>` 文本形态（D13）；CLI 旧前缀继续走 `parse_cli_rule` 薄封装。
- **改**：`crates/kiana-permissions/src/rule_parse.rs`（新增）；`crates/kiana-permissions/src/policy.rs`（`PermissionRule::display_text`、`parse_cli_rule` 薄封装）；`crates/kiana-session/src/panel_commands.rs:761`；`crates/kiana-interactive/src/components/permissions_dialog.rs:551`；`crates/kiana-permissions/src/lib.rs` 导出。
- **AC**：`WP04-AC01`、`WP04-AC02`、`WP04-AC03`、`WP04-AC10`。
- **前置**：无（可在 WP03 诊断类型落地前先定义 `RuleDiagnostic` 的骨架，S4 再接线）。

### S2 PathGlob、根解析与执行语义（2 d）

- **目标**：新 `path_glob.rs` 与 `PermissionRule::PathGlob`；`normalize_rule_paths` 编译 matcher 并彻底移除 cwd 回退；实现 D6/D7 的匹配与动作语义；覆盖不 panic/有界测试。
- **抄**：`reference_project/ClaudeCode/src/utils/permissions/filesystem.ts:746-1023`（不抄 `./` 归一）；`ignore-0.4.33/src/gitignore.rs:31,202-256,460-533`；`reference_project/codex/codex-rs/protocol/src/permissions.rs:1118-1207`（编译一次 + `invalid_pattern` 命中一切）。
- **改**：`crates/kiana-permissions/src/path_glob.rs`（新增）；`crates/kiana-permissions/src/policy.rs:39-134`（枚举）、`:412-530`（matches）、`:785-796`（normalize）；`crates/kiana-permissions/Cargo.toml`（`ignore`）；`crates/kiana-permissions/src/lib.rs`。
- **AC**：`WP04-AC04`、`WP04-AC05`、`WP04-AC06`、`WP04-AC11`、`WP04-AC12`、`WP04-AC26`、`WP04-AC27`。
- **前置**：S1（解析器产出 PathGlob 语法）；`ignore` 依赖已 pin（`Cargo.toml:124`）。

### S3 Domain、hosts 与 shell 网络操作（1.5 d）

- **目标**：`PermissionRule::Domain`、`PermissionRequest.hosts`、`normalize_domain_host`；从 `web_fetch` 参数与 `ShellAnalysis` 的 `VirtualOperation::WebFetch` 收集 host；实现 D8 的动作限定。
- **抄**：`reference_project/ClaudeCode/src/tools/WebFetchTool/WebFetchTool.ts:50-180`；`reference_project/codex/codex-rs/execpolicy-rules/src/rule.rs:170-222`。
- **改**：`crates/kiana-permissions/src/rule_parse.rs`（domain 解析）；`crates/kiana-permissions/src/request.rs:44-90`（hosts 字段）与 `:101-200`（填充）；`crates/kiana-permissions/src/policy.rs`（Domain 分支）；`crates/kiana-permissions/src/shell.rs`（host 导出）；`crates/kiana-session/src/memory_wiring.rs:1250`（唯一的 `PermissionRequest` 字面量补 `hosts`）；`crates/kiana-permissions/Cargo.toml`（`url`）。
- **AC**：`WP04-AC07`（含 `WP04-AC12` 的 Domain 断言）。
- **前置**：S1；WP05 提供稳定的 `ShellAnalysis` / virtual op 形状。

### S4 诊断通道、fail-closed 与 CLI `--ask`（2 d）

- **目标**：`RuleDiagnostic`、disposition、`rule_diagnostics()`；settings/CLI/overrides 全部不再静默丢弃；session `settings_config_diagnostics` 合并引擎诊断；CLI 新增 `--ask` 并在非法规则上退出 1。
- **抄**：`reference_project/gemini-cli/packages/core/src/policy/safe-regex.ts:18-64`、`policy/config.ts:65-82`（失败可见模型）；`reference_project/codex/codex-rs/execpolicy-rules/src/decision.rs:9-29`；`reference_project/codex/codex-rs/execpolicy/src/amend.rs:66-115`（校验后追加）。
- **改**：`crates/kiana-permissions/src/rule_parse.rs`（Diagnostic/Disposition）；`crates/kiana-permissions/src/policy.rs:752-761`（`PermissionFlags.ask`；全仓 9 处字面量，只有 `app.rs:2490` 与 `tests/permission_cli.rs:26` 是全字段字面量需要补 `ask`，其余 7 处用 `..Default::default()`）、`:912-1042`、`:1811-1931`；`crates/kiana-session/src/agent_session/setup.rs:128-136`、`core_init.rs:199-212`、`permissions_api.rs:305`；`crates/kiana-coding-agent/src/cli/args.rs:192-194,501-531`、`app.rs:2421-2428`；`crates/kiana-coding-agent/tests/{args,permission_cli}.rs`。
- **AC**：`WP04-AC13`、`WP04-AC14`、`WP04-AC15`、`WP04-AC16`、`WP04-AC17`、`WP04-AC19`。
- **前置**：S1-S3；WP03 的 strict 诊断/severity 通道。

### S5 三个边界键（1.5 d）

- **目标**：在 `settings_engine` 解析三个键到引擎私有字段；`evaluate` 插入边界 Deny 与 Ask→Deny 包装；实现 neutral 豁免、analysis_incomplete、会话批准不可覆盖。
- **抄**：无可抄源，自写；行为只按 `/tmp/kplan/feature-gap/22-addendum.md:61`（「权限边界细粒度设置」行）的描述与 `policy.rs:1468-1592` 的现状（ReadOnly/Workspace 的读/写/execute 分支）。
- **改**：`crates/kiana-permissions/src/policy.rs:765-773`（私有字段）、`:1186-1355`（evaluate）、`:1468-1592`（base_decision 复用谓词/插入点）、`:912-1005`（settings 解析）；`crates/kiana-permissions/src/request.rs` 不新增公开字段。
- **AC**：`WP04-AC20`、`WP04-AC21`、`WP04-AC22`、`WP04-AC23`、`WP04-AC24`。
- **前置**：S2（路径判定）、S4（诊断）；WP07 的项目信任层不覆盖边界 Deny。

### S6 schema、写回、skills 与面板（1 d）

- **目标**：schema 接受 `glob`/`domain`/边界键；写回与去重通过统一解析；skills 委托；面板错误去重。
- **抄**：`reference_project/ClaudeCode/src/utils/permissions/permissionsLoader.ts:91-296`；`reference_project/codex/codex-rs/execpolicy/src/amend.rs:66-115`；`reference_project/codex/codex-rs/config/src/permissions_toml.rs:113-119`（类型化 shape 对照）；本仓库 `crates/kiana-resources/src/skills/activation.rs:31-133`。
- **改**：`crates/kiana-config/src/settings/strict.rs:239-343`；`crates/kiana-config/src/settings/permissions.rs`；`crates/kiana-resources/src/skills/activation.rs`；`crates/kiana-interactive/src/components/permissions_dialog.rs:287-370,503-570`；`crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:330-357,444-490`。
- **AC**：`WP04-AC08`、`WP04-AC09`、`WP04-AC18`、`WP04-AC25`。
- **前置**：S1-S4；WP01 的 origin key path；WP15 的面板/命令骨架。

### S7 文档与全量回归（1 d）

- **目标**：补齐文档与依赖记录，跑六 crate 测试/clippy/fmt，清理过时注释与重复实现。
- **抄**：无可抄源，按本文件语法表与 D1-D13 写。
- **改**：`docs/guide/permissions.md`（新增括号/glob/domain/诊断/边界五节）；`docs/guide/settings.md`（新键示例）；核对 `ARCHITECTURE.md`（`:115` 内部依赖图不变、附录 A 已 pin `ignore`/`url`）；必要时 `docs/COMMON_MISTAKES.md` 补「`/` 与 `./` 根、cwd」误解。
- **AC**：`WP04-AC28`。
- **前置**：S1-S6 全部完成。

## 依赖与开放问题

| WP | 依赖性质 | 说明 |
|---|---|---|
| WP01 配置单一来源 | 硬 | `RuleDiagnostic.key_path` 需要 merge 后每个数组元素的来源 key path；WP01 未完成时只能按 merge 后的下标生成 `permissions.deny.N`，多 layer 时定位不到具体文件。 |
| WP02 CLI / headless | 硬 | `--ask` 新增 flag、`--allow/--deny` 的统一校验与退出码；headless 下非法规则必须与交互模式同样可见。 |
| WP03 配置诊断与热重载 | 硬 | `StrictDiagnostic` 的 severity/展示通道、`settings_config_diagnostics` 的合并点；WP04 的 `RuleDiagnostic` 需要挂到同一展示链路，且按 key_path 去重。 |
| WP05 shell 运行时 | 硬 | `ShellAnalysis`、`VirtualOperation::WebFetch`、`analysis_incomplete` 的产出稳定性；Domain 的 Execute 分支与边界键的 analysis_incomplete 都依赖它。 |
| WP07 项目信任 | 硬 | 未信任项目的规则不能自动 Allow；边界 Deny 不能被信任层或会话批准绕过。 |
| WP15 命令 / TUI / 权限面板 | 硬 | 面板改为消费统一诊断并去掉通用 "Ignored malformed" 文案；添加/删除规则的写回走统一校验。 |
| WP16 工具 / Web / 媒体 | 软 | `web_fetch` 的 args 形状（`url` / `urls`）决定 hosts 提取；若参数名变化，只需改 request.rs 的提取函数。 |
| WP19 doctor | 软 | `doctor` 展示规则诊断（key_path + code）；WP04 只保证引擎 API 可用，不实现 doctor 页面。 |
| WP20 集成验收 | 软 | 端到端场景：Claude 风格 settings + 非法规则 + 边界键；WP04 提供测试夹具。 |

1. **三个边界键放哪一层？** 本计划放在 `permissions` 对象内（D10）。Claude 的公开文档口径可能是顶层 settings 键；若要兼容顶层，需要在 `core_init.rs` 把顶层键并入 `permission_settings`，并在 strict schema 增加顶层字段。需产品确认是否同时接受两种位置。
2. **边界键是否穿透 BypassPermissions？** 现有 `evaluate` 在 bypass 下仍执行 Deny 规则与 virtual Deny，只有 Ask 类检查被跳过；本计划让边界 Deny 与 Deny 规则同级，因此 bypass 下也会 Deny。若产品认为显式 bypass 应完全绕过边界键，需要给插入点加 `!mode.is_bypass()` 并调整 AC20/AC21 的 bypass 用例。
3. **无法恢复的非法 deny/ask 是 GlobalDeny/GlobalAsk，还是拒绝启动？** 本计划选前者（会话仍可用，但全局收紧）；若产品更希望「配置错误直接拒绝启动」，需把 disposition 改成启动错误并调整 AC16/AC17。
4. **Domain 是否支持 `*.example.com` 子域通配？** 本计划不支持，`*` 直接 `invalid-domain` 并按 deny/ask 降级。若要支持，需要明确 `*` 只匹配一级还是任意级，并补负例（`evil-example.com` 不得匹配）。
5. **`path:` 前缀里出现 glob 元字符是否自动转 PathGlob？** 本计划不做隐式转换：`path:` 继续是路径前缀，glob 只能通过 `glob:`/括号语法表达。否则旧配置里的 `path:src/*` 语义会突然变化。
6. **`/` 根按工作区还是按 settings 来源？** 本计划固定工作区根（D5），与 Claude 的 settings-source root 不同。若要完全兼容，需要 WP01 在 merge 前按 layer 把 `/` 重写成绝对路径，代价是 origin 与写回格式都要保留来源信息。
7. **`permissions.rules` 里的字符串要不要接受为简写？** 本计划拒绝（`invalid-entry-type` + Dropped），因为 rules 没有 decision 上下文，无法安全推断是 allow 还是 deny。若历史配置确实有字符串，需要先做迁移统计。
8. **Windows 根路径范围**：本计划支持 `//C:/...` 驱动器形式，UNC `//server/share` 暂不支持（会当作主机路径但匹配行为未定义）。需要在 Windows CI 上补测后再决定。
9. **Domain Allow 与 shell 网络工具**：本计划 Domain Allow 只放行 `ActionKind::Network`，不放行 bash 里的 `curl/wget`；这与 Claude 的 WebFetch 语义一致，但用户可能期望「允许域名 = 允许所有访问该域名的工具」。需要产品确认。
10. **边界 Deny 只是权限层还是也要 sandbox 强制？** 本计划只做 `evaluate` 的 Deny；若进程已经启动，sandbox 仍需独立拦截（WP05/WP18）。两者语义要对齐，避免「权限说 Deny、sandbox 却放行」。
11. **新增 `ignore` / `url` 依赖边是否需要先更新 ARCHITECTURE 附录 A 再动代码？** 两者已在 workspace 精确 pin（`Cargo.toml:102,124`），本计划只在 `crates/kiana-permissions/Cargo.toml` 声明依赖、不改版本；`ARCHITECTURE.md` 附录 A 只核对不改表。若评审要求先走依赖审批，则 S2/S3 需要等审批。
