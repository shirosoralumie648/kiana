# WP04-S6：glob / domain / 边界键的统一解析、写回与展示

【上一切片已提交（全 hash）：a3b89121e30e834515efcd97b9cba33716806b10 feat(permissions): enforce workspace boundary keys (WP04-S5)】

## 目标

实现 `docs/plans/plan/WP04-permission-rules.md` 的 WP04-AC08、AC09、AC18、AC25：

1. **strict schema**：`permissions.rules` 的条目接受 `glob` 与 `domain` 字段；`permissions` 接受
   六个边界键（camelCase + snake_case，布尔或字符串）。
2. **发布 schema 字节不变**：把 glob/domain 从 `schema_meta.rs` 的手工插入移进
   `permission_rule_schema()` 本体；边界键只进 strict schema，不进发布 schema
   （`schemas/` 零改动，`committed_schema_equals_generated` 必须通过）。
3. **skills 统一解析**：`allowed-tools` 委托 `parse_rule_spec(spec, Allow)`，删除 `activation.rs`
   里自写的括号切分；`SkillActivationSet::allows` 在匹配前编译激活规则里的 PathGlob。
4. **面板统一解析**：`rules` / `allow` / `deny` / `ask` 四个数组各自一次性交给引擎解析；诊断按
   `key_path` 跨层去重、文案用 `RuleDiagnostic::Display`；删除三处 "Ignored malformed"。
5. **五个新测试**：`glob_and_domain_rule_roundtrip`、`failed_write_leaves_original_intact`、
   `allowed_tools_use_unified_parser`、`permission_snapshot_dedupes_rule_diagnostics`、
   `permission_rule_schema_accepts_glob_domain_boundaries`。

## 现状事实（工作区 = HEAD `a3b8912`，已逐条核实）

### strict / 发布 schema

- `crates/kiana-config/src/settings/strict.rs:587` `pub(super) fn permission_rule_schema() -> FieldSchema`
  目前字段：`tool` / `command` / `path` / `argv` / `actions` / `pattern` / `decision` / `reason` /
  `exact` / `wildcard` / `approved` / `origin`。**没有 `glob` / `domain`。**
- `strict.rs:512` `pub(super) fn permissions_schema(rule: FieldSchema) -> FieldSchema`；
  `rules` 是 `FieldSchema::array(rule)`，`allow`/`deny`/`ask` 是 `FieldSchema::array(FieldSchema::any())`
  （数组元素不做 strict 校验）。
- `FieldSchema` 的 `fields: BTreeMap<String, FieldSchema>`、`kind`、`items`、`allow_unknown` 都是
  `pub`（`strict.rs:333-342`）；`FieldSchema::string()`（:361）、`FieldSchema::string_or_bool()`（:396，
  `FieldKind::StringOrBool`，接受任意字符串与布尔）、`FieldSchema::object(...)`（:433）。
- `crates/kiana-config/src/settings/schema_meta.rs:96-107`：`input_schema()` 的
  `SchemaFieldKind::Permissions` 分支手工 `let mut rule = permission_rule_schema(); rule.fields.insert("glob", ...); rule.fields.insert("domain", ...); permissions_schema(rule)`。
- `schema_meta.rs:118`：`strict_schema()` 的 Permissions 分支是 `permissions_schema(permission_rule_schema())`。
- `crates/kiana-config/tests/settings_schema_publish.rs:165-170` 断言发布 schema
  `permissions.rules.items.properties.{glob,domain}.type == "string"`；
  `committed_schema_equals_generated` 把 `schemas/settings.schema.json` 与生成结果**逐字节**比较；
  `strict_schema_keys_equal_published_properties` 只比较**顶层**键集合。
- 因此：glob/domain 移进 `permission_rule_schema()` 后发布字节不变（BTreeMap 排序），
  而 strict 自动获得 glob/domain；边界键只能用单独的 `strict_permissions_schema()` 加，
  **不得**进 `input_schema`（否则发布字节变化、`schemas/` 又不可改）。

### 引擎解析现状（`crates/kiana-permissions/src/policy.rs`）

- `settings_engine`（:1252）对 `("rules", None), ("allow", Some(Allow)), ("deny", Some(Deny)),
  ("ask", Some(Ask))` 四键逐项调用 `rule_from_settings_value_with_diagnostics(entry, context, key_path)`；
  每项 key_path 为 `permissions.<key>.<index>`；非数组时用 `invalid_rule_entry`，key_path 为
  `permissions.<key>`。
