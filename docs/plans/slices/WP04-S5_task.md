# WP04-S5：三个边界键（工作区边界 Deny 与 Ask→Deny）

【上一切片已提交（全 hash）：feat(permissions): report rule diagnostics and add CLI --ask (WP04-S4)】

## 目标

实现 `docs/plans/plan/WP04-permission-rules.md` 的 WP04-AC20 – WP04-AC24：

1. `settings_engine` 解析 `permissions.blockReadsOutsideWorkingDirectories`、
   `permissions.blockWritesOutsideWorkingDirectories`、`permissions.denyInsteadOfPrompting`
   （camelCase 与 snake_case 都接受，共六种写法），写进 `PermissionEngine` 的**私有字段**；
2. `evaluate` 在 Deny 规则 / virtual operation Deny 之后、`.git`/`.kiana` Ask 之前插入
   「边界 Deny」；
3. `denyInsteadOfPrompting` 在 `evaluate` 返回前把所有 `Ask` 改写成 `Deny`；
4. 非法值产生 `invalid-boundary-value` Error 诊断并按「开启」处理（fail-closed）；
5. 新建 `crates/kiana-permissions/tests/boundaries.rs`，五个测试逐条覆盖 AC20–AC24。

## 现状事实（工作区 = HEAD `0f40d77`，已核实）

- `crates/kiana-permissions/src/policy.rs:844` `PermissionPolicy` 只有
  `mode` / `workspace_roots` / `rules` 三个公开字段。**本切片不得给它加字段**：
  D10 要求边界键放引擎私有字段，公开字面量不变。
- `policy.rs:958` `PermissionEngine` 现有字段：`policy`、`session_allow`、`glob_home`、
  `glob_diagnostics`、`parse_diagnostics`、`rule_keys`、`bypass_disabled`。
- `policy.rs:978` `fn build(policy, parse_diagnostics, rule_keys) -> Self` 是唯一构造入口
  （`PermissionEngine::new` 与 `settings_engine` 都走它）。
- `policy.rs:1244` `fn settings_engine(cwd, settings) -> Option<Option<Self>>`；
  `:1346-1351` 的 `has_boundary_keys` 目前**只列了 3 个 camelCase 键**，只写 snake_case
  边界键的配置会被当成空配置（`settings_engine` 返回 `None`，键完全不生效）。
- `policy.rs:1632` `pub fn evaluate(&self, request)` 当前顺序：
  catastrophic → Deny 规则 → virtual operation Deny → `.git`/`.kiana` Ask →
  approved Allow → session allow → Ask 规则 → virtual Ask → shell 不可信 Ask →
  Allow 规则 → `base_decision`。
  **边界 Deny 的插入点：virtual operation Deny 块之后、`.git`/`.kiana` Ask 之前。**
- `policy.rs:1834` `approval_can_persist`：bypass/read-only 直接 `true`，其余拒绝
  受保护子目录的 Ask 持久化。
- 谓词：`policy.rs:1903` `paths_within_workspace`（中性路径豁免，空集合为真）、
  `policy.rs:1911` `paths_strictly_within_workspace`（无豁免，空集合为真）、
  `request.rs:371` `PermissionRequest::paths_inside`（**非空**且全部在区内）。
- `policy.rs:2143` `synthesized_diagnostic(code, message, severity, disposition, raw, key_path)`
  会把 `raw` 按字符截到 200；`stringify_js_value` 来自 `kiana_core::json`（文件顶部已导入）。
- 诊断类型 `RuleDiagnostic` / `RuleSeverity` / `RuleDisposition` 已在本文件导入。

## 语义口径（D10，必须严格按此实现）

### 1. 私有字段

`PermissionEngine` 增加三个私有字段（`#[derive(Debug)]` 无需改）：

```rust
    /// `permissions.blockReadsOutsideWorkingDirectories`：读越界直接 Deny。
    block_reads_outside_workspace: bool,
    /// `permissions.blockWritesOutsideWorkingDirectories`：写越界直接 Deny。
    block_writes_outside_workspace: bool,
    /// `permissions.denyInsteadOfPrompting`：所有 Ask 改写为 Deny。
    deny_instead_of_prompting: bool,
```

