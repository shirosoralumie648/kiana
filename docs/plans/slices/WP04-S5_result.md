# WP04-S5 验收报告

基线 `0f40d77d110ffd3472dbce755a9f1d70a60ed488`。本切片交付为工作区改动。

## 1. 目标达成

**AC20** · `block_reads_outside_workspace_is_deny` · 通过。Default、Workspace 和 bypass 均拒绝直接越界读，理由包含规范键名。区内读放行。直接读 `/dev/null` 被拒绝，`cat /dev/null` 放行。区外 `cat` 被拒绝，会话批准不能覆盖越界拒绝。显式 Deny 及虚拟读 Deny 的原理由仍优先返回。

```rust
engine.record_session_allow(&outside_read);
assert!(engine.is_session_allowed(&outside_read));
assert!(engine.evaluate(&outside_read).is_deny());
```

**AC21** · `block_writes_outside_workspace_is_deny` · 通过。三种模式均拒绝直接越界写和直接写 `/dev/null`。Workspace 允许区内写和向 `/dev/null` 的 shell 重定向，拒绝区外重定向，区内 `.git/config` 写入依然 Ask。仅开启写边界时，Default 中区外读放行，Workspace 中读区外、写区内的混合命令仍由原有策略返回 Ask。

```rust
assert!(engine.evaluate(&inside_write).is_allow());
assert!(decision.is_ask() && decision.reason().contains("protected subdirectory"));
assert!(engine.evaluate(&neutral_redirect).is_allow());
```

**AC22** · `incomplete_analysis_denies_when_boundary_enabled` · 通过。读写路径均为空且分析不完整时，任一边界键开启即拒绝。两键开启时，理由列出两个键名及分析不完整。两键关闭时保留 Ask。

```rust
assert!(request.analysis_incomplete);
assert!(request.paths.is_empty());
assert!(request.read_paths.is_empty());
// 两键开启。
assert!(decision.reason().contains(READS_KEY));
assert!(decision.reason().contains(WRITES_KEY));
assert!(decision.reason().contains("analysis is incomplete"));
```

**AC23** · `deny_instead_of_prompting_wraps_ask` · 通过。动态 shell、区外写和 `.git/config` 写入由 Ask 改为 Deny，理由保留原 Ask 的原因。显式 Allow、Deny 保持原决策，bypass 中显式 Ask 也会改写。该键开启时，各场景均拒绝持久化批准。关闭时，普通区外写仍可持久化批准。

```rust
assert!(original.is_ask(), "{original:?}");
assert!(!decision.is_ask() && decision.is_deny());
assert!(decision.reason().contains(PROMPT_KEY));
assert!(decision.reason().contains(original.reason()));
assert!(!engine.approval_can_persist(&request));
```

**AC24** · `boundary_keys_parsing` · 通过。六种键名均可独立创建 Default 引擎，接受布尔值和大小写不敏感的布尔字符串。camelCase 优先，只有命中的非法值出诊断。非法值按开启处理，原值按字符截断至 200，三条诊断按读、写、询问顺序返回。还覆盖显式 `false`、整层 `off`、嵌套输入和三字段策略字面量。

```rust
assert_eq!(diagnostics.len(), 3, "{diagnostics:#?}");
assert_eq!(diagnostic.code, "invalid-boundary-value");
assert_eq!(diagnostic.severity, RuleSeverity::Error);
assert_eq!(diagnostic.disposition, RuleDisposition::Dropped);
assert_eq!(diagnostic.key_path, format!("permissions.{key}"));
assert_eq!(diagnostic.raw, raw);
```

## 2. 改动清单

行号按交付文件计。工作区原有的其他改动保留。

| 文件 | 位置 | 新增 / 删除 | 改动 |
| --- | --- | ---: | --- |
| `crates/kiana-permissions/src/policy.rs` | 970–975、1008–1010、1330、1356–1365、1382–1386、1649–1667、1714–1719、1845–1886、1918–1921、1943–2006 | +152 / −1 | 增加三个私有开关及默认值，解析六种拼写并诊断非法值，接入边界 Deny、Ask 改写和持久化早退。 |
| `crates/kiana-permissions/tests/boundaries.rs` | 1–313。AC20 至 AC24 分别为 26–62、64–103、105–138、140–193、195–313 | +313 / 0 | 新增五个集成测试。 |
| `docs/plans/slices/WP04-S5_result.md` | 1–103 | +103 / 0 | 记录验收、验证输出与后续范围。 |

## 3. 验证输出

Rust 命令使用 `RUSTC_WRAPPER=` 和 `CARGO_TARGET_DIR=/data/cargo-target`。

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `cargo check -p kiana-permissions -p kiana-session -p kiana-coding-agent --tests` | 0 | 首轮检查覆盖三个 crate，``Finished `dev` profile [unoptimized + debuginfo] target(s) in 44.68s``。最终测试文件落地后复跑，``Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.91s``。 |
| `cargo nextest run -p kiana-permissions` | 0 | `Starting 257 tests across 13 binaries`，五个新增测试均为 `PASS`。汇总见下方。 |
| `cargo fmt --check -p kiana-permissions` | 0 | 无格式差异。 |
| `git diff -- Cargo.lock` | 0 | 无差异。 |
| `git status --porcelain -- crates/kiana-permissions` | 0 | 见下方。 |

```text
Summary [   0.254s] 257 tests run: 257 passed, 0 skipped
```

```text
 M crates/kiana-permissions/src/policy.rs
?? crates/kiana-permissions/tests/boundaries.rs
```

## 4. 与任务书的偏差

- AC22 的空路径夹具用 `echo $KIANA_WP04_BOUNDARY_DYNAMIC`。现有 `extract_read_paths` 特意保留 `$HOME`，所以 `echo $HOME` 的读路径集合非空。普通变量展开保留 `analysis_incomplete == true`，并让两个路径集合均为空。测试同时保留 `echo $HOME` 双键开启时的拒绝断言。

## 5. 未做/偏离

- 开放问题 1 保留待定。会话将 `settings.get("permissions")` 传给引擎，顶层同名键兼容涉及配置并入和 schema，超出本切片。
- 开放问题 2 按 D10 落地并验证了 bypass 下的边界 Deny。最终产品口径仍列为开放问题。
- 开放问题 10 的进程运行期边界由 WP05/WP18 跟进。本切片验证权限决策层。
- 开放问题 3–9 和 11 沿用计划范围，涉及非法规则恢复、Domain、路径语法与平台、规则简写、依赖审批。本切片未开展这些事项。

## 6. 风险

- 开关开启时，分析不完整的 Execute 即使没有识别出任何路径也会拒绝。中性设备路径豁免仅适用于 Execute。Deny 规则和虚拟操作 Deny 优先于边界 Deny，会话批准晚于边界 Deny。
- 启用状态保存在引擎私有字段，旧 `PermissionPolicy` 字面量仍可构造。非法值用 `Dropped` 表示原值被丢弃，实际开关按开启处理。没有禁用 bypass 的强制键生效时，`mode: "off"` 会关闭整层权限，边界诊断也随引擎丢弃。
- S6 需要让 strict schema 接受六种拼写和布尔字符串，确保同一键路径去重时保留实际命中拼写及非法值的生效含义。
- S7 文档和全量回归需要明确 `denyInsteadOfPrompting` 的作用域为 `PermissionEngine::evaluate`。会话层的 MCP 注解可以在引擎返回 Allow 后独立生成 Ask。运行时沙箱的边界仍由其自身执行。