- `rule_from_settings_value_with_diagnostics`（:2379 起）**已支持对象字段**
  `argv` / `glob` / `domain` / `tool` / `command` / `path` / `pattern`；缺可识别字段 → Error 诊断；
  `rules` 条目既无 `decision` 也无数组上下文 → `invalid-rule-decision`（Dropped）。
- `has_array_config` 只要 `allow`/`deny`/`ask` 任一键存在就创建引擎（即使解析后规则为空），
  因此 `{"allow": [42]}` 仍返回引擎并带 1 条诊断。
- `rule_diagnostics()`（:1493）返回 `parse_diagnostics` + `glob_diagnostics` 的克隆 `Vec<RuleDiagnostic>`。
- `PermissionEngine` 字段：`policy: RwLock<PermissionPolicy>`、`glob_home: Option<PathBuf>`、
  `glob_diagnostics: Mutex<Vec<RuleDiagnostic>>`、`parse_diagnostics`、`rule_keys` 等；
  `underlying_rule`（:1086）与 `compile_rule_paths`（:1093）是私有函数，`compile` / `GlobRoots` /
  `CompiledGlob` 已在文件顶部导入；`PathGlobPattern::is_unparsed()` / `set_compiled()` 是
  `pub(crate)`。
- `SkillActivationSet::allows`（`activation.rs:261`）现在直接 `rule.matches(request)`；但激活规则由
  `parse_allowed_tools` 构造，**不经过 `PermissionEngine::build`**，其 `PathGlobPattern` 的
  `compiled` 为 `None`，`matches_path` 永远返回 `false`——`Read(...)`/`Edit(...)` 类激活实际从未生效。
  本切片必须修掉（见「语义口径 3」）。

### 统一解析器的映射（已确证，测试按此断言）

`parse_rule_spec` / `parse_tool_content`（`rule_parse.rs`）：

| 文本 | 结果 |
|---|---|
| `Bash(git status:*)` | `CommandPrefix { tokens: ["git", "status"], Allow }`（`:*` 后缀 → `bash_rule` 前缀分支） |
| `Read(./src/**)` | `PathGlob { pattern.source() == "./src/**", actions() == [Read], Allow }` |
| `Edit(src/**)` | `PathGlob { pattern.source() == "src/**", actions() == [Write], Allow }` |
| `WebFetch(domain:example.com)` | `Domain { host: "example.com", Allow }` |
| `Task(**)` | `unknown-tool-content`，Allow 下 `recover` → `(None, Dropped)` → 进 `invalid` |
| `Read(../secret/**)` | `..` 段 → `parse_glob` Err → Allow 下 `(None, Dropped)` → 进 `invalid` |

- `parse_rule_spec` 的 `recover` 语义：`(Allow, _) → (None, Dropped)`；`(Ask|Deny, Some(tool)) →
  (Tool(tool), DowngradedToToolWide)`；`(Ask|Deny, None) → (Tool("*"), DowngradedToGlobal)`。