`build` 里初始化为 `false`（`PermissionEngine::new` 不改变既有行为）；
`settings_engine` 在 `Self::build(...)` 之后按解析结果赋值。**不要改 `PermissionPolicy`，
不要给 `PermissionRequest` 加字段。**

### 2. 边界判定（只读、同步、无新锁）

边界 Deny 与 Deny 规则同级：**在 `BypassPermissions` 下仍生效**（不要加
`mode.is_bypass()` 守卫，也不要在 bypass 时跳过）。按动作取谓词：

| 动作 | `blockReadsOutsideWorkingDirectories` 检查 | `blockWritesOutsideWorkingDirectories` 检查 |
|---|---|---|
| `ActionKind::Read` | `request.analysis_incomplete \|\| !paths_strictly_within_workspace(&request.paths, roots)` | 不检查 |
| `ActionKind::Write` | 不检查 | `request.analysis_incomplete \|\| !request.paths_inside(roots)` |
| `ActionKind::Execute` | `request.analysis_incomplete \|\| !paths_within_workspace(&request.read_paths, roots)` | `request.analysis_incomplete \|\| !paths_within_workspace(&request.paths, roots)` |
| 其它动作 | 不检查 | 不检查 |

要点：

- `/dev/null` 等中性路径只在 Execute 上豁免（`paths_within_workspace` 的既有语义）；
  Read 用严格谓词、Write 用 `paths_inside`，都不豁免。
- `analysis_incomplete` 必须**显式**参与判定：空 `paths` / `read_paths` 对
  `paths_within_workspace` 是真空为真，不显式检查就会误放行（AC22）。
- 边界 Deny 先于 session allow / approved Allow / Ask 规则，所以会话批准不能覆盖它。
- 两个键同时开启时按上表各自独立判定；`Execute` 可能同时命中两个键。

### 3. 理由文本（测试按子串断言）

触发的键名统一用 canonical camelCase 写进 reason。固定形状：

```text
Permission denied: {names} {is|are} enabled and {detail}.
```

- `names`：`permissions.blockReadsOutsideWorkingDirectories`（或 writes、或两者用
  ` and ` 连接，两个都带 `permissions.` 前缀）；
- `detail`：`request.analysis_incomplete` 为真时用
  `the request analysis is incomplete, so its paths cannot be proven to stay inside the workspace`，
  否则用 `the request touches paths outside the workspace`。

因此测试可以断言：reason 含键名；`analysis_incomplete` 场景还含 `analysis is incomplete`。

### 4. `denyInsteadOfPrompting`

把现有 `evaluate` 的函数体原样改名为私有 `fn evaluate_with_boundaries(...)`，新增公开包装：

```rust
    /// 评估一次请求。
    ///
    /// `permissions.denyInsteadOfPrompting` 开启时，任何 `Ask` 都会在返回前改写成
    /// `Deny`：调用方没有可弹出的审批，`approval_can_persist` 也一并拒绝持久化。
    pub fn evaluate(&self, request: &PermissionRequest) -> PermissionDecision {
        let decision = self.evaluate_with_boundaries(request);
        if !self.deny_instead_of_prompting {
            return decision;
        }
        match decision {
            PermissionDecision::Ask { reason, .. } => PermissionDecision::Deny {
                reason: format!(
                    "Permission denied: permissions.denyInsteadOfPrompting converts prompts into denials (the request would have asked: {reason})."
                ),
            },
            decision => decision,
        }
    }
```

- `Allow` 仍 `Allow`，`Deny` 仍 `Deny`；bypass 模式同样生效（bypass 下只有 Ask 规则等
  仍会产出 `Ask`）。
- `approval_can_persist` 开头加：`if self.deny_instead_of_prompting { return false; }`
  （注释说明「所有 Ask 都已变成 Deny，没有可持久化的批准入口」）。
- `evaluate_with_boundaries` 内部只在 virtual operation Deny 块之后插入：

```rust
        if let Some(reason) = self.boundary_denial(&policy, request) {
            return PermissionDecision::Deny { reason };
        }
```

其余判定顺序、文案、返回点**一律不动**。

### 5. `settings_engine` 解析与诊断

