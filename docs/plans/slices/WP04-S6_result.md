# WP04-S6 验收报告

交付基线为 `a3b89121e30e834515efcd97b9cba33716806b10`。本切片以工作区改动交付。

## 1. 目标达成

**AC08 · settings 往返与写回**

- `glob_and_domain_rule_roundtrip` 通过。校验 glob 和 domain 的规范字段、键序及展示文本。每次追加都比对 `stringify_pretty` 的磁盘字节，最后验证无尾换行、重复追加字节不变、从实际文件重载后六条规则顺序及等价性，以及 glob 和 domain 的展示文本往返无诊断。旧 `tool`、`command`、`path`、`argv` 写回形态一并校验。
- `failed_write_leaves_original_intact` 通过。将父目录设为 `0o555` 后，验证追加返回错误，恢复目录权限后逐字节比对原始文件内容。本次运行实际执行了只读断言。

```rust
assert_eq!(text, stringify_pretty(&expected, 2));
assert_eq!(reloaded_text, text);
assert_eq!(reloaded_engine.policy().rules, rules);
assert!(outcome.diagnostics.is_empty());
assert_eq!(outcome.rule, Some(original));
assert!(result.is_err());
assert_eq!(
    std::fs::read_to_string(&path).expect("read local settings"),
    original
);
```

**AC09 · skills 解析统一**

- `allowed_tools_use_unified_parser` 通过。校验 `CommandPrefix`、读写 `PathGlob` 和 `Domain` 的映射，并校验两个拒绝样例留在 `invalid`。同一写入请求在没有激活时返回 Ask，激活后在 `src/**` 内返回 Allow，路径在该 glob 之外时仍返回 Ask。

```rust
assert_eq!(parsed.rules.len(), 4);
assert_eq!(parsed.invalid, vec!["Task(**)", "Read(../secret/**)"]);
assert!(evaluate_with_activations(&engine, &activations, &request, now).is_allow());
assert!(evaluate_with_activations(&engine, &activations, &outside_glob, now).is_ask());
```

**AC18 · 面板诊断去重与展示**

- `permission_snapshot_dedupes_rule_diagnostics` 通过。校验两层混排配置归因为同一条规则，文本简写与对象等价，面板展示规范的 `glob:actions=read:./src/**`。两个错误分别保留 `permissions.rules.0`、`permissions.allow.0`，均使用首层的 `User settings:` 前缀及引擎诊断文案。

```rust
assert_eq!(snapshot.rules.len(), 1);
assert_eq!(
    snapshot.rules[0].scopes,
    vec![PermissionRuleScope::User, PermissionRuleScope::Project]
);
assert_eq!(snapshot.errors.len(), 2);
```

**AC25 · strict schema 与旧格式兼容**

- `permission_rule_schema_accepts_glob_domain_boundaries` 通过。校验 glob、domain、旧工具规则及六个边界键无诊断并保留输入数据。`globx` 产生单条 `UnknownField`，非数组 `rules` 和数值边界键各产生单条 `InvalidType`，均有准确键路径。字符串 `"yes"` 通过 strict 层的类型校验。
- 既有测试 `committed_schema_equals_generated` 通过。发布文件和生成结果逐字节一致。

```rust
assert!(diagnostics.is_empty(), "{diagnostics:?}");
assert_eq!(value, serde_json::from_str::<Value>(text).unwrap());
assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
assert_eq!(diagnostics[0].kind, kind);
assert_eq!(diagnostics[0].key_path, key_path);
```

## 2. 改动清单

行号按交付文件计。工作区原有的其他改动保留。