- `PathGlobPattern` 的 `PartialEq` 只比 `source`/`root`/`anchored`/`pattern`/`actions`，**不含编译结果**。
- **计划 AC09 偏差（必须记录）**：计划原文用「非法 `Read(**)`」作样例，但 `parse_glob` 只做词法检查
  （长度/空/`!`/`#`/`\`/段数/`..`），`**` 全部通过；`compile` 也接受（gitignore 行 `**` 非空）。
  `Read(**)` 是**合法**规则，不是 Dropped。本切片用 `Task(**)` 与 `Read(../secret/**)` 作为
  Dropped 样例，**不要为 `Read(**)` 加特判**。

### 面板现状（`crates/kiana-interactive/src/components/permissions_dialog.rs`）

- `build`（:287 起）第 1 步是 `let mut layer_rules: Vec<(PermissionRuleScope, Value, PermissionRule)>`；
  `rules` 数组逐项 `parse_settings_rule_value`，失败推 `"Ignored malformed {scope} rule: {raw}"`；
  `allow`/`deny`/`ask` 只接受字符串（非字符串推 `"Ignored malformed {scope} {key} entry: {item}"`），
  文本走 `parse_shorthand_rule_value`，失败推 `"Ignored malformed {scope} {key} rule: {text}"`。
  `rules` 非数组时 `continue`，**跳过本层的 allow/deny/ask**（保留此行为）。
- 形状错误两条保留：`permissions in {scope} settings must be a JSON object`、
  `permissions.rules in {scope} settings must be an array`，以及
  `permissions.{key} in {scope} settings must be an array`。
- `parse_settings_rule_value`（:503，`pub`）与 `parse_shorthand_rule_value`（:523，`pub(crate)`）都用
  临时引擎取 `policy().rules`，`len == 1` 才 `pop()`。
  `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:444-490` 依赖这两个 helper，
  **签名不变则无需改动**。
- `layer_rules` 的 raw 元素从未被使用；第 2 步归因只读 `parsed`。
- imports（:76-84）当前为 `kiana_permissions::{PermissionEngine, PermissionFlags, PermissionMode,
  PermissionRule, RuleDecision, parse_cli_rule}`。

### 写回现状（`crates/kiana-config/src/settings/permissions.rs`）

- `append_permission_rule`（:110）→ `update_permissions_file`（:91）：`reject_symlink` 文件与父目录 →
  `create_dir_all(parent)` → `acquire_lock_sync_with_retry(path)`（:102）→ `read_root_or_empty` →
  `permissions` 为 null 时置 `{}` → changed 时 `kiana_json::js_object::stringify_pretty(&root, 2)`
  （**无尾换行**）+ `storage::write_settings_atomic`。
- 父目录只读时锁文件创建失败 → `Err`，且不会进入写盘分支。
- `append_rule_to_permissions`（:131）去重后 push（同一规则值追加两次只留一份）。

### 既有测试兼容性（已逐条核实，必须原样通过）

- `crates/kiana-interactive/tests/permissions_dialog.rs:1252` `snapshot_build_records_malformed_rules`：
  输入 `{"rules":[{"tool":"read"}], "allow":[42], "addDirs":"not-an-array"}`，断言
  `errors.len() == 2`。统一解析后 `{"tool":"read"}` → `permissions.rules.0`（invalid-rule-decision）、
  `42` → `permissions.allow.0`（invalid-entry-type），仍 2 条。
- `crates/kiana-resources/tests/skills_extended.rs::allowed_tools_parse_into_precise_permission_rules` 与
  `expired_activation_no_longer_allows`：请求都是精确命令 `git status`；`Bash(git status)` 由
  CommandPrefix 变 ExactCommand 后仍命中；`parsed.rules.len() == 4`、
  `parsed.invalid == ["Bash(broken"]` 不变。
- `settings_schema_publish.rs` 全部断言在发布字节不变时通过。

## 语义口径（必须严格按此实现）

### 1. strict schema 与发布 schema

`strict.rs`：

```rust
pub(super) fn permission_rule_schema() -> FieldSchema {
    FieldSchema::object([
        // ...既有字段顺序不变...
        ("glob", FieldSchema::string()),
        ("domain", FieldSchema::string()),
        // ...其余既有字段...
    ])
}

/// strict 校验专用的 `permissions` schema：发布 schema 不宣告边界键（`schemas/` 不可改、
/// 字节必须稳定），但 managed policy 的严格校验要认识它们，否则合法配置会被判 unknown-field。
pub(super) fn strict_permissions_schema() -> FieldSchema {
    let mut schema = permissions_schema(permission_rule_schema());
    for key in [
        "blockReadsOutsideWorkingDirectories",
        "block_reads_outside_working_directories",
        "blockWritesOutsideWorkingDirectories",
        "block_writes_outside_working_directories",
        "denyInsteadOfPrompting",
        "deny_instead_of_prompting",
    ] {
        schema
            .fields
            .insert(key.to_owned(), FieldSchema::string_or_bool());
    }
    schema
}
```

`schema_meta.rs`：

- `input_schema()` 的 Permissions 分支简化为 `permissions_schema(permission_rule_schema())`
  （删除手工 `insert`；发布 JSON 的 `properties` 由 BTreeMap 排序，字节不变）。
- `strict_schema()` 的 Permissions 分支改为 `strict_permissions_schema()`。
- import 行同步（`strict_permissions_schema`）。

`permissions_schema()` 本身**不改**（除 `rules` 已由 `permission_rule_schema()` 携带 glob/domain 外）。

### 2. `activation.rs` 统一解析

- 删除 `parse_allowed_tool`（:60-110）与 `path_rule`（:111-133）。
- `parse_allowed_tools` 改为：

```rust
pub fn parse_allowed_tools(specs: &[String]) -> ParsedAllowedTools {
    let mut parsed = ParsedAllowedTools::default();
    for spec in specs {
        let outcome = parse_rule_spec(spec.trim(), RuleDecision::Allow);
        match outcome.rule {
            Some(rule) => parsed.rules.push(rule),
            None => parsed.invalid.push(spec.clone()),
        }
    }
    parsed
}
```

- import 增加 `parse_rule_spec`；`ActionKind` 若不再使用则从 import 中删除（`cargo clippy` 不得告警）。
- 更新模块文档与 `parse_allowed_tools` 文档：说明与设置/CLI 共用 `parse_rule_spec`；语法对照表改为
  `Bash(git status:*)` → 命令前缀、`Bash(git status)` → 精确命令、`Read(src/**)` / `Edit(src/**)` →
  路径 glob、`WebFetch(domain:example.com)` → 域名、`Read` / `mcp__docs__search` / `*` → 工具名；
  解析失败进入 `invalid`，**不会**退化成宽泛规则。

### 3. `PermissionEngine::compile_rule_globs`

在 `policy.rs` 的 `impl PermissionEngine` 中新增（只加这一处）：

```rust
    /// 为外部构造的规则（技能激活等）编译路径 glob。
    ///
    /// 引擎构造时只编译策略里已有的规则；激活规则在匹配前必须补一次编译，
    /// 否则 `PathGlobPattern` 的 matcher 为空，永远匹配不上。
    pub fn compile_rule_globs(&self, rules: &mut [PermissionRule]) {
        let policy = self
            .policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let roots = GlobRoots {
            workspace_root: policy.workspace_roots.first().map(PathBuf::as_path),
            home: self.glob_home.as_deref(),
        };
        for rule in rules {
            if let PermissionRule::PathGlob { pattern, .. } = Self::underlying_rule(rule)
                && pattern.is_unparsed()
            {
                pattern.set_compiled(compile(pattern, &roots).unwrap_or_else(|_| CompiledGlob::invalid()));
            }
        }
    }
```

- 编译失败 → `CompiledGlob::invalid()`（该条永不匹配，fail-closed），**不**推诊断。
- 已编译（`!is_unparsed()`）的规则跳过；会话内工作区根不变，无需重复编译。

`SkillActivationSet::allows` 改签名：

```rust
    pub fn allows(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        now: DateTime<Utc>,
    ) -> Option<String> {
        let mut guard = self.lock();
        for activation in guard
            .iter_mut()
            .filter(|activation| activation.is_active_at(now))
        {
            engine.compile_rule_globs(&mut activation.permission_rules);
            if activation
                .permission_rules
                .iter()
                .any(|rule| rule.decision() == RuleDecision::Allow && rule.matches(request))
            {
                return Some(activation.skill_name.clone());
            }
        }
        None
    }
```

`evaluate_with_activations` 的调用改为 `activations.allows(engine, request, now)`。
`allows` 的文档补一句「匹配前先编译 PathGlob」。

### 4. `permissions_dialog.rs` 统一解析与去重

新增私有 helper（放在两个既有 parse helper 附近）：

```rust
/// 把一个 `permissions.<key>` 数组整体交给引擎解析。
///
/// 逐项建引擎会丢掉「同层后续条目影响前一条」的上下文，也让诊断 key_path 难以稳定；
/// 整数组一次解析得到与启动路径完全一致的规则与诊断（key_path 形如
/// `permissions.<key>.<index>`）。
fn parse_permission_array(
    key: &str,
    items: &[Value],
    cwd: &Path,
) -> (Vec<PermissionRule>, Vec<kiana_permissions::RuleDiagnostic>) {
    let settings = Value::Object(Map::from_iter([(
        key.to_string(),
        Value::Array(items.to_vec()),
    )]));
    let Some(engine) = PermissionEngine::from_settings_and_flags(
        cwd,
        Some(&settings),
        &PermissionFlags::default(),
    ) else {
        return (Vec::new(), Vec::new());
    };
    (engine.policy().rules, engine.rule_diagnostics())
}
```

两个既有 helper 委托它（**签名不变**）：

```rust
pub fn parse_settings_rule_value(raw: &Value, cwd: &Path) -> Option<PermissionRule> {
    let (mut rules, _) = parse_permission_array("rules", std::slice::from_ref(raw), cwd);
    if rules.len() == 1 { rules.pop() } else { None }
}

pub(crate) fn parse_shorthand_rule_value(
    text: &str,
    decision: RuleDecision,
    cwd: &Path,
) -> Option<PermissionRule> {
    let key = match decision { /* 既有映射不变 */ };
    let (mut rules, _) = parse_permission_array(key, &[Value::String(text.to_string())], cwd);
    if rules.len() == 1 { rules.pop() } else { None }
}
```

`build` 第 1 步改写：

```rust
        let mut layer_rules: Vec<(PermissionRuleScope, PermissionRule)> = Vec::new();
        // 同一份配置可能出现在多层（User/Project/Local）；诊断按 key_path 只报一次，
        // 否则同一条坏规则会随层数重复。
        let mut seen_diagnostics: HashSet<String> = HashSet::new();
        for layer in &layers {
            // ...permissions 判空与形状错误两条保持原样...
            if let Some(value) = object.get("rules") {
                let Some(items) = value.as_array() else {
                    errors.push(format!(
                        "permissions.rules in {} settings must be an array",
                        layer.scope.label()
                    ));
                    continue;
                };
                let (parsed, diagnostics) = parse_permission_array("rules", items, &cwd);
                layer_rules.extend(parsed.into_iter().map(|rule| (layer.scope, rule)));
                for diagnostic in diagnostics {
                    if seen_diagnostics.insert(diagnostic.key_path.clone()) {
                        errors.push(format!("{} settings: {}", layer.scope.label(), diagnostic));
                    }
                }
            }
            for key in ["allow", "deny", "ask"] {
                // ...判空与形状错误保持原样...
                let (parsed, diagnostics) = parse_permission_array(key, items, &cwd);
                layer_rules.extend(parsed.into_iter().map(|rule| (layer.scope, rule)));
                for diagnostic in diagnostics {
                    if seen_diagnostics.insert(diagnostic.key_path.clone()) {
                        errors.push(format!("{} settings: {}", layer.scope.label(), diagnostic));
                    }
                }
            }
        }