- 在 `object` 取出后、规则循环之后（`parse_diagnostics` 已可写）调用一次边界解析，
  结果保存在局部 `BoundarySettings`；`Self::build(...)` 之后赋给三个字段。
- 每个键：camelCase 优先，其次 snake_case（同一原则同 `mode`/`defaultMode`）。
  只读取命中的那个拼写；另一个拼写即使非法也不报错。
- 合法值：JSON `true` / `false`，以及大小写不敏感的字符串 `"true"` / `"false"`
  （与 `disableBypassPermissionsMode` 接受字符串形态的先例一致）。
- 其它任何值（`"yes"`、`1`、`null`、数组、对象……）：
  - 追加 **1 条**诊断：`code == "invalid-boundary-value"`、`severity == RuleSeverity::Error`、
    `disposition == RuleDisposition::Dropped`、`raw == stringify_js_value(该值)`（由
    `synthesized_diagnostic` 截 200）、`key_path == "permissions.<命中的键名>"`；
  - **按开启处理**（fail-closed）。消息用中文，例如
    `"边界键必须是布尔值 true/false；非法值按开启处理（fail-closed）"`。
- `has_boundary_keys` 的键列表扩成六种写法（camelCase + snake_case × 3），
  仅按 `contains_key` 判断存在性（`false` 也算「写了配置」）。
- `mode: "off"` 且无 `disableBypassPermissionsMode` 时仍返回 `Some(None)`（整层关闭），
  边界解析诊断随引擎一起丢弃——保持既有语义，不为边界键破例。

## AC 与测试（新建 `crates/kiana-permissions/tests/boundaries.rs`）

测试脚手架建议：

```rust
use std::path::Path;

use kiana_permissions::{
    PermissionEngine, PermissionFlags, PermissionMode, PermissionPolicy, PermissionRequest,
    RuleDisposition, RuleSeverity,
};
use serde_json::{Value, json};

fn engine_with(settings: Value, cwd: &Path) -> PermissionEngine {
    PermissionEngine::from_settings_and_flags(cwd, Some(&settings), &PermissionFlags::default())
        .expect("permission engine")
}

fn read_request(tool: &str, cwd: &Path, target: &Path) -> PermissionRequest {
    PermissionRequest::from_tool_call(tool, &json!({"path": target.to_string_lossy()}), cwd)
}

fn bash_request(cwd: &Path, command: &str) -> PermissionRequest {
    PermissionRequest::from_tool_call("bash", &json!({"command": command}), cwd)
}
```

每个测试用两个 `tempfile::tempdir()`：`workspace`（引擎 cwd 与 roots）与 `outside`
（区外路径），不要依赖 `std::env::temp_dir()` 下的固定文件名。

### AC20：`block_reads_outside_workspace_is_deny`

`blockReadsOutsideWorkingDirectories: true`：

- Default 与 Workspace 两种模式下，`read` 读 `outside` 路径 → `is_deny()`，reason 含
  `blockReadsOutsideWorkingDirectories`；`read` 读 `workspace/src/a` → `is_allow()`。
- `read` 读 `/dev/null` → `is_deny()`（Read 用严格谓词，中性路径不豁免）。
- Workspace 模式下 `bash` `cat <outside>/a` → `is_deny()`；`cat /dev/null` → `is_allow()`
  （Execute 的读路径豁免中性路径，其余全在区内）。
- session 批准不能覆盖：对区外读请求先 `engine.record_session_allow(&request)`，
  再 `evaluate` → 仍 `is_deny()`。
- `{"mode": "bypass", "blockReadsOutsideWorkingDirectories": true}`：区外读 → `is_deny()`。

### AC21：`block_writes_outside_workspace_is_deny`

`blockWritesOutsideWorkingDirectories: true`：

- Default 与 Workspace 模式下 `write` 写 `outside/a` → `is_deny()`，reason 含
  `blockWritesOutsideWorkingDirectories`；写 `workspace/src/a`（Workspace 模式）→ `is_allow()`。
- `write` 目标 `/dev/null` → `is_deny()`（`paths_inside` 不豁免）。
- `write` 目标 `workspace/.git/config`（Workspace 模式）→ 仍 `is_ask()`，reason 含
  `protected subdirectory`（边界先放行区内路径，`.git` Ask 保持原样）。