| 文件 | 位置 | 新增 / 删除 | 改动 |
| --- | --- | ---: | --- |
| `crates/kiana-config/src/settings/strict.rs` | 561–578、605–612 | +20 / 0 | 规则 schema 定义 glob/domain，strict 入口添加六个边界键。 |
| `crates/kiana-config/src/settings/schema_meta.rs` | 13–16、96–117 | +3 / −10 | 发布入口复用规则 schema，strict 入口使用专用权限 schema。 |
| `crates/kiana-config/tests/settings_permissions.rs` | 6–17、336–471 | +143 / −1 | 增加实际文件往返、去重和拒写保留原字节的测试。 |
| `crates/kiana-config/tests/config_schemas.rs` | 17–30、920–970 | +56 / 0 | 增加 strict schema 正例和类型、未知字段诊断测试。 |
| `crates/kiana-permissions/src/policy.rs` | 1093–1116 | +24 / 0 | 增加外部规则的 glob 编译入口。 |
| `crates/kiana-resources/src/skills/activation.rs` | 1–62、192–216、231–247 | +23 / −84 | 复用统一解析器，激活匹配前编译路径规则并更新语法说明。 |
| `crates/kiana-resources/tests/skills_extended.rs` | 10、29、276–346 | +73 / 0 | 增加统一解析及工作区内 glob 激活测试。 |
| `crates/kiana-interactive/src/components/permissions_dialog.rs` | 70–80、275–373、487–533 | +46 / −57 | 逐数组调用引擎，按键路径去重诊断，收集规则的配置作用域。 |
| `crates/kiana-interactive/tests/permissions_dialog.rs` | 41、1283–1341 | +60 / −1 | 增加混排条目归因、展示和跨层诊断测试。 |
| `docs/plans/slices/WP04-S6_result.md` | 1–138 | +138 / 0 | 记录验收、命令输出、偏差和范围。 |

## 3. 验证输出

Rust 命令使用 `RUSTC_WRAPPER=` 和 `CARGO_TARGET_DIR=/data/cargo-target`。最终 check 和常规缓存重建将构建并发设为 1。重建遇到 `No space left on device (os error 28)`，全量复跑通过 `CARGO_BUILD_BUILD_DIR` 将中间产物放到 `/tmp` 的独立目录。

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `cargo check -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive --tests` | 0 | 最终版本 `Finished`，35.30s。 |
| `cargo nextest run -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive` | 100 | 首轮有 25 个失败，含已修正的 AC18 诊断前缀和 24 个因沙箱权限失败的既有测试。 |
| 同一 nextest 命令加 `--no-run` | 101 | 修正后在常规缓存重建，`libkiana_interactive` 归档时报磁盘空间不足。 |
| 同一 nextest 全量命令，临时构建目录 | 100 | 编译成功，145 个测试二进制。2,713 个测试通过，24 个既有测试因沙箱权限失败，1 个跳过。 |
| `cargo fmt --check -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive` | 0 | 无格式差异。 |
| `git diff -- Cargo.lock` | 0 | 无差异。 |
| `git status --porcelain -- schemas crates/kiana-config crates/kiana-permissions crates/kiana-resources crates/kiana-interactive` | 0 | 仅列出改动清单中的九个 Rust 文件。 |
| `git diff --check` | 0 | 无空白错误。 |

首轮与复跑的 nextest 汇总如下。

```text
Summary [ 190.851s] 2737 tests run: 2712 passed (1 slow), 25 failed, 1 skipped
Summary [ 170.399s] 2737 tests run: 2713 passed (1 slow), 24 failed, 1 skipped
```

复跑中五个新增测试和发布 schema 逐字节校验均为 `PASS`。两轮的既有失败均涉及同一批测试。`kiana-config` 的 21 项和 `kiana-resources` 的 2 项在创建本地测试服务时返回 `PermissionDenied`。`bash_command_runs_and_clears_bash_mode` 的 `bwrap` 后端无法创建 `NETLINK_ROUTE` socket。独立运行的 Python socket 探针也在创建 socket 时得到 `Operation not permitted`，退出码 1。两轮各有一个慢用例并最终通过。既有测试和沙箱配置未作变更。