```

- 删除三处 `"Ignored malformed ..."`。
- 保留：`permissions ... must be a JSON object`、`permissions.rules ... must be an array`（并 `continue`
  跳过本层 allow/deny/ask）、`permissions.{key} ... must be an array`。
- 归因循环改为 `for (scope, parsed) in &layer_rules { if parsed == &rule && ... }`。
- imports 增加 `std::collections::HashSet` 与 `RuleDiagnostic`（放进既有 `kiana_permissions` 花括号组）。
- 注意：`allow`/`deny`/`ask` 数组里的**对象**条目现在也进统一解析（AC25 的「字符串与对象混排」）；
  不再要求 `item.as_str()`。

### 5. 写回（零改动）

`crates/kiana-config/src/settings/permissions.rs` **不需要改**：`append_permission_rule` 只 push 调用方给的
`Value`，`to_settings_value()` 的键序由 `json!` 插入序 + `stringify_pretty` 稳定输出。
`crates/kiana-interactive/src/interactive_mode/commands/permissions.rs` 也**不需要改**（两个 helper 签名不变）。
如编译或测试强制要求改动，必须在 result 第 4 节说明原因。

## AC 与测试

### AC08 · `crates/kiana-config/tests/settings_permissions.rs`

新增导入（按需）：`append_permission_rule`、`kiana_permissions::{PermissionEngine, PermissionFlags,
PermissionRule, RuleDecision}`、`kiana_json::js_object::stringify_pretty`、`serde_json::{Value, json}`。

**测试 1：`glob_and_domain_rule_roundtrip`**

1. `let workspace = tempfile::tempdir()`，`cwd = workspace.path()`。
2. 引擎解析 `{"rules": ["Read(./src/**)", "WebFetch(domain:example.com)"]}`（`PermissionFlags::default()`），
   取 `rules = engine.policy().rules`，断言 `len == 2`。
3. `let glob_value = rules[0].to_settings_value();`
   - 键序（`glob_value.as_object().unwrap().keys().collect::<Vec<_>>()`）== `["glob", "actions", "decision"]`；
   - `glob == "./src/**"`、`actions == json!(["read"])`、`decision == "allow"`；
   - `rules[0].display_text() == "glob:actions=read:./src/**"`。
4. `let domain_value = rules[1].to_settings_value();`
   - 键序 == `["domain", "decision"]`；`domain == "example.com"`、`decision == "allow"`；
   - `display_text() == "domain:example.com"`。
5. 旧规则四条（直接构造，不经文本）：
   `PermissionRule::tool("read", Allow)`、`PermissionRule::command(vec!["git".into(), "status".into()], Allow)`、
   一个 `PathPrefix { prefix: PathBuf::from("generated"), actions: None, .. }`、
   `ExactArgv { argv: vec!["ls".into(), "-la".into()], decision: Allow, reason: None }`。
   各自 `to_settings_value()` 的顶层键分别含 `tool` / `command` / `path` / `argv`。
6. `let path = cwd.join("settings.json");`
   依次 `append_permission_rule(&path, &glob_value)`、`domain_value`、四条旧规则值；
   每次读文件文本 `text`，最后一次断言
   `text == stringify_pretty(&json!({"permissions": {"rules": [glob_value, domain_value, tool_value, command_value, path_value, argv_value]}}), 2)`
   （**无尾换行**，键序 `permissions` → `rules`）。
7. 再 `append_permission_rule(&path, &glob_value)` 一次；断言文件文本与上一步**逐字节相同**（去重）。
8. 用同一路径重载引擎：`PermissionEngine::from_settings_and_flags(cwd, Some(&json!({"rules": [六个 value]})), ...)`，
   断言 `policy().rules == rules`（`PartialEq`，顺序一致）。
9. `display_text` 往返：对 `parse_rule_spec("Read(./src/**)", Allow).rule` 与
   `parse_rule_spec("WebFetch(domain:example.com)", Allow).rule`，各取 `display_text()` 再
   `parse_rule_spec(&text, Allow)`，断言 `outcome.diagnostics.is_empty()` 且 `outcome.rule == Some(original)`。

**测试 2：`failed_write_leaves_original_intact`（`#[cfg(unix)]`）**