- Workspace 模式下 `bash` `echo x > <outside>/a` → `is_deny()`；
  `echo x > /dev/null` → `is_allow()`（Execute 的写路径豁免中性路径）。
- 读越界不因该键变 Deny：只开 writes 的 Default 引擎，`read` 读 `outside/a` → `is_allow()`
  （Default 模式读的既有判定）。
- `{"mode": "bypass", "blockWritesOutsideWorkingDirectories": true}`：区外写 → `is_deny()`。

### AC22：`incomplete_analysis_denies_when_boundary_enabled`

用 `bash_request(cwd, "echo $HOME")`（变量展开 → `analysis_incomplete == true`；
先断言 `request.analysis_incomplete`、`request.paths.is_empty()`、
`request.read_paths.is_empty()`）：

- `{"mode": "default", "blockReadsOutsideWorkingDirectories": true}` → `is_deny()`，
  reason 含 `blockReadsOutsideWorkingDirectories` 与 `analysis is incomplete`；
- `{"mode": "default", "blockWritesOutsideWorkingDirectories": true}` → `is_deny()`，
  reason 含 `blockWritesOutsideWorkingDirectories` 与 `analysis is incomplete`；
- 两者都关闭（`{"mode": "default"}`）→ `is_ask()`（既有 Ask 行为）；
- 两个都开启时 → `is_deny()`，reason 同时含两个键名。

### AC23：`deny_instead_of_prompting_wraps_ask`

Default 模式 + `denyInsteadOfPrompting: true`：

- 动态 shell（`echo $HOME`）、区外 `write`、`workspace/.git/config` 写：三者在关掉该键时
  都是 `is_ask()`，开启后都是 `is_deny()`，reason 含 `denyInsteadOfPrompting`；
- Allow 规则仍 Allow：settings 同时带 `"allow": ["tool:bash"]`，`echo hi` →
  `is_allow()`（reason 可断言含 `Allowed by rule`）；
- Deny 规则仍 Deny：settings 同时带 `"deny": ["tool:bash"]`，`echo hi` → `is_deny()`；
- 对上述所有请求 `approval_can_persist(&request) == false`；同配置去掉该键时，
  普通区外写请求的 `approval_can_persist` 为 `true`（既有行为不回退）；
- 遍历所有场景断言 `!engine.evaluate(&request).is_ask()`。

### AC24：`boundary_keys_parsing`

1. **六种合法写法**：对
   `blockReadsOutsideWorkingDirectories` / `block_reads_outside_working_directories`、
   `blockWritesOutsideWorkingDirectories` / `block_writes_outside_working_directories`、
   `denyInsteadOfPrompting` / `deny_instead_of_prompting` 逐个用
   `json!({key: true})` 建引擎（无 `mode`，应得到 Default 引擎）并断言对应行为：
   reads 键 → 区外读 Deny；writes 键 → 区外写 Deny；deny 键 → 动态 shell Deny（原为 Ask）。
   每个合法配置 `rule_diagnostics()` 为空。
2. **`false` 关闭**：`{"block_reads_outside_working_directories": false}` →
   `from_settings_and_flags` 仍返回引擎（写了配置），区外读在 Default 下 `is_allow()`；
   `{"deny_instead_of_prompting": false}` → 动态 shell `is_ask()`。
3. **非法值 fail-closed**：settings 为
   `{"blockReadsOutsideWorkingDirectories": "yes", "blockWritesOutsideWorkingDirectories": 1, "denyInsteadOfPrompting": null}`：
   - 引擎存在（无 `mode` 也要创建），`policy().rules.is_empty()`；
   - `rule_diagnostics()` 恰好 3 条，顺序 reads、writes、deny；
   - 逐条：`code == "invalid-boundary-value"`、`severity == RuleSeverity::Error`、
     `disposition == RuleDisposition::Dropped`、`key_path == "permissions.<键名>"`、
     `raw` 非空；
   - 行为 fail-closed：区外读 Deny、区外写 Deny、动态 shell Deny。