以非 root 身份加 `--nocapture` 单跑 `failed_write_leaves_original_intact`，退出码 0。探针确认目录不可写，实际执行了拒写和原文件字节保留断言。

指定范围内的工作树状态如下。没有 `schemas/` 条目，`Cargo.toml` 与 `Cargo.lock` 也无差异。

```text
 M crates/kiana-config/src/settings/schema_meta.rs
 M crates/kiana-config/src/settings/strict.rs
 M crates/kiana-config/tests/config_schemas.rs
 M crates/kiana-config/tests/settings_permissions.rs
 M crates/kiana-interactive/src/components/permissions_dialog.rs
 M crates/kiana-interactive/tests/permissions_dialog.rs
 M crates/kiana-permissions/src/policy.rs
 M crates/kiana-resources/src/skills/activation.rs
 M crates/kiana-resources/tests/skills_extended.rs
```

## 4. 与任务书的偏差

- AC09 的计划原文把 `Read(**)` 当作非法样例。模式通过 `parse_glob` 的词法检查，`compile` 也接受，所以它是合法规则。本切片用 `Task(**)` 和 `Read(../secret/**)` 验证 Dropped，未加入特判。
- 六个边界键只进 strict schema。managed policy 的严格校验接受这六个键及布尔或字符串类型，发布入口沿用原字段集合，确保 `schemas/` 和生成字节保持稳定。
- 技能激活规则绕过引擎构造流程。直接进入激活的 `PathGlob` 缺少 matcher，无法命中路径。本切片添加 `PermissionEngine::compile_rule_globs`，由 `SkillActivationSet::allows` 在匹配前调用。
- 任务书的格式化示例直接使用 `scope.label()`。现有标签为小写的 `user`、`project`、`local` 等，新诊断前缀将首字母大写以匹配要求的 `User settings:` 文案。数组形状错误和面板其他位置继续使用原标签。
- AC08 初始文本用 `allow` 数组提供 Allow 决策。现有解析器对 `rules` 数组要求带 `decision` 的规则对象，任务书的裸字符串夹具会被拒绝。实际写入和重载都经过 `permissions.rules`，旧相对路径前缀在重载时按工作区解析为绝对路径。计划列出的 `settings_roundtrip_preserves_data` 在基线的 `tests/path_glob.rs` 中不存在，本切片由同一个 AC08 往返测试覆盖对应断言，并按任务书新增五个测试。
- `crates/kiana-config/src/settings/permissions.rs` 复用原有原子写回及去重实现，零改动。`crates/kiana-interactive/src/interactive_mode/commands/permissions.rs` 继续使用签名保持一致的两个单项解析 helper，零改动。

## 5. 未做/偏离

- MCP 注解后的会话审批、Domain 运行时匹配逻辑以及 `allow/deny/ask` 之外的 settings 归并沿用既有实现。本切片没有新增这些路径的验证。
- 混排数组的对象条目可以在面板展示和归因。命令层现有删除逻辑仅扫描 `allow/deny/ask` 中的字符串，原数组里的对象条目无法通过该删除分支移除。
- S7 的用户文档和六 crate 全量回归留在后续切片。

## 6. 风险

- 面板诊断仅按 `key_path` 去重。不同层在同一数组索引出现不同错误时也只显示首条诊断及首层作用域前缀。非数组的 `rules` 仍会跳过该层的三个简写数组。
- glob 编译使用引擎首个工作区根和 home，并把编译失败缓存为无效 matcher。已编译规则会跳过后续编译，依赖会话内工作区根及 home 保持稳定。技能激活仅在引擎返回 Ask 时参与，显式拒绝仍优先。
- 统一解析后，`Bash(git status)` 是精确命令，`Bash(git status:*)` 才使用命令前缀。S7 文档应说明这一兼容性变化，以及 `Read(**)` 的合法性、边界键的 strict 类型校验和引擎值校验的区别。