```rust
#[cfg(unix)]
#[test]
fn failed_write_leaves_original_intact() {
    use std::os::unix::fs::PermissionsExt;
    // 目录 0o555 只对非 root 生效；root / DAC override 下探测写成功即跳过，
    // 不制造假阴性。
    ...
}
```

- 建 `tempdir/.kiana/`，写 `settings.local.json`（合法 JSON、多行文本 `original`）。
- `chmod 0o555` 父目录后写探针文件：成功 → 恢复 `0o755` 并 `return`（报告中记录 skip）。
- 否则调 `append_permission_rule(&path, &json!({"tool": "read", "decision": "allow"}))`：
  - 返回 `Err`；
  - 无论成功失败都恢复 `0o755`；
  - `std::fs::read_to_string(&path) == original`（原字节不变）。

### AC09 · `crates/kiana-resources/tests/skills_extended.rs`

新增测试 `allowed_tools_use_unified_parser`：

1. `let parsed = parse_allowed_tools(&["Bash(git status:*)", "Read(./src/**)", "Edit(src/**)",
   "WebFetch(domain:example.com)", "Task(**)", "Read(../secret/**)"].map(String::from));`
2. `parsed.rules.len() == 4`；`parsed.invalid == vec!["Task(**)", "Read(../secret/**)"]`。
3. 逐条 `matches!`：
   - `CommandPrefix { tokens, .. }` 且 `tokens == &["git", "status"]`；
   - `PathGlob { pattern, .. }` 且 `pattern.source() == "./src/**"`、
     `pattern.actions() == [ActionKind::Read].as_slice()`；
   - `PathGlob { pattern, .. }` 且 `pattern.source() == "src/**"`、
     `pattern.actions() == [ActionKind::Write].as_slice()`；
   - `Domain { host, .. }` 且 `host == "example.com"`。