4. **只写边界键也启用引擎**：`PermissionEngine::configuration_disables(cwd, Some(&json!({"block_reads_outside_working_directories": true}))) == false`。
5. **`permissions` 之外的同名键不生效**：会话层只把
   `settings.get("permissions")` 交给引擎（`setup.rs:61`、`core_init.rs:208`），顶层键
   本来就到不了引擎。用
   `json!({"mode": "default", "permissions": {"blockReadsOutsideWorkingDirectories": true}})`
   建引擎，断言区外读 `is_allow()`，且 `rule_diagnostics()` 中没有
   `invalid-boundary-value`。测试注释里说明：并入顶层键属于开放问题 1，本工作包不做。
6. **公开字面量不变**：用
   `PermissionPolicy { mode: PermissionMode::Default, workspace_roots: vec![...], rules: Vec::new() }`
   构造字面量并 `PermissionEngine::new(...)`；该构造能编译即证明没有新增公开字段。

## 实现口径（代码形状）

边界解析建议（放在 `settings_engine` 上方或邻近辅助函数处）：

```rust
/// `permissions` 里的三个边界键；camelCase 优先于 snake_case。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct BoundarySettings {
    block_reads_outside_workspace: bool,
    block_writes_outside_workspace: bool,
    deny_instead_of_prompting: bool,
}

fn boundary_settings(
    object: &serde_json::Map<String, serde_json::Value>,
    diagnostics: &mut Vec<RuleDiagnostic>,
) -> BoundarySettings {
    BoundarySettings {
        block_reads_outside_workspace: boundary_flag(
            object,
            "blockReadsOutsideWorkingDirectories",
            "block_reads_outside_working_directories",
            diagnostics,
        ),
        block_writes_outside_workspace: boundary_flag(
            object,
            "blockWritesOutsideWorkingDirectories",
            "block_writes_outside_working_directories",
            diagnostics,
        ),
        deny_instead_of_prompting: boundary_flag(
            object,
            "denyInsteadOfPrompting",
            "deny_instead_of_prompting",
            diagnostics,
        ),
    }
}

fn boundary_flag(
    object: &serde_json::Map<String, serde_json::Value>,
    camel: &str,
    snake: &str,
    diagnostics: &mut Vec<RuleDiagnostic>,
) -> bool {
    let Some(key) = [camel, snake]
        .into_iter()
        .find(|key| object.contains_key(*key))
    else {
        return false;
    };
    let value = object.get(key).expect("key exists");
    match boundary_value(value) {
        Some(value) => value,
        None => {
            // 非法值 fail-closed：按开启处理，同时让配置错误可见。
            diagnostics.push(synthesized_diagnostic(
                "invalid-boundary-value",
                "边界键必须是布尔值 true/false；非法值按开启处理（fail-closed）",
                RuleSeverity::Error,
                RuleDisposition::Dropped,
                &stringify_js_value(value),
                &format!("permissions.{key}"),
            ));
            true
        }
    }
}

fn boundary_value(value: &serde_json::Value) -> Option<bool> {
    match value {
        serde_json::Value::Bool(value) => Some(*value),
        serde_json::Value::String(text) => {
            if text.eq_ignore_ascii_case("true") {
                Some(true)
            } else if text.eq_ignore_ascii_case("false") {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}
```

`settings_engine` 里的接线顺序：

1. 规则循环结束后 `let boundary = boundary_settings(object, &mut parse_diagnostics);`
2. `off` / `mode` / `has_boundary_keys`（六种写法）判定；
3. `let mut engine = Self::build(policy, parse_diagnostics, rule_keys);`
4. 把 `boundary` 三个字段赋给 `engine`，返回 `Some(Some(engine))`。

`evaluate_with_boundaries` 的插入位置（逐字）：

```rust
        if let Some(reason) = virtual_operation_rule(&policy, request, RuleDecision::Deny) {
            return PermissionDecision::Deny { reason };
        }

        // 边界键：显式拒绝与 Deny 规则同级，bypass 下也生效；先于会话批准与
        // `.git`/`.kiana` Ask，因此「总是允许」不能把它改回 Ask/Allow。
        if let Some(reason) = self.boundary_denial(&policy, request) {
            return PermissionDecision::Deny { reason };
        }
```

## 不得触碰

- `PermissionPolicy` 公开字段、`PermissionRequest` 字段、`base_decision`、`paths_*` 谓词、
  `approval_can_persist` 的既有分支（只允许在开头加 `deny_instead_of_prompting` 早退）。
- `crates/kiana-permissions/tests/` 下既有文件（`security_baseline.rs`、`read_boundary.rs`、
  `rule_diagnostics.rs`、`rule_parse.rs`、`path_glob.rs` 等）零改动，必须原样通过。
- `policy.rs` 内既有 `#[cfg(test)]` 单测零改动。
- 其它 crate、`Cargo.*`、`docs/plans/` 的既有文件（只新建本切片的 result 报告）。

## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖，`Cargo.toml` / `Cargo.lock` 必须零改动；
   新增测试只用既有 dev-dependencies（`tempfile`、`serde_json`）。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`；若报告差异，手动按风格修正。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；既有测试文件零改动。
5. **不得改**：`crates/kiana-permissions/src/request.rs`、`parse_rule.rs`、
   `base_decision`、`paths_within_workspace`、`paths_strictly_within_workspace`、
   `PermissionPolicy` 字段、任何其它 crate、`CLAUDE.md`、`ARCHITECTURE.md`、
   `docs/implementation/`、`schemas/`、`reference_project/`。
6. **测试不得调用 `std::env::set_var`**，不得在 `ENV_LOCK` 之外改动进程环境变量。
7. **JSON 序列化**：写入诊断 `raw` 的值必须走 `kiana_json::stringify`（文件内已有
   `stringify_js_value`），不得直接用 `serde_json` 的 `to_string`/`to_string_pretty`
   写磁盘或协议输出。
8. **同步、无并发**：`evaluate` / `approval_can_persist` 保持纯同步只读，
   不引入线程、`tokio`、文件 IO、锁或 `spawn`。
9. **只改触点文件**：
   - `crates/kiana-permissions/src/policy.rs`（仅：新增三个私有字段、`build` 初始化、
     边界解析辅助函数、`evaluate` 拆分与包装、`boundary_denial`、
     `approval_can_persist` 早退、`has_boundary_keys` 扩键）；
   - `crates/kiana-permissions/tests/boundaries.rs`（新建）；
   - `docs/plans/slices/WP04-S5_result.md`（新建，结果报告）。
   不得顺手重构、重命名、格式化无关代码；`git diff --stat` 应只出现上述文件。
10. **注释用简体中文**，写清「为什么」而非复述代码；对外文案（reason / 诊断消息）按
    任务书给定形状，英文 reason 前缀与中文诊断消息不混用。
11. **测试门禁**：`cargo nextest run -p kiana-permissions` 必须全绿（既有 252 项 + 新
    5 项），`cargo check -p kiana-permissions -p kiana-session -p kiana-coding-agent --tests`
    必须通过。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-permissions -p kiana-session -p kiana-coding-agent --tests
cargo nextest run -p kiana-permissions
cargo fmt --check -p kiana-permissions
git diff -- Cargo.lock
git status --porcelain -- crates/kiana-permissions
```

已知环境限制（不要试图修复、不要因此修改测试）：`kiana-session` /
`kiana-coding-agent` 在沙箱里可能因 TCP 监听、只读目录、Bubblewrap 失败；
本切片只需保证 `kiana-permissions` 全绿，并在报告中如实记录其它 crate 的
`cargo check` 结果。

## 报告要求（写入 `docs/plans/slices/WP04-S5_result.md`）

六节，简体中文：

1. **目标达成**：AC20–AC24 逐条说明测试名、关键断言与通过情况（贴关键断言片段）。
2. **改动清单**：文件、位置（行号区间）、增删行数、改动内容。
3. **验证输出**：上面每条命令的退出码与关键输出（nextest 的
   `Summary ... N tests run: N passed`）。
4. **与任务书的偏差**：若有，逐条说明原因；无则写「无」。
5. **未做/偏离**：明确列出未覆盖的开放问题（顶层同名键 = 开放问题 1 不在本切片）。
6. **风险**：语义边界、兼容性、后续切片（S6/S7）需注意的点。

任务书的语义口径优先于你的个人判断；若实现中发现问题书内部矛盾，选择更保守
（更 fail-closed）的一种并在报告第 4 节记录。