4. 激活行为（这是本轮修复的核心）：
   - `tempdir` 作 workspace root；`engine = PermissionEngine::new(PermissionPolicy::new(Default, root))`；
   - `request = PermissionRequest::from_tool_call("edit", &json!({"path": root.join("src/lib.rs").to_string_lossy()}), root)`；
   - 无激活：`engine.evaluate(&request).is_ask()` 且 `evaluate_with_activations(...).is_ask()`；
   - 用 `parse_allowed_tools(&["Edit(src/**)".into()])` 的规则构造 `SkillActivation`
     （字段字面量与既有测试同形，`skill_name: "edit-src"`）并 `activate`；
   - `evaluate_with_activations(&engine, &activations, &request, now).is_allow()`；
   - 同引擎、`root.join("other/x.rs")` 的 `edit` 请求仍 `is_ask()`。
5. 模块文档已更新（人工核对，无测试断言）。

### AC18 · `crates/kiana-interactive/tests/permissions_dialog.rs`

新增测试 `permission_snapshot_dedupes_rule_diagnostics`：

1. `cwd = PathBuf::from("/repo")`；`good = json!({"glob": "./src/**", "actions": ["read"], "decision": "allow"})`；
   `permissions = json!({"rules": [{"tool": "read"}], "allow": ["Read(../secret/**)", good]})`。
2. 两个层（`User`、`Project`）使用同一 `permissions` 的克隆。
3. `expected_rule = parse_settings_rule_value(&good, &cwd).expect("glob rule")`；
   `policy_rules: vec![expected_rule]`，`workspace_roots: Vec::new()`，`errors: Vec::new()`，其余同既有测试。
4. 断言：
   - `snapshot.rules.len() == 1`（不因两层重复而翻倍）；
   - `snapshot.rules[0].scopes == vec![PermissionRuleScope::User, PermissionRuleScope::Project]`；
   - `snapshot.errors.len() == 2`（`permissions.rules.0` 与 `permissions.allow.0` 各一次）；
   - 任意 error 都不含 `"Ignored malformed"`；
   - 存在 error 含 `"permissions.rules.0"`，存在 error 含 `"permissions.allow.0"`；
   - 文案形状为 `"User settings: permissions.rules.0: ..."`（可断言前缀 `"User settings: permissions."`）。

### AC25 · `crates/kiana-config/tests/config_schemas.rs`

新增测试 `permission_rule_schema_accepts_glob_domain_boundaries`，文件内进口
`kiana_config::settings::strict::{parse_strict_settings, strict_settings_schema, StrictDiagnosticKind}`
（若 `StrictDiagnosticKind` 已由既有测试导入则复用）。

1. **合法全量**：文本含
   - `rules`: `{"glob": "./src/**", "actions": ["read"], "decision": "allow"}`、
     `{"domain": "example.com", "decision": "deny", "reason": "no network"}`、
     `{"tool": "read", "decision": "allow"}`；
   - 六个边界键：`true`、`"false"`、`false`、`"true"`、`false`、`"false"`（camel + snake 各三）。
   `parse_strict_settings(...)` 成功、`diagnostics.is_empty()`、返回的 `value` 与
   `serde_json::from_str::<Value>(text)` **全等**（旧规则不被改写）。
2. **未知键**：`{"permissions": {"rules": [{"glob": "./src/**", "globx": true, "decision": "allow"}]}}`
   → 恰 1 条 `UnknownField`，`key_path == "permissions.rules.0.globx"`。
3. **rules 非数组**：`{"permissions": {"rules": "nope"}}` → `InvalidType`，`key_path == "permissions.rules"`。
4. **边界键类型**：`{"permissions": {"blockReadsOutsideWorkingDirectories": 1}}` → `InvalidType`，
   `key_path == "permissions.blockReadsOutsideWorkingDirectories"`。
5. **字符串布尔合法**：`{"permissions": {"blockReadsOutsideWorkingDirectories": "yes"}}` →
   `diagnostics.is_empty()`（strict 只认类型；引擎层 fail-closed 由 S5 覆盖）。
6. 发布 schema 不动：不新增对 `schemas/` 的任何断言或改动。

## 不得触碰

- `crates/kiana-config/src/settings/permissions.rs`、`crates/kiana-interactive/src/interactive_mode/commands/permissions.rs`、
  `crates/kiana-permissions/src/rule_parse.rs`、`path_glob.rs`、`request.rs`、`base_decision`、
  `PermissionPolicy` 字段、`settings_engine` 的解析逻辑。
- `schemas/` 目录（**零改动**）、`Cargo.toml` / `Cargo.lock`（零改动）。
- 既有测试文件中的既有测试与断言：不得删除、弱化或 `#[ignore]`；只允许在文件中**新增**测试与 import。
- `docs/plans/` 既有文件（只新建本切片 result 报告）。

## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖，`Cargo.toml` / `Cargo.lock` 必须零改动；
   新增测试只用既有 dev-dependencies（`tempfile`、`serde_json`、`chrono`、`insta` 等）。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`；若报告差异，手动按风格修正。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；既有测试只允许在同一文件的
   **新增**测试与导入，不得改动既有测试体。
5. **`schemas/` 零改动**：发布 schema 的生成字节必须与提交文件逐字节一致
   （`settings_schema_publish.rs::committed_schema_equals_generated` 必须通过）。
6. **不得改**：`crates/kiana-config/src/settings/permissions.rs`、
   `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs`（除非编译/测试强制，
   且必须在报告第 4 节说明）、`crates/kiana-permissions/src/rule_parse.rs`、
   `path_glob.rs`、`request.rs`、`settings_engine` 的解析逻辑、`PermissionPolicy` 字段、
   `CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`reference_project/`。
7. **测试不得调用 `std::env::set_var`**，不得在 `ENV_LOCK` 之外改动进程环境变量。
8. **JSON 序列化**：写入磁盘的字节必须走 `kiana_json::js_object::stringify_pretty`
   （本切片只读断言，不新增写盘代码）；不得用 `serde_json` 的 `to_string_pretty` 写盘。
9. **只改触点文件**：
   - `crates/kiana-config/src/settings/strict.rs`（`permission_rule_schema` 加 glob/domain；
     新增 `strict_permissions_schema`）；
   - `crates/kiana-config/src/settings/schema_meta.rs`（两处 Permissions 分支与 import）；
   - `crates/kiana-resources/src/skills/activation.rs`（统一解析、`allows` 签名与编译、
     模块/函数文档）；
   - `crates/kiana-permissions/src/policy.rs`（**仅新增** `compile_rule_globs`）；
   - `crates/kiana-interactive/src/components/permissions_dialog.rs`（数组解析 helper、
     build 第 1 步、imports）；
   - 测试：`crates/kiana-config/tests/settings_permissions.rs`、
     `crates/kiana-config/tests/config_schemas.rs`、
     `crates/kiana-permissions/tests/path_glob.rs`、
     `crates/kiana-resources/tests/skills_extended.rs`、
     `crates/kiana-interactive/tests/permissions_dialog.rs`；
   - `docs/plans/slices/WP04-S6_result.md`（新建，结果报告）。
   不得顺手重构、重命名、格式化无关代码；`git diff --stat` 应只出现上述文件。
10. **注释用简体中文**，写清「为什么」而非复述代码；对外文案（reason / 诊断消息）按
    任务书给定形状，英文 reason 前缀与中文诊断消息不混用。
11. **测试门禁**：`cargo nextest run -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive`
    必须全绿（既有测试 + 新 5 项），
    `cargo check -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive --tests`
    必须通过。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive --tests
cargo nextest run -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive
cargo fmt --check -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive
git diff -- Cargo.lock
git status --porcelain -- schemas crates/kiana-config crates/kiana-permissions crates/kiana-resources crates/kiana-interactive
```

已知环境限制（不要试图修复、不要因此修改测试）：全量 `nextest` 的时序 flake 与 daemon 依赖
不在本切片范围内；若个别既有测试偶发失败，重跑一次确认，并在报告中如实记录。

## 报告要求（写入 `docs/plans/slices/WP04-S6_result.md`）

六节，简体中文：

1. **目标达成**：AC08 / AC09 / AC18 / AC25 逐条说明测试名、关键断言与通过情况（贴关键断言片段）。
2. **改动清单**：文件、位置（行号区间）、增删行数、改动内容。
3. **验证输出**：上面每条命令的退出码与关键输出（nextest 的
   `Summary ... N tests run: N passed`；`git status` 应显示 `schemas` 无改动）。
4. **与任务书的偏差**：必须记录以下三项（若实际实现与任务书不同，再补充）：
   - AC09 的 `Read(**)` 偏差：计划原文把它当非法样例，但 `parse_glob` 只做词法检查、
     `compile` 也接受，`Read(**)` 是合法规则；本切片改用 `Task(**)` 与
     `Read(../secret/**)` 作为 Dropped 样例，未加特判。
   - 边界键只进 strict schema、不进发布 schema：`schemas/` 不可改且发布字节必须稳定，
     所以 `input_schema` 不宣告六个边界键；managed policy 的 strict 校验认识它们。
   - PathGlob 激活从未生效的既有缺陷：激活规则不经过引擎构造、matcher 未编译；
     本切片新增 `PermissionEngine::compile_rule_globs` 并在 `allows` 中调用。
   - `crates/kiana-config/src/settings/permissions.rs` 与
     `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs` 零改动的说明
     （两个 helper 签名不变）。
5. **未做/偏离**：明确列出本切片未覆盖的范围（例如 MCP 注解、Domain 运行时匹配、
   `allow/deny/ask` 之外的 settings 归并）。
6. **风险**：语义边界、兼容性、后续切片（S7 文档与全量回归）需注意的点；特别是
   面板诊断去重只按 `key_path`（不同层同一 key_path 只报第一层的 scope 前缀）。

任务书的语义口径优先于你的个人判断；若实现中发现问题书内部矛盾，选择更保守
（更 fail-closed）的一种并在报告第 4 节记录。
