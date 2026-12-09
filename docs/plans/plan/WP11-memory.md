# WP11 记忆可用

> 执行者：codex（gpt-6.2-sol）。工作目录：Kiana 仓库根 `/home/ctyun/code/kiana`。
> 本文件中除 `reference_project/...` 外的路径均为仓库相对路径；`:行号` 指该文件当前基线的行号。
> 必读：`ARCHITECTURE.md` §4（共享约定）、`docs/COMMENT_STYLE.md`、`/tmp/kplan/feature-gap/01-memory.md`（审计）、`/tmp/kplan/plan/WP01-*.md`（配置真源接口）、`/tmp/kplan/plan/WP04-*.md`（权限规则）。
> 抄写来源根：`/home/ctyun/code/kiana/reference_project/`（ClaudeCode / codex / gemini-cli）。按 ADR-016，抄写只作实现素材，不保留 TS 文件结构、函数边界或注释措辞；`TS 源：...` 注释一律不新增。
> 硬约束：不得用 `cargo fmt` 修改文件（只能 `--check`）；落盘/协议/模型 JSON 一律走 `kiana-json`（`stringify`/`format_js_number`/`sort_js_keys`）；主程序单线程 `LocalSet`，`spawn_local`/`Rc`/`RefCell` 是设计使然；取消用 `CancellationToken`；依赖版本已 pin，不新增外部依赖（本包只需两处 workspace 内 dev-dependency）。

## 动态 Work 衔接补丁（2026-11-28）

按 [ROADMAP.md](../ROADMAP.md)，WP11 后置至 **阶段 A2**，可在满足依赖的前提下与 `WP-D1..D3` 并行，最晚在 `WP21` 前收口。以下增量边界按[动态 Work 调研 §3.2、§4.4](../../research/work-dynamic-architecture-survey.md)对齐，兼容既有 WP11 AC。

1. **仅候选原则（candidates-only）**。记忆召回始终只提供候选上下文，不得覆盖或绕过 `GoalContract`（Zone A）、`Concord` 文件真相或独立验收。
2. **版本化精确失效接口预留**。记忆条目元数据预留 `source_deps`、`rules_version`、`epoch`、`supersedes` 可选字段，供 `WP-D2` 接入 `Invalidation Contracts` 的行级淘汰与重戳，以及 `TRACE` 的返回视图准入。高成本 LLM 隐式扫描仅作为有预算上限的可选插件。
3. **与离线 `SkillGen` 的边界**。WP11 的 `autoExtract` 负责常规用户和项目记忆。可验证的流程性技能归 `WP-D3` 后的可选离线管线，由 `SkillGen` 对比轨迹诱导，经独立 holdout 验证净效应后按需加载，避免把技能正文混入在线 `memory_summary.md` 热前缀而击穿 KV Cache。

## 目标与范围（含明确不做的内容）

### 目标

1. **`memory` settings 块**：`memory.enabled` / `autoExtract` / `root` / `userRoot` / `scopes` / `limits` / `recall` / `extraction` / `lockTimeoutMs` / `redactSecrets` / `writes.*` 全部映射到 `MemoryConfig` 与新增的 `MemoryWritePolicy`；非法值 fail-closed 且进 `config_diagnostics`。
2. **配置优先级**：SDK 显式 `AgentSessionConfig.memory` > CLI `--memory/--no-memory` > settings `memory` 块 > 环境变量（仅当 settings 完全没有 `memory` 键）> 默认关闭。环境变量路径逐字节保持现状。
3. **后台自动提取可用**：权限层开启时，`WriteSource::Extraction` 在 `autoApproveSources` 含 `"extraction"`（默认）时自动放行；放行只覆盖引擎判 Ask 的写入，引擎判 Deny 的写入永远拒绝。
4. **`AllowAlways` 生效**：memory 工具的权限卡提供 `PermissionScopeKind::Session`；用户在第二层选择「This session」后，本会话内同 scope、同 source 的后续 memory 写入不再弹卡；不写 settings 文件，新会话重新询问。
5. **权限层显式关闭**：`permissions_disabled=true` 时 memory 写入进入 `Trusted` 状态，但仍走脱敏与审计；未关闭且没有引擎时继续 fail-closed。
6. **修复 Deny 优先级缺陷**：`SessionMemoryGate::evaluate` 当前在第一个 Ask 处提前返回，会漏掉后续 intent 的 Deny；改为「先 Deny、后 Ask 覆盖」。
7. **入口校验**：所有带 id 的写入 intent 先用 `is_valid_id` 校验，非法 id/路径逃逸在权限引擎之前被拒。
8. **`/memory` 斜杠命令**：`status` / `list` / `show` / `edit` / `rebuild` / `audit`，只读命令不创建目录，禁用状态下也能看 `status`。
9. **`kiana memory` 子命令**：`list|show|edit|rebuild|audit --scope user|project|all --json`，与 `/memory` 共享同一 `MemoryAdmin` 实现；`rebuild` 支持 `--force`。
10. **`/reload` 刷新记忆**：`AgentSession::reload` 在无 runner 早退之前刷新记忆快照；新增公开 `refresh_memory()`。
11. **`memory_summary.md` 不再只写不读**：非空时以 `<memory-summary>` 块追加到 system prompt 的记忆段，按字符边界截断；不存在时提示字节与现状完全一致。
12. **死代码清理**：`memory_wiring.rs` 内 `#[allow(dead_code)]` 清零；`stage_replace`/`approve`/`read_summary` 有生产调用方。

### 明确不做

- 项目指令（`instructions` 块、`@import`、大小预算、子目录加载、信任门、托管指令）——归 WP10。
- 子 agent 的 `memory` / `omitClaudeMd` / local scope 继承——归 WP12。
- `memory.model` / `memory.consolidationModel`（抽取独立模型）：配置键识别但报「暂不支持」诊断，仍借用当前会话模型。
- 召回算法改动（`recall.rs` 的选择策略、超时降级）、`#` 快捷记忆、`/context` token 统计。
- 自由 Markdown 的 `MEMORY.md`（用户备注区/宽松解析）与记忆数据格式迁移：`MEMORY.md` 仍为严格机器格式 v1。
- 运行时 `/memory enable|disable`：本包要求重启生效，命令只在 `status` 中提示。
- 跨会话持久化审批（写 settings）、`--memory-dir`、`memory.scopes.project=false`。
- `/init`、桌面 GUI 记忆设置页。
- 不修改 `/home/ctyun/code/kiana` 之外的任何文件。

### 关键设计口径（codex 必须按此实现）

#### 1. 配置解析（新增 `crates/kiana-session/src/memory_config.rs`）

```rust
pub struct MemoryWritePolicy {
    pub require_approval: bool,        // 默认 true
    pub remember_approval: bool,       // 默认 true
    pub auto_approve_extraction: bool, // 默认 true
    pub auto_approve_tool: bool,       // 默认 false
}

pub struct MemoryResolution {
    pub enabled: bool,
    pub options: MemoryWiringOptions, // 供 SessionMemory::new_resolved
    pub config: MemoryConfig,         // 必须与 options.auto_extract 同值，见下
    pub writes: MemoryWritePolicy,
    pub diagnostics: Vec<String>,
}

pub struct MemoryEnv { pub enabled: Option<String>, pub auto_extract: Option<String> } // 原始值

pub fn resolve_memory_settings_for_session(
    settings: &SettingsManager, cwd: &str, enabled_override: Option<bool>,
) -> MemoryResolution;
```

`env_truthy`（`memory_wiring.rs:99-106`）现在是私有 fn，改为 `pub(crate) fn env_truthy` 供本模块复用，不要复制第二份判定语义。

解析器本体是纯函数，便于单测：

```rust
pub struct MemorySettingsInput<'a> {
    pub merged: Option<&'a serde_json::Value>,          // merged "memory" 值（来自 WP01 的合并层）
    pub origin: &'a dyn Fn(&str) -> Option<ConfigLayerSource>, // merged.origin("memory.enabled") 等
    pub env: MemoryEnv,
    pub enabled_override: Option<bool>,
    pub explicit: Option<&'a MemoryWiringOptions>,      // SDK 显式
    pub writes_override: Option<&'a MemoryWritePolicy>,
    pub cwd: &'a str,
    pub user_scope_allowed: bool,                       // 测试可关掉 user scope
    pub home: Option<PathBuf>,                          // 测试注入；None 走 dirs::home_dir()
}
pub fn resolve_memory_settings(input: MemorySettingsInput<'_>) -> MemoryResolution;
```

优先级：

1. `explicit: Some(opts)`：`enabled/auto_extract/root/user_scope/user_root/session_dir` 取显式值，settings 只用于 `config.limits/recall/extraction` 与 `writes`（`writes_override` 最高）；不读 API 层 env。
2. `enabled_override: Some(b)`：只覆盖 `enabled`，其余字段照常从 settings/env 解析。
3. settings 有 `memory` 键（任意类型）：`enabled` 缺省为 `true`；`autoExtract` 缺省 `false`；其余字段按表映射；**不再读环境变量**。
4. settings 无 `memory` 键：读 `KIANA_MEMORY` / `KIANA_MEMORY_AUTO_EXTRACT`（`MemoryWiringOptions::from_env` 的 `env_truthy` 语义原样保留），`config` 用 `MemoryConfig::default()`，`writes` 用默认值。
5. 默认：`enabled=false`，`auto_extract=false`。

settings 映射表（未列出的键为未知键，进诊断）：

| settings 键 | 字段 | 默认 | 校验/钳制 |
| --- | --- | --- | --- |
| `memory`（bool） | `enabled` | false | 非 bool 非 object → 关闭 + 诊断 |
| `memory.enabled` | `enabled` | 有块时为 true | bool |
| `memory.autoExtract` | `config.auto_extract` | false | bool |
| `memory.root` | project scope 根 | `<cwd>/.kiana/memory` | 绝对路径；拒绝相对路径、`/`、含 NUL；Project/Local/Session 层设置被忽略（防仓库劫持写路径） |
| `memory.userRoot` | user scope 根 | `~/.kiana/memory` | 同上 |
| `memory.scopes.user` | 是否启用 user scope | true | bool；`scopes.project=false` → 诊断「暂不支持」 |
| `memory.limits.maxIndexLines` | `limits.max_index_lines` | 200 | clamp 1..=2000 |
| `memory.limits.maxIndexBytes` | `limits.max_index_bytes` | 25000 | clamp 1024..=1_000_000 |
| `memory.limits.maxTotalBytes` | `limits.max_total_bytes` | 2_000_000 | clamp 1..=100_000_000 |
| `memory.recall.maxSelected` | `recall.max_selected` | 5 | clamp 1..=20 |
| `memory.recall.tokenBudget` | `recall.token_budget` | 2000 | clamp 200..=32_000 |
| `memory.extraction.minSessionAgeMs` | `extraction.min_session_age_ms` | 300000 | clamp 0..=604_800_000 |
| `memory.extraction.maxRunsPerDay` | `extraction.max_runs_per_day` | 12 | clamp 1..=144 |
| `memory.extraction.maxBytesPerDay` | `extraction.max_bytes_per_day` | 4_000_000 | clamp 1024..=1_000_000_000 |
| `memory.lockTimeoutMs` | `lock_timeout` | 常量默认 | clamp 100..=60_000 |
| `memory.redactSecrets` | `redact_secrets` | true | `false` → 强制 true + 诊断（治理要求任何写入都脱敏） |
| `memory.writes.requireApproval` | `writes.require_approval` | true | bool |
| `memory.writes.rememberApproval` | `writes.remember_approval` | true | bool |
| `memory.writes.autoApproveSources` | 两布尔 | `["extraction"]` | 数组，元素仅 `"extraction"` / `"tool"`；未知元素 → 诊断 |
| `memory.model` / `memory.consolidationModel` | — | — | 诊断「暂不支持，仍使用当前会话模型」 |

诊断字符串统一前缀 `memory:`，例如：

- `memory: expected boolean or object, got number; memory is disabled`
- `memory.root: must be an absolute path (got "rel/path"); using default`
- `memory.root: ignored from Project layer (only user-level settings may set it)`
- `memory.redactSecrets: cannot be disabled; forced to true`
- `memory.writes.autoApproveSources: unsupported source "session"`
- `memory.scopes.project: not supported in this version; project scope stays enabled`
- `memory.unknownKey: unknown setting ignored`

接入点：`core_init.rs:32` 的 `MemoryWiringOptions::from_env()` 改为本解析器（`AgentSessionConfig` 新增 `memory_enabled_override: Option<bool>` 与可选 `memory_writes: Option<MemoryWritePolicy>`）；解析结果存入 `Core` 新字段 `memory_resolution: MemoryResolution`（内存禁用时也要有，供 `/memory status`）。`CreateAgentSessionOptions` 新增 `memory_enabled_override: Option<bool>`，在 `agent_session_services.rs:458-500` 的构造里透传（该构造已有 `..Default::default()`，只加一行）。
构造 `MemoryResolution` 必须维持不变量 **`config.auto_extract == options.auto_extract`**：`extract.rs:786` 与 `memory_wiring.rs:1146` 读的都是 `config.auto_extract`；settings 有块且未写 `autoExtract` 时为 false，env 路径继承 `MemoryWiringOptions::from_env()` 的 `auto_extract`。`new_resolved` 一律用 `resolution.config`，不自行推导。

#### 2. 门状态机（`crates/kiana-session/src/memory_wiring.rs`）

`PermissionGateSlot` 内部由 `Mutex<Option<Arc<SessionMemoryGate>>>` 改为状态机：

```rust
enum GateState {
    DenyUntilEngine,          // 等权限引擎；写入一律拒绝（保留现有错误文案）
    Engine(Arc<SessionMemoryGate>),
    Trusted,                  // permissions_disabled 显式声明时
}
```

- 构造：`permissions_disabled == true` → `Trusted`；否则 `DenyUntilEngine`（交互模式下 `initialize_memory_runtime` 会随后 `enable_permission_gate`）。
- `enable_permission_gate(engine, cwd, writes)`：仅 `DenyUntilEngine → Engine`；`Trusted` 不被覆盖（同一会话内保持，重启后按新配置判定）。
- `PermissionGateSlot` 继续实现 `MemoryWriteGate`：`Trusted` 直接 `Ok(())`（脱敏在 `MemoryService::apply` **内部**、`gate.authorize` 之前完成——`service.rs:205-228` 先 `redact_batch` 再 `authorize`，审计照写，语义等同 `TrustedGate`）；`DenyUntilEngine` 返回既有错误 `memory writes require the permission layer to be enabled`；`Engine` 委托给 `SessionMemoryGate::authorize`。三态在委托前都要先跑 §3 的入口 id 校验。
- `SessionMemoryGate` 新增 `writes: MemoryWritePolicy` 与会话级审批集合 `Mutex<Vec<(MemoryScope, WriteSource)>>`。
- `ScopeMemory::new` 增加 `writes: &MemoryWritePolicy` 参数；保留 `SessionMemory::new(options, cwd, permissions, permissions_disabled)` 签名（模块内 13 处测试调用与 `core_init.rs:219` 依赖它），内部委托默认 `MemoryWritePolicy::default()`；新增 `SessionMemory::new_resolved(&MemoryResolution, cwd, permissions, permissions_disabled)` 供 `core_init` 与门测试使用（`config` 取 `resolution.config`，`writes` 取 `resolution.writes`；`ScopeMemory::new` 现在接收外部 `&MemoryConfig`，见 `memory_wiring.rs:719-748`）。**不要给 `MemoryWiringOptions` 加字段**（测试里有结构体字面量构造）。因此任何需要非默认 `MemoryWritePolicy` 的测试只能通过 settings 的 `memory.writes` 块或 `AgentSessionConfig.memory_writes` 注入。

#### 3. Deny 优先 + 入口校验

`SessionMemoryGate` 内新增单一判定函数：

```rust
enum GateResolution { Allowed, NeedsApproval { reason: String }, Denied { reason: String } }
fn resolve(&self, batch: &WriteBatch, source: WriteSource) -> GateResolution;
```

顺序（必须严格）：

1. **入口校验（三态都生效）**：自由函数 `validate_explicit_ids(batch: &WriteBatch) -> Result<(), String>`，遍历 intent 只校验**显式 id**（`WriteIntent` 新增 `explicit_id(&self) -> Option<&str>`，即 `self.id.as_deref()`）。`Some(id)` 且 `!kiana_memory::is_valid_id(id)` → `Denied { reason: format!("invalid memory entry id: {id}") }`，**不调用引擎、不落盘**。Add 的 `name` 不校验：`write_summary`/`rebuild_index` 会提交合成 intent（name 为 `memory_summary.md`/`MEMORY.md`，`service.rs:370-408`/`411-446`），真正的 entry id 由 `store.apply_batch` 的 `unique_id(&draft.name, ...)` 生成，天然合法；Replace/Remove 的 id 不存在时 store 先查 `by_id` 返回 `EntryNotFound`（`store.rs`），没有路径逃逸面。调用点：`SessionMemoryGate::resolve` 第一行，以及 `PermissionGateSlot::authorize` 的 `Trusted`/`DenyUntilEngine` 分支之前——`Trusted` 下也必须拒绝非法 id，否则 AC05 只覆盖 Engine 路径。对 `paths.entry_path(id)` 的「仍在 `topics_dir` 之下」组件级断言保留为防御性检查。
2. 逐个 intent 构造 `PermissionRequest`（target 路径用 `paths.entry_path(id)` / `topics_dir`，与现状一致）调用 `engine.evaluate`：任一 `PermissionDecision::Deny` → 立即 `Denied`；`Ask` 记录第一条 reason 后继续（**不提前返回**）；全 `Allow` → `Allowed`。
3. 若存在 Ask，按以下顺序做覆盖（Deny 永不被覆盖）：
   - `source == Extraction && writes.auto_approve_extraction`
   - `source == Tool && writes.auto_approve_tool`
   - `!writes.require_approval`
   - 会话级审批集合包含 `(scope, source)`
   - `source == Approval`
   - 否则 `NeedsApproval { reason }`。
4. `MemoryWriteGate::authorize`（供 `MemoryService::apply` 的提取路径）：`Allowed` → `Ok(())`；`NeedsApproval` → `Err(PermissionDenied(...))`（无 UI 可弹）；`Denied` → `Err`。exact-token 消耗只在 `authorize` 内发生（保持一次性语义）。
5. `ScopeMemory` 的预写路径 `write_authorization` 用同一 `resolve` 映射到 `ScopeAuthorization{Allowed, NeedsApproval, Denied}`；`authorize` 映射不变。

#### 4. AllowAlways

`MemoryToolExecute::approve_if_needed`（`memory_wiring.rs:1604-1655`）：

- 卡片请求：`always_scopes: if writes.remember_approval { vec![PermissionScopeKind::Session] } else { Vec::new() }`，`dangerous: false`（现有 `always_scopes: Vec::new()` 在 :1627 删除）。
- `PermissionCardChoice::AllowOnce`：推进 exact token，然后 `approve_write`，再 `apply`。
- `PermissionCardChoice::AllowAlways(scope)`：`SessionMemoryGate::record_session_approval(scope, source)`（scope 落 `memory.scope()`；非 `Session` 的 scope 按 `Session` 处理并 `tracing::warn!`），同时仍推进 exact token（保证本次写走的 authorize 能过）。
- `None`（无 UI）：`PermissionDenied("memory write requires interactive approval, but no UI is available; allow this source via memory.writes.autoApproveSources or disable memory.writes.requireApproval")`。
- `Reject`：保留现有 `"memory approval was cancelled"` 文案。
- 同步修订 `crates/kiana-ext-api/src/ui.rs:571-573` 的注释：`.git`/`.kiana` 的 Ask 不给「Always allow」是默认卡策略；memory 工具自建卡片，显式提供 Session scope，不经过该默认策略。

#### 5. 用户发起的写（`/memory rebuild`、`/memory edit`、`kiana memory rebuild|edit`）

单独走 `MemoryService::trusted(store.clone())` 于同一 `ScopePaths`（仍脱敏、仍写审计、仍 bump revision），成功后若会话在线则调用 `refresh_memory()`。`TrustedGate` 因此获得生产调用方。

#### 6. 管理面（新增 `crates/kiana-session/src/memory_admin.rs`）

```rust
pub struct MemoryAdmin { /* resolution, cwd, project/user ScopePaths, config, writes */ }

pub struct MemoryScopeStatus { pub scope: MemoryScope, pub root: PathBuf, pub exists: bool,
    pub revision: Option<u64>, pub entries: usize, pub summary_bytes: usize }
pub struct MemoryStatus { pub enabled: bool, pub auto_extract: bool, pub writes: MemoryWritePolicy,
    pub scopes: Vec<MemoryScopeStatus>, pub diagnostics: Vec<String>,
    pub last_extraction: Option<ExtractionSummaryView> }
pub struct MemoryEntryView { pub id: String, pub name: String, pub description: String,
    pub mtype: String, pub revision: u64, pub body: String, pub path: PathBuf, pub bytes: usize }
pub struct MemoryAuditView { pub scope: MemoryScope, pub records: Vec<AuditRecord> } // 只读
pub enum MemoryAdminError { Absent { root: PathBuf }, NotFound { id: String },
    InvalidId(String), Io(String), UnsupportedVersion { path: PathBuf, version: u32 },
    Corrupt { path: PathBuf, backup: Option<PathBuf> }, PinnedEntryChanged, EditorFailed(String) }
```

- `MemoryAdmin::{status, list(scope), show(scope, id), audit(scope, limit), rebuild(scope, force), entry_text(scope, id), replace_from_text(scope, id, text)}`。
- 只读语义：`OpenExisting` 语义来自 `MemoryStore::open_existing(paths, config) -> kiana_memory::MemoryResult<Option<Self>>`（新增；不 `ensure_dirs`、不建目录、不建锁文件之外的文件）；scope 不存在时返回 `None`，上层展示 `(not initialized)`，**绝不创建**。
- `kiana-memory/src/store.rs` 新增：
  - `pub fn open_existing(...)`；`pub fn read_summary(&self) -> MemoryResult<Option<String>>`（校验首行 `<!-- kiana-memory-summary: N -->`，不支持的 N → `UnsupportedFormat`）。
  - `pub fn rebuild_index_with(&self, force: bool) -> MemoryResult<StoreRebuildOutcome>`；`StoreRebuildOutcome { snapshot, changed, backup: Option<PathBuf> }`。规则：`CorruptIndex`（已有 `.bak` 备份）容忍并重建，revision 从原始字节里 lenient 扫描 `<!-- revision: N -->`，取不到按 0（重建后为 1）；`UnsupportedFormat` 只在 `force==true` 时先 `backup_file` 再重建，否则返回错误；索引不存在且 scope 目录不存在 → `Absent`；幂等：先用解析出的 revision 渲染，若与现有字节相同则 `changed=false` 且不写、不审计、不 bump。
  - `pub(crate) fn rebuild_index(&self) -> MemoryResult<StoreSnapshot>`（`store.rs:520-536`，仅 `service.rs:425` 调用）改为 `rebuild_index_with(false).map(|o| o.snapshot)`；`MemoryService::rebuild_index(now_ms) -> MemoryResult<StoreSnapshot>`（`service.rs:411`）保留签名（`service.rs:948` 与 `tests/index_and_validation.rs:161` 依赖它），新增 `MemoryService::rebuild_index_with(now_ms, force) -> MemoryResult<RebuildReport>`。
- `AgentSession` 新访问器（`permissions_api.rs`）：`pub fn memory_admin(&self) -> MemoryAdmin`、`pub fn refresh_memory(&self) -> bool`（见第 8 条），`memory_enabled()`/`memory_prompt_index()` 保留。
- JSON 输出（CLI 用）统一在 `memory_cli.rs` 用 `serde_json::json!` 组装有序 `serde_json::Value`（工作区开启 `preserve_order`，插入序即输出键序；`kiana-json` 本身没有 `json!` 宏，只提供 `stringify`/`format_js_number`/`sort_js_keys`），再 `kiana_json::stringify` 输出：
  - status：`{"enabled","autoExtract","scopes":[{"scope","root","exists","revision","entries","summaryBytes"}],"writes":{"requireApproval","rememberApproval","autoApproveSources"},"diagnostics","lastExtraction"}`
  - list：`{"scopes":[{"scope","root","exists","revision","entries":[{"id","name","description","type","path","bytes"}]}]}`
  - show：`{"scope","path","bytes","entry":{"id","name","description","type","revision","body"}}`
  - audit：`{"scope","records":[AuditRecord 原样 snake_case]}`
  - rebuild：`{"scope","changed","revision","entries","backup"}`
- `/memory` 与 `kiana memory` 共用 `MemoryAdmin` 返回的 DTO 与固定文案（见第 7 条），不各自拼字符串。

#### 7. 命令表面与固定文案

`/memory`（`crates/kiana-interactive/src/interactive_mode/commands/memory.rs`）：

- 分派：`dispatch_submit` 的内建命令 if-chain（`commands/mod.rs:881-1258`；`/session` 在 `:1001-1005`，`/diff` 在 `:1008-1021`，`/changelog` 在 `:1022`）在 `/diff` 分支之后插入：

  ```rust
  if text == "/memory" || text.starts_with("/memory ") {
      let argument = if text.starts_with("/memory ") { js_trim(&slice_chars(text, 8)).to_string() } else { String::new() };
      let mut mode = self.clone();
      tokio::task::spawn_local(async move { mode.handle_memory_command(argument).await; });
      self.clear_editor();
      return;
  }
  ```

  `slice_chars` 是 UTF-16 code unit 切片（`commands/mod.rs:1281`）。`/diff` 用 `slice_chars(text, 5)`（起点落在后随空格上，再 `js_trim` 去掉）；`/memory` 是 7 个字符，故用 8，语义相同。
- 子命令解析在 `handle_memory_command(args: String)`：空 → `status`；首 token 分流；未知子命令 → 用法行；`#[doc(hidden)] pub async fn test_handle_memory_command(&self, args: &str)` 转发，供集成测试。
- 固定输出（逐字）：
  - 用法：`Usage: /memory [status|list|show <id>|edit <id>|rebuild|audit] [--scope user|project]`
  - 状态头：`Memory: enabled (autoExtract: on)` / `Memory: enabled (autoExtract: off)` / `Memory: disabled`；禁用时第二行 `Enable it with "memory": { "enabled": true } in settings, or set KIANA_MEMORY=1.`
  - 写入策略：`Writes: requireApproval=on, rememberApproval=on, autoApproveSources=extraction`
  - scope 行：`Project scope: <root> (revision <N>, <M> entries)` / `Project scope: <root> (not initialized)`
  - 诊断：`Warnings (<N>):` 后逐行 `  - <diagnostic>`
  - 列表头：`User memory (revision N):` / `Project memory: no entries.` / `Project memory is not initialized (<root>).`；条目行 `  <id>  <type>  <name>  (<N> chars)`
  - 详情：`id:` / `name:` / `description:` / `type:` / `revision:` / `path:` 各一行，空行后 `---`，再空行，正文原样
  - 审计：`Audit (project, last 20 of 42):`，每条 `ts_ms=<n> source=<s> op=<o> outcome=<o> entry=<e> revision=<n>`
  - 重建：`Rebuilt project memory index: 3 entries, revision 4.` / `Project memory index is up to date (revision 4).` / `Backed up previous index to <path>.` / `Error: memory index uses unsupported format version 99; rerun with --force to rebuild it.`
  - 编辑成功：`Updated memory entry <id> (revision 2, project scope).`；格式拒绝：`Memory entry was not updated: <reason>. Your edit was saved to <path>.`；id 变更：`Memory entry id cannot be changed (was <old>, got <new>).`；并发冲突：`Memory entry changed while you were editing; run the command again.`；编辑器失败：`External editor failed; memory entry was not updated.`
  - 未找到：`Memory entry not found: <id> (project scope). Try "/memory list".`
- `edit` 打开编辑器：复用 `crates/kiana-interactive/src/external_editor.rs:42-46` 的 `ExternalEditorOptions{command, content}` 与 `:74` 的 `edit_in_external_editor`，按 `handle_open_external_editor`（`input.rs:467-485`）→ `finish_open_external_editor`（`:487-505`）的方式 `ui.stop(TuiStopOptions::default())` → 编辑 → 重启；编辑器命令取会话 settings 的既有取值路径（与 `handle_open_external_editor` 同一函数）。
- 注册：`commands/mod.rs:43-64` 增加 `pub mod memory;` 与模块文档列表；`crates/kiana-core/src/slash_commands.rs` 的 25 项表（`BUILTIN_SLASH_COMMANDS`，`:114-168`）在 `compact` 之后插入

  ```rust
  command_with_hint("memory", "Show, edit, and rebuild persistent memory",
      "[status|list|show|edit|rebuild|audit]"),
  ```

  并把 `:1/:12/:32/:103` 的「25 项」、`:13` 的「其中 24 项来自 TS 表」、`:165` 的「其余 24 项是固定文案」一并改成新口径（26 项；其中 25 项来自 TS 表，`memory` 是 Kiana 原生新增）；同步 `crates/kiana-core/tests/fixtures/builtin_slash_commands.json`（25 → 26 个元素，`memory` 紧跟 `compact`）与四个测试：`table_has_the_25_builtin_entries_in_order` → `table_has_the_26_builtin_entries_in_order`（`:183-218` 的 name 数组）、`argument_hints_match_the_builtin_table`（`:220-236`，必须补 `memory` 的 hint 期望，否则该测试失败）、`builtin_table_matches_the_ts_golden_fixture`（`crates/kiana-core/tests/slash_commands.rs:23` 的 `assert_eq!(expected.len(), 25)` → 26）、`serialization_round_trips_the_fixture`；同时改 `tests/slash_commands.rs:3-7` 的模块文档（「25 项表…24 项由 TS…另有 diff」）。

`kiana memory`（新增 `crates/kiana-coding-agent/src/memory_cli.rs`）：

- `app.rs` 第 10.5 步：在 mcp 分支（`:345-360`）之后、`parse_args`（`:363`）之前，仿照 config 步（`:330-343`）构造 `PackageCommandRuntimeOptions{cwd, agent_dir, extension_factories, output}`：

  ```rust
  if args.first().map(String::as_str) == Some("memory") {
      let options = PackageCommandRuntimeOptions {
          cwd: cwd.clone(),
          agent_dir: agent_dir.clone(),
          extension_factories: clone_inline_extensions(&extension_factories),
          output: output.clone(),
      };
      let outcome = memory_cli::handle_memory_command(args[1..].to_vec(), options).await;
      return Ok(outcome.exit_code);
  }
  ```

  直接复用 `PackageCommandRuntimeOptions`（`package_manager_cli.rs:253-267`）与 `PackageCommandOutcome`（`:303-337`）：签名为 `handle_memory_command(args: Vec<String>, options: PackageCommandRuntimeOptions) -> PackageCommandOutcome`，不要另造 `MemoryCommandRuntime`；`NOT_HANDLED`/`HANDLED`/`FAILED` 语义照旧（本分支已确认首 token 是 `memory`，只会返回 `HANDLED` 或 `FAILED`）。
- 子命令：`list`、`show <id>`、`edit <id>`、`rebuild`、`audit`；选项 `--scope user|project|all`、`--json`、`rebuild --force`。默认 scope：`list/audit/rebuild` 为 `all`；`show/edit` 为 `project`（未找到时提示 `Try --scope user.`）。
- settings/信任解析复用 `package_manager_cli.rs` 的 `create_command_settings_manager`（`:1918-2026`，`async fn(CommandSettingsOptions, &Output) -> Result<CommandSettingsResult, String>`；签名改为 `pub(crate)`）与同一 `project_trusted: Some(false)` 语义，不新造第二条配置管线。
- 退出码：成功 0；用法错误、IO 错误、未初始化、不支持版本（无 `--force`）→ 1。所有输出的 JSON 用 `kiana_json::stringify`，文本输出与 `/memory` 同文案（前缀换成 `kiana memory: ...` 只在错误行）。
- 帮助：`tests/golden/help.txt` 与 `tests/golden/help_with_extensions.txt` 的 `Commands:` 段在 `kiana mcp <command>` 后加

  ```
  kiana memory <command>          Show, edit, and rebuild persistent memory
  ```

  并把末行 `kiana <command> --help` 的命令列表补 `memory`；`tests/args.rs:931` 的 `help_matches_ts_cli_golden` 随之更新。

#### 8. `/reload` 与摘要注入

- `tool_loadout.rs:351-365` 的 `refresh_memory_after_compaction(&self)` 改为返回 `bool`（快照是否变化）；`run.rs:939`、`compaction.rs:751` 调用处忽略返回值（`let _ = ...` 或直接丢弃，clippy 无警告）。
- `permissions_api.rs` 新增 `pub fn refresh_memory(&self) -> bool`（同步；内部调用上者）。
- `extension_api.rs:108-199` 的 `reload`：在 `let Some(old_runner) = self.core.runner() else { return Ok(()); };`（`:112-114`）**之前**调用 `self.refresh_memory()`；不改变现有任何一个 reload 文案（`crates/kiana-interactive/tests/interactive_mode_reload.rs` 现有 16 个测试、22 处断言，不得改动）。
- 摘要注入：`MemoryStore::read_summary()` 读取；新增 `ScopeMemory::prompt_section()`（现有落点：`index()` 在 `memory_wiring.rs:767`、`after_compaction()` 在 `:777`、`system_prompt_index()` 在 `:896-908`；`prompt_section` 目前不存在，必须新增）在有索引时返回「索引文本 + 可选摘要块」，格式：

  ```text
  <memory-summary>
  {summary，按字符边界截断到 4000 字符，末尾不补换行}
  </memory-summary>
  ```

  `SessionMemory::system_prompt_index()` 用 section 拼接；无 `memory_summary.md` 时输出与现状逐字节相同（AC14 锁死）。`ScopeMemory::after_compaction` 把摘要字节变化并入 `SnapshotChange.changed`（该字段已 `pub`），使 `/reload`/压缩能识别摘要更新。

## 现状（证据）

- 默认关闭且只能靠环境变量：`crates/kiana-session/src/memory_wiring.rs:78-87`（`MemoryWiringOptions::from_env`）、`:99-106`（`env_truthy`，私有 fn）、`:61-73`（`enabled: false` 默认）；`crates/kiana-session/src/agent_session/core_init.rs:32`（`memory_options.unwrap_or_else(MemoryWiringOptions::from_env)`）。
- SDK 自己传 `None`：`crates/kiana-session/src/sdk.rs:813`；唯一生产构造点在 `:793-818`。`AgentSessionConfig.memory` 定义于 `crates/kiana-session/src/agent_session/types.rs:706`。
- 后台提取在默认权限层下必失败：`memory_wiring.rs:1140-1183` 的 `run_extraction_at` 用 `self.project.service`；`crates/kiana-memory/src/extract.rs:943` 以 `WriteSource::Extraction` 调 `apply`、`:969` 调 `write_summary`（摘要写失败会让整次提取失败）；`crates/kiana-permissions/src/policy.rs:1233-1251` 对 `.git`/`.kiana` 受保护子目录判 Ask（在 approved Allow 之前）；`memory_wiring.rs:1285-1305` 的 `authorize` 把 `NeedsApproval` 直接转成 `PermissionDenied("... interactive memory approval is required and was not completed")`。
- 权限层缺失时更早失败于 `PermissionGateSlot`：`memory_wiring.rs:701-715`（`impl MemoryWriteGate`，inner `None` 时返回 `PermissionDenied("memory writes require the permission layer to be enabled")`）；门只在 `(Some(engine), false)` 时构建（`ScopeMemory::new` `:719-748`）；`permissions_disabled` 分支当前等同「没有门」。
- Deny 优先级缺陷：`SessionMemoryGate::evaluate` :1236-1281 按 intent 顺序求值，遇到第一个 `Ask` 就 `return NeedsApproval`，后续 intent 的 `Deny` 不再检查。
- `AlwaysAllow` 被丢弃：`approve_if_needed` `:1604-1655`，卡片 `always_scopes: Vec::new()` 在 `:1627`，`AllowOnce | AllowAlways(_)` 同分支（`:1637-1639`）只推进一次性 token，不落会话级审批。
- `forget` 用错 source：`memory_wiring.rs:1510`、`:1518` 的 `WriteSource::User`，导致 `autoApproveSources:["tool"]` 覆盖不到工具触发的遗忘。
- 死代码/无入口：`memory_wiring.rs:1083-1086`（`audit()` + `#[allow(dead_code)]`）、`:1094-1097`（`last_extraction()` + `#[allow(dead_code)]`）；`crates/kiana-memory/src/service.rs:305-368` 的 `stage_replace`/`approve` 仅测试调用；`crates/kiana-memory/src/store.rs:539-548` 的 `write_summary` 全仓无 reader。
- `/memory` 不存在：`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881-1258`（`dispatch_submit` 阶段 1 内置命令 if-chain）无 memory 分支；内建命令表 25 项（`crates/kiana-core/src/slash_commands.rs:114-168`）无 memory，`crates/kiana-core/tests/slash_commands.rs:23` 的 `assert_eq!(expected.len(), 25)` 与 `crates/kiana-core/tests/fixtures/builtin_slash_commands.json` 锁死数量。
- `kiana memory` 不存在：`crates/kiana-coding-agent/src/app.rs:314`（package）、`:330`（config）、`:345-360`（mcp）、`:363`（parse_args），无 memory 分发。
- `--memory/--no-memory` 不存在：`crates/kiana-coding-agent/src/cli/args.rs:131+` 的 `Args` 无该字段；`--no-context-files` 的解析在 `:621-622`、帮助 golden 在 `crates/kiana-coding-agent/tests/golden/help.txt:59`。
- 快照刷新只在构造/压缩：`crates/kiana-session/src/agent_session/tool_loadout.rs:351-365`；`AgentSession::reload` 在无 runner 时早退于 `crates/kiana-session/src/agent_session/extension_api.rs:112-114`，不刷新记忆。
- 摘要只写不读：`crates/kiana-memory/src/store.rs:539-548`（唯一写者 `service.rs:370-408` 的 `write_summary`，由 `extract.rs:969` 调用）；`SUMMARY_FORMAT_VERSION` 在 `store.rs:44`；路径定义在 `crates/kiana-memory/src/config.rs:232`（`summary_path`）。
- `MemoryService::trusted` 已存在但生产无人用：`crates/kiana-memory/src/service.rs:186`；审计格式版本与记录见 `service.rs:43`（`AUDIT_FORMAT_VERSION`）、`:147-173`（`AuditRecord`）；`read_audit` 在 `:812`。
- 文档漂移：`docs/guide/memory.md:7-9` 仍写「没有 `/memory`、`kiana memory`、settings 开关」，且「只有 `KIANA_MEMORY` 而没有权限层时写入 fail-closed」与 `core_init` 总会装 Workspace 引擎的现状不符（真实表现是「交互可用、后台必失败」）。

## 可抄来源

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
| --- | --- | --- | --- | --- |
| `reference_project/ClaudeCode/src/memdir/paths.ts:109-145,179-191,274-278` | 无 LICENSE 文件（`package.json:6` 写 `"license": "SEE LICENSE IN LICENSE.md"`，该文件不存在；按用户口径可抄，但此处如实记录） | `validateMemoryPath` 路径合法性校验（拒绝相对/根/含 NUL）；`getAutoMemPathSetting` 只信任受信来源的路径设置；`isAutoMemPath` 用路径前缀判断是否在记忆根内 | 改写成 Rust `validate_memory_root(raw: &str) -> Result<PathBuf, String>`：绝对路径、拒绝 `/`、拒绝 NUL、拒绝无法规范化的路径；「只信任 user 层」落成 `ConfigLayerSource` 白名单（User/Cli/Managed/Enterprise 允许，Project/Local/Session 忽略并诊断）；前缀判断用 `Path::starts_with`（组件级）而非字符串前缀 | `crates/kiana-session/src/memory_config.rs`（校验）+ `crates/kiana-memory/src/config.rs`（`ScopePaths::at_root` 已具备落点形态） |
| `reference_project/ClaudeCode/src/services/extractMemories/extractMemories.ts:171-222,371` | 同上 | `createAutoMemCanUseTool`：后台抽取的 canUseTool 只对「目标路径位于记忆根内」的写入自动放行，其它写入仍走普通权限；接线在 :371 | 不搬 `canUseTool` 抽象：Kiana 已有 `MemoryWriteGate`。只抄「按 source + 目标路径是否在记忆根内决定自动放行」的判定形态，落到 `MemoryWritePolicy.auto_approve_extraction`；引擎 Deny 永远优先；放行仍脱敏+审计 | `crates/kiana-session/src/memory_wiring.rs`（`SessionMemoryGate::resolve`） |
| `reference_project/ClaudeCode/src/commands/memory/index.ts:1-10` + `memory.tsx:15-89` | 同上 | `/memory` 命令注册（`type: 'local-jsx'`, name, description, `load`）；文件选择器；缺失记忆文件用 `writeFile(..., { flag: 'wx' })` 创建并吞掉 `EEXIST` 以保留原内容；随后用 `editFileInEditor` 打开 | Kiana 不做自由文件选择器：`/memory` 走参数化子命令 + 列表；**不自动创建文件**（`open_existing` 语义，缺失就报 `not initialized`）；编辑器复用 `external_editor.rs`；不抄英文文案，按本计划固定字符串输出 | `crates/kiana-interactive/src/interactive_mode/commands/memory.rs`、`crates/kiana-core/src/slash_commands.rs` |
| `reference_project/ClaudeCode/src/utils/promptEditor.ts:16-19,31-101,138-188` | 同上 | `EDITOR_OVERRIDES`（`code` → `code -w`，`subl` → `subl --wait`）；非零退出码返回 `"{editorName} exited with code {status}"`；编辑结果只去掉一个结尾 `\n`；临时文件写前展开、finally 清理 | Kiana 的 `crates/kiana-interactive/src/external_editor.rs:42-58/74+` 已有 `ExternalEditorOptions`、`edit_in_external_editor`、单尾换行裁剪、临时目录 0700；只补两点：编辑器覆盖表（`code -w`/`subl --wait`）与「非零退出码进错误文案」（现有实现是 `Failed` 无原因，`MemoryAdminError::EditorFailed` 需要原因字符串） | `crates/kiana-interactive/src/external_editor.rs`、`crates/kiana-session/src/memory_admin.rs` |
| `reference_project/ClaudeCode/src/tools/ConfigTool/supportedSettings.ts:59-68` | 同上 | 设置项命名与描述：`autoMemoryEnabled`（"Enable auto-memory"）、`autoDreamEnabled`（"Enable background memory consolidation"） | 只借命名与描述语感，不照搬键名：Kiana 用 `memory.enabled` / `memory.autoExtract`；写入 `docs/guide/settings.md` 的 `memory` 段表格 | `crates/kiana-session/src/memory_config.rs`、`docs/guide/settings.md` |
| `reference_project/codex/codex-rs/config/src/types.rs:322-458` + `codex-rs/ext/memories/src/prompts.rs:35-64` | Apache-2.0 | `MemoriesToml`（`generate_memories`/`use_memories` 默认 true，`max_raw_memories_for_consolidation`）与 `MemoriesConfig` 的 `From` 实现逐字段 `unwrap_or(default)`（:405-458）；`prompts.rs` 的 `build_memory_tool_developer_instructions` 读 `memory_summary.md`（:40-41）、空则不注入（:50-52）、否则按 `TruncationPolicy::Tokens` 预算 `truncate_text` 后注入提示（:46-49） | 抄「配置结构 + 默认值 + 逐字段回退」的形态（Kiana 用 `serde_json::Value` 手工映射，不引入 toml、不新增依赖）；抄「摘要按预算截断后注入、空文件不注入」，落 `ScopeMemory::prompt_section()` 的 `<memory-summary>` 块（按字符边界截断 4000 字符，空摘要不输出块） | `crates/kiana-session/src/memory_config.rs`、`crates/kiana-session/src/memory_wiring.rs`、`crates/kiana-memory/src/store.rs`（`read_summary`） |
| `reference_project/codex/codex-rs/memories/write/src/storage.rs:13-78` | Apache-2.0 | Rust 版「从条目重建记忆总文件」：`rebuild_raw_memories_file_from_memories`（:13-20）先 `ensure_layout` 再复用 `rebuild_raw_memories_file`（:44-78）；后者按上限 `retained_memories` 保留条目，用稳定顺序逐个 `writeln!` 到单个 `String`，最后一次性 `tokio::fs::write` | 抄「重建 = ensure → 渲染到单一 buffer → 一次写」的形态与「保留条目上限」思路，落 `MemoryStore::rebuild_index_with(force)` 与 `StoreRebuildOutcome`：先解析 revision/entries 渲染 buffer，与现有字节比较（相同则 `changed=false` 不写）后单次 `atomic_write`；不引入 sqlite，数据源是 `topics/*.md` | `crates/kiana-memory/src/store.rs` |
| `reference_project/codex/codex-rs/memories/write/src/workspace_lock.rs:1-35` | Apache-2.0 | 跨进程记忆工作区锁的 Rust 实现：`MemoryWorkspaceLock::try_acquire`（:19-40）用 `OpenOptions{read,write,create,truncate:false}` 打开 `memory_root.with_extension("lock")`，`file.try_lock()`；`WouldBlock` → `"memory workspace is busy; retry after consolidation or another import finishes"`；模块注释写明「锁文件 must not be removed or replaced」 | Kiana 已有 `crates/kiana-memory/src/lock.rs` 的 `FileLock::acquire(path, timeout)`（超时 → `MemoryError::LockTimeout`，`.memory.lock` 不删除）。只抄两点：①「锁文件不删/不换，崩溃残留无害」的注释理由（补进 lock.rs:10-12）；②`WouldBlock → 可重试错误` 的映射语感（用于 `MemoryAdminError`/CLI 文案分类）。锁文件路径与超时语义保持现状，不改落盘 | `crates/kiana-memory/src/lock.rs`、`crates/kiana-session/src/memory_admin.rs` |
| `reference_project/gemini-cli/packages/core/src/commands/memory.ts:39-98` + `packages/cli/src/ui/commands/memoryCommand.ts:23-103,148-163` | Apache-2.0 | `/memory` 的 `show`/`refresh`/`list` 子命令拆分与稳定输出三态："Current memory content from N file(s)"、"Memory is currently empty."、"Memory reloaded successfully..."、"There are N ... file(s) in use:"、"No ... files in use." | 抄子命令划分与「空/非空/未初始化」三态文案结构；Kiana 子命令改为 `status/list/show/edit/rebuild/audit`，文案按本计划第 7 节固定字符串（英文原文不照抄）；`refresh` 的语义由 `/memory rebuild` + `/reload` 承担 | `crates/kiana-interactive/src/interactive_mode/commands/memory.rs`、`crates/kiana-coding-agent/src/memory_cli.rs` |
| `reference_project/gemini-cli/packages/cli/src/ui/components/messages/ToolConfirmationMessage.tsx:158-166,290-345` | Apache-2.0 | 工具确认卡的「Always allow」三档设计：`allowPermanentApproval`（:158）与 `isTrustedFolder`（:165-166）两个门控；edit 卡片给出 `Allow once` / `Allow for this session`（`ProceedAlways`，:297-302）/ `Allow for this file in all future sessions`（`ProceedAlwaysAndSave`，:303-310）；不可信目录只给 once | 抄「once / session / permanent 三档 + 受信门控」的选项分层，落 S3 的 `approve_if_needed`：Kiana 本包只提供 once 与 session（`PermissionScopeKind::Session`），permanent 一档按「明确不做」不出现；门控换成 `MemoryWritePolicy.remember_approval`（false 时 `always_scopes` 为空，卡片只有 once/reject），与 `kiana-ext-api` 现有 `always_scopes.is_empty()` 渲染逻辑天然一致 | `crates/kiana-session/src/memory_wiring.rs`（`approve_if_needed`）、`crates/kiana-ext-api/src/ui.rs` |

## 验收条件

> 通用前置：所有命令在仓库根执行；新增测试文件必须随本切片提交；insta 快照以 `cargo insta review` 审核后提交 `.snap`（不得提交 `.snap.new`）。

### WP11-AC01 settings 解析与 CLI `--memory`

- 场景：Given 无 `memory` 键、无环境变量 → `enabled=false`、`auto_extract=false`；Given `{"memory":{"enabled":true,"autoExtract":true,"limits":{"maxIndexLines":0},"writes":{"autoApproveSources":["extraction","tool"]}}}` → `enabled=true`、`auto_extract=true`、`max_index_lines==1`（clamp）、`auto_approve_extraction=true`、`auto_approve_tool=true`；Given settings `enabled:false` 且 `--memory` → `enabled=true`；Given settings 有块且 `KIANA_MEMORY=0` → 仍按块解析（env 不参与）；Given `AgentSessionConfig.memory=Some(opts)` 且 settings 有块 → 显式值胜出；Given `--no-memory`、`--memory` 混写 → 后者覆盖前者（与 `--model` 同一「后者覆盖」语义）。
- 验证方式：`crates/kiana-session/src/memory_config.rs` 的 `#[cfg(test)] mod tests` 新增 `memory_settings_precedence_and_mapping`、`memory_explicit_options_win_over_settings`；`crates/kiana-coding-agent/tests/args.rs` 新增 `cli_parses_memory_overrides`（`parse(&["--memory"])`/`parse(&["--no-memory"])`/两者同现）。命令：`cargo nextest run -p kiana-session -E 'test(memory_settings_)|test(memory_explicit_options)'`、`cargo nextest run -p kiana-coding-agent -E 'test(cli_parses_memory_overrides) | test(help_matches_ts_cli_golden)'`。
- 通过判据：两命令 exit 0；断言逐字段相等（含 clamp 后数值）；`--help` golden 与更新后的 `tests/golden/help.txt`、`help_with_extensions.txt` 逐字节一致；`Args.memory == Some(true/false)`。

### WP11-AC02 非法/越权配置 fail-closed

- 场景：`{"memory": 42}` → disabled + `memory: expected boolean or object`；`{"memory":{"writes":{"requireApproval":"yes"}}}` → `require_approval==true` + 诊断；`{"memory":{"root":"rel/path"}}` → 用默认根 + 诊断；项目层 `.kiana/settings.json` 设 `memory.userRoot` → 忽略 + 诊断；`{"memory":{"redactSecrets":false}}` → 强制 true + 诊断；`{"memory":{"scopes":{"project":false}}}` → 诊断且 project scope 仍启用；`{"memory":{"foo":1}}` → 未知键诊断；`{"memory":{"model":"x"}}` → 「暂不支持」诊断。
- 验证方式：`memory_config.rs` 单测 `memory_settings_validation_fails_closed`（表驱动，逐例断言 diagnostics 前缀与字段）；`crates/kiana-session/tests/memory_wiring_integration.rs` 新增 harness 测试 `memory_invalid_settings_are_diagnosed`（用 `HarnessOptions{settings,...}`，断言 `session.settings_config_diagnostics()` 含对应字符串、`memory_enabled()==false`）。
- 通过判据：每例 `diagnostics` 精确包含表中字符串；无 panic；`settings_config_diagnostics()` 可见；`cargo nextest run -p kiana-session -E 'test(memory_settings_validation_fails_closed) | test(memory_invalid_settings_are_diagnosed)'` exit 0。

### WP11-AC03 默认权限下自动提取成功（受保护路径）

- 场景：Given 权限引擎开启（`settings_with_permissions(json!({"mode":"default"}))`）、`memory={enabled:true,autoExtract:true}`、project scope 根为 temp dir、`session_dir` 指向一个已写入且 mtime 早于 `minSessionAgeMs` 的会话文件；When `run_extraction_at(now_ms)`；Then `ExtractionStatus::Extracted`、`entries_written>=1`、`topics/<id>.md` 存在、`MEMORY.md` 含 `<!-- revision: 1 -->`、`audit.jsonl` 有 `source=extraction`,`outcome=applied` 的记录，且 `op` 为 `add`/`replace`/`remove`/`patch` 之一（`apply` 是逐操作记账，不是 `op=apply`；见 `store.rs:247-257`、`service.rs:459-477`）。对照组：`writes.autoApproveSources: []` → status `Failed`，无 topic 文件，audit 有 `outcome=rejected` 记录。
- 验证方式：`crates/kiana-session/src/memory_wiring.rs` 的 `#[cfg(test)] mod tests`（`MemoryModelBridge` 是 `pub(crate)`，外部测试不可见）新增 `extraction_auto_approves_protected_project_paths`、`extraction_denied_when_auto_approve_disabled`；复用现有 `PhaseBridge`/`write_session`/`extraction_options` 辅助与 `default_engine`（对 `.kiana` 返回 Ask）。写策略无法经 `MemoryWiringOptions` 传入，必须手构 `SessionMemory::new_resolved(&MemoryResolution{ enabled: true, options: extraction_options(...), config: MemoryConfig{ auto_extract: true, ..Default::default() }, writes: MemoryWritePolicy{ auto_approve_extraction: true, ..Default::default() }, diagnostics: Vec::new() }, ...)`——`auto_extract` 必须显式置 true（`memory_wiring.rs:1146` 读 `config.auto_extract`，其默认值是 false，漏设会让整条用例在提取前直接返回）；对照组同一构造但 `auto_approve_extraction: false`。命令：`cargo nextest run -p kiana-session -E 'test(extraction_auto_approves_protected_project_paths) | test(extraction_denied_when_auto_approve_disabled)'`。
- 通过判据：两测试 exit 0；断言 `outcome.status`、`entries_written`、`outcome.errors.is_empty()`；文件存在性与审计字段如上；对照组 topic 目录不存在、错误串含 `interactive memory approval`。

### WP11-AC04 引擎 Deny 优先于 auto-approve（Ask+Deny 混合批）

- 场景：构造一个引擎：默认对 `.kiana` 返回 Ask（同 `default_engine`），另用 `PermissionPolicy::new(PermissionMode::Default, cwd).with_rule(PermissionRule::路径规则 -> RuleDecision::Deny)` 精确拒绝 `topics/blocked.md`；批次为 `[add("aaa", ...), replace("blocked", ...)]`（Ask intent 在前）；`writes.auto_approve_extraction=true`、`require_approval=true`。When `write_authorization(..., WriteSource::Extraction)`；Then `ScopeAuthorization::Denied{reason 含 "blocked"}`，即使第一个 intent 是 Ask、即使 auto-approve 为真。
- 验证方式：`memory_wiring.rs` 模块内测试 `deny_rule_wins_over_auto_approve`（新增辅助 `engine_with_denied_path(cwd, path)`）；命令 `cargo nextest run -p kiana-session -E 'test(deny_rule_wins_over_auto_approve)'`。
- 通过判据：返回 `Denied`；`topics/blocked.md` 不存在；`topics/aaa.md` 不存在（整批不落盘）；审计无 applied 记录。

### WP11-AC05 非法 id / 路径逃逸在引擎前拒绝

- 场景：直接经 `SessionMemory::apply(MemoryScope::Project, batch, WriteSource::Tool)`（与 `memory` 工具同一条 gate 写入口）；`replace` 的 `id` 分别为 `../../evil`、`a/b`、`UPPER`、空串、65 个 `a`；引擎用 `default_engine`（对 `.kiana` 一律 Ask）。When 每次执行；Then 返回 `MemoryError::PermissionDenied`，消息以 `invalid memory entry id: ` 开头。（若 id 校验发生在引擎之后，同一批会变成 `interactive memory approval ...` 的 Ask 拒绝；测试用消息区分，无需计数引擎调用。）
- 验证方式：`memory_wiring.rs` 模块内测试 `invalid_memory_id_is_denied_before_engine`；命令 `cargo nextest run -p kiana-session -E 'test(invalid_memory_id_is_denied_before_engine)'`。
- 通过判据：五例错误串均以 `invalid memory entry id: ` 开头且不含 `interactive memory approval`；`memory_root` 之外不存在 `evil.md`/`a.md` 之类文件（遍历 temp 父目录断言）；审计没有 applied 记录。

### WP11-AC06 AllowAlways(Session) 覆盖后续写入

- 场景：交互 harness，权限默认、memory 指向 temp、`writes.rememberApproval=true`。**必须用文件后端 settings**：把 `{"permissions":{"mode":"default"},"memory":{"enabled":true,"writes":{"rememberApproval":true}}}` 写到 `<agent_dir>/settings.json`（用户层，`SettingsManager::create` 必读；**不要**写项目层 `.kiana/settings.json`——harness 里项目设置可能未受信而被忽略），再以 `HarnessOptions{ settings_manager: Some(SettingsManager::create(&cwd, &agent_dir)), settings: None, memory: Some(...), .. }` 构造（`tests/common/mod.rs:258-300`：`settings_manager` 优先于内存 `settings`；用内存 `settings` 时没有文件可对照，测不了「不写 settings 文件」）。注入 `ScriptedUi::new(vec![Some("Always allow"), Some("This session")], vec![])`。第一次 `memory add`（faux tool turn）→ 弹卡并允许；第二次 `memory add`（同一会话）→ **不再弹卡**。新建第二个 harness（同一 cwd/agent_dir/memory 根）→ 再次弹卡。全程对 `<agent_dir>/settings.json` 做 `fs::read` 与 `metadata().modified()` 的前后比对。
- 验证方式：`crates/kiana-session/tests/memory_wiring_integration.rs` 新增 `allow_always_session_approves_subsequent_memory_writes`；用 `faux_tool_response(memory_tool_call(args), StopReason::ToolUse)`（仿 `probe_tool_call` :244-256 构造 `ToolCall{name:"memory",...}`）；`bind_extensions(ExtensionBindings{ ui_context: Some(ui.clone()), ..Default::default() })`。命令：`cargo nextest run -p kiana-session -E 'test(allow_always_session_approves_subsequent_memory_writes)'`。
- 通过判据：`ui.select_count()==2`（仅第一轮两次选择；第二层选项为 `["This session"]`）；`MEMORY.md` revision 2 且两 entry 都在；`<agent_dir>/settings.json` 的字节与 mtime 前后 `assert_eq!` 相等（用 `std::fs::read` 与 `metadata()`，不借助外部命令）；第二个 harness 的 `select_count()==2`。

### WP11-AC07 权限层显式关闭 → Trusted；无引擎 → fail-closed

- 场景 A：`permissions_disabled=true`、memory enabled，工具 `add` 正文含 `sk-ant-api03-AAAA...` 形态 secret → 写入成功，落盘正文为 `[REDACTED_API_KEY]`（`crates/kiana-memory/src/redact.rs:31-89` 的 `anthropic_key` 规则把 `sk-ant-[A-Za-z0-9_\-]{20,}` 换成 `[REDACTED_API_KEY]`，**不是** `[REDACTED]`；后者只用于 openai/gh/slack/google/aws/bearer/secret_assignment 等规则），audit 记录 `redactions>=1`。场景 B：无引擎且 `permissions_disabled=false` → 工具 `add` 返回错误，串含 `memory writes require the permission layer to be enabled`，无 topic 文件。
- 验证方式：`memory_wiring.rs` 模块内 `trusted_writes_when_permissions_disabled_are_audited_and_redacted`、`memory_writes_fail_closed_without_engine`；命令 `cargo nextest run -p kiana-session -E 'test(trusted_writes_when_permissions_disabled) | test(memory_writes_fail_closed_without_engine)'`。
- 通过判据：A 文件内容不含原 secret、audit `redactions>=1` 且 `outcome=applied`；B 无文件、错误串精确匹配、`enable_permission_gate` 之后同请求成功（证明 `DenyUntilEngine → Engine` 转换可用）。

### WP11-AC08 `/memory` status/list/show/audit + 用法错误 + 只读无副作用 + 注册表 26

- 场景：temp cwd 无 `.kiana`；`/memory` → `Memory: enabled...` 或 `Memory: disabled` 两行（按 settings）；`/memory status` 在两个 scope 行显示 `(not initialized)`；`/memory list` → `Project memory is not initialized (<root>).`；`/memory show nope` → `Memory entry not found: nope (project scope). Try "/memory list".`；`/memory bogus` → 用法行；跑完断言 `<cwd>/.kiana` 不存在。再 seed 一条 entry 后 `/memory list`/`show`/`audit` 输出固定形状。
- 验证方式：新文件 `crates/kiana-interactive/tests/interactive_mode_memory.rs`，用 `crates/kiana-interactive/tests/common/mod.rs:954` 的 `RuntimeHostOptions{cwd, agent_settings: Some(json!({"memory":{...}})), ..}`；测试名 `memory_command_status_list_show_audit`、`memory_command_usage_and_missing_entry`、`memory_command_does_not_create_directories`；命令 `cargo nextest run -p kiana-interactive -E 'test(memory_command_)'`。注册表：`cargo nextest run -p kiana-core -E 'test(table_has_the_26_builtin_entries_in_order) | test(argument_hints_match_the_builtin_table) | test(builtin_table_matches_the_ts_golden_fixture) | test(serialization_round_trips_the_fixture)'`。
- 通过判据：交互测试三例 exit 0，输出串逐字匹配第 7 节；`assert!(!cwd.join(".kiana").exists())`；核心测试断言 26 项顺序（`memory` 紧跟 `compact`）、`memory` 的 hint 与 `argument_hints_match_the_builtin_table` 的期望一致、fixture 字节一致；`docs_only_commands_are_not_in_the_table` 仍通过。

### WP11-AC09 `/memory edit` 往返与拒绝路径

- 场景：seed entry `deploy-rule`；编辑器脚本（test 内生成的可执行 shell 脚本，参数为文件路径）分别：A 把正文改成 `updated body` 并保留 frontmatter → 成功，`Updated memory entry deploy-rule (revision 2, project scope).`，文件 revision 2、正文更新；B 写入非法 frontmatter → 失败，`state/rejected-edits/` 下出现 `<id>-<ts>.md`，原文件字节不变；C 改写 `id:` → `Memory entry id cannot be changed`；D 退出码 1 → `External editor failed; memory entry was not updated.`，无写；E 在 stage 与 approve 之间由测试线程改写文件 → `PinnedEntryChanged` 对应文案 `run the command again`。
- 验证方式：`crates/kiana-session/tests/memory_edit.rs`（新）测试 `memory_edit_round_trip`、`memory_edit_rejects_invalid_format`、`memory_edit_rejects_id_change`、`memory_edit_editor_failure`、`memory_edit_pinned_change_retries`；通过 `MemoryAdmin::replace_from_text` 与 `MemoryService::stage_replace/approve` 直接驱动（不依赖真实 TTY），交互层只测 `test_handle_memory_command("edit ...")` 的分发。命令：`cargo nextest run -p kiana-session -E 'test(memory_edit_)'`。
- 通过判据：五例 exit 0；A/D 的文件字节与 revision；B 的 rejected 文件存在且原文件 digest 不变；C 的 id 不变；E 返回 `PinnedEntryChanged`；所有失败路径不产生 audit `applied`。

### WP11-AC10 `kiana memory list|show|audit --json` 字节稳定 + 只读 + 退出码

- 场景：seed 两个 scope（project 2 条、user 1 条）；`list --json`、`show deploy-rule --json`、`audit --scope project --json` 各输出固定 JSON；`list --json` 在空目录不创建 `.kiana`；`show missing` → exit 1 + stderr `Memory entry not found: missing (project scope). Try --scope user.`；`--scope bogus` → exit 1 + 用法；corrupt `MEMORY.md` 的 `list` → exit 1 + `Error: memory index is corrupt (backup: <path>)`。
- 验证方式：新文件 `crates/kiana-coding-agent/tests/memory_cli.rs`（`kiana-coding-agent` 新增 dev-dependency `kiana-memory`，用于 seed）；直接调 `memory_cli::handle_memory_command` 并用 `Output::capture()` 捕获提示文本（照 `crates/kiana-coding-agent/tests/package_command_paths.rs:105-113,155-170` 的 `runtime(&Output)` 与 `run_with_extensions` 模式），`insta::assert_snapshot!("memory_cli_list_json", stdout)`、`memory_cli_show_json`、`memory_cli_audit_json`；退出码断言。命令：`cargo nextest run -p kiana-coding-agent -E 'test(memory_cli_)'`。
- 通过判据：三个 `.snap` 提交并通过；JSON 键顺序即 `serde_json::json!` 的插入序（`enabled` 在 `autoExtract` 前等，按第 6 节形状）；数字经 `kiana_json::stringify` 格式化（无 `1.0`）；只读命令后 `.kiana` 不存在；退出码矩阵 0/1 如场景。

### WP11-AC11 `kiana memory rebuild` 自愈/幂等/版本门

- 场景：A `MEMORY.md` 写入垃圾 → `rebuild` exit 0，输出 `Rebuilt project memory index: 2 entries, revision 1.`，`MEMORY.md.bak` 存在且内容为原垃圾，重建后可被 `list` 解析；B 立即再跑 → `Project memory index is up to date (revision 1).`，无新 `.bak`、mtime 不变；C 首行改为 `<!-- kiana-memory-format: 99 -->` → 无 `--force` exit 1，串含 `unsupported format version 99`；D 加 `--force` → exit 0，先备份（输出 `Backed up previous index to <path>.`）再重建；E scope 目录不存在 → exit 1 `Project memory is not initialized (<root>).` 且不创建目录；F（kill -9 残留恢复）在索引可解析的前提下，手工放入 `atomic_write` 会留下的临时文件 `.MEMORY.md.tmp.99999.0`（内容截断，见 `store.rs:1069-1105` 的命名 `.‹file›.tmp.‹pid›.‹counter›`）、空的 `state/audit.lock` 与 `.memory.lock` 残留，再跑 `rebuild`/`list` → 均 exit 0，不出现 `memory lock timed out`，残留临时文件不影响读取；G（回滚）把 D 产出的 `MEMORY.md.bak` 复制回 `MEMORY.md` → `list` 重新报 `unsupported format version 99`（证明备份可用于回滚），删除 `.bak` 后 `rebuild --force` 可再次恢复。
- 验证方式：`crates/kiana-coding-agent/tests/memory_cli.rs` 的 `memory_rebuild_recovers_corrupt_index`、`memory_rebuild_is_idempotent`、`memory_rebuild_requires_force_for_unsupported_version`、`memory_rebuild_absent_scope_errors`、`memory_rebuild_survives_crash_leftovers`、`memory_rebuild_backup_can_roll_back`；同时在 `crates/kiana-memory/tests/index_and_validation.rs` 补 `rebuild_index_with_tolerates_corruption_and_is_idempotent`（store 级）。命令：`cargo nextest run -p kiana-coding-agent -E 'test(memory_rebuild_)'`、`cargo nextest run -p kiana-memory -E 'test(rebuild_index_with_)'`。
- 通过判据：七例 exit code 与输出串逐字匹配；`.bak` 路径与内容；幂等时 revision 不变、无第二次备份、无新审计记录；E 后目录仍不存在；D 的备份先于写入（备份内容为版本 99 的原文）；F 中残留 `.MEMORY.md.tmp.*`/`audit.lock`/`.memory.lock` 不阻止任何命令、不误报 LockTimeout 且被后续写入覆盖或忽略；G 回滚后的错误码与文案与 C 完全一致。

### WP11-AC12 `/reload` 与 `refresh_memory()` 刷新快照

- 场景：会话在线（memory enabled，project scope temp）；外部进程用 `MemoryService::trusted` 往同一根写一条 `deploy-rule2`；`session.refresh_memory()` → `true`，`session.memory_prompt_index()` 含 `deploy-rule2`；紧接着再调 → `false`；`AgentSession::reload(None)` 在**未启动 runner** 的情况下也能刷新（构造后直接 reload，断言 prompt index 更新，且 reload 返回 `Ok(())`）。
- 验证方式：新文件 `crates/kiana-session/tests/memory_reload.rs` 测试 `refresh_memory_reloads_snapshot`、`reload_refreshes_memory_before_no_runner_return`；既有交互 reload 文案由 `cargo nextest run -p kiana-interactive -E 'test(reload)'` 守护（`crates/kiana-interactive/tests/interactive_mode_reload.rs` 现有 16 个测试、22 处断言不得改动）。
- 通过判据：两测试 exit 0；`refresh_memory()` 返回值 true→false；prompt index 包含新 entry；交互 reload 测试全绿（无断言改动）。

### WP11-AC13 headless fail-closed 默认与放行变体

- 场景：无 UI harness（`ui_context` 未绑定）：A 默认 `requireApproval=true`、`autoApproveSources=["extraction"]` → `memory add` 工具结果为错误，串含 `no UI is available` 与 `autoApproveSources`；B `autoApproveSources=["extraction","tool"]` → 成功；C `requireApproval=false` → 成功；D 提取（source=Extraction）在 A 配置下仍成功（默认 auto-approve）。
- 验证方式：`crates/kiana-session/tests/memory_wiring_integration.rs` 的 `memory_tool_fails_closed_without_ui`、`memory_tool_allowed_when_tool_source_auto_approved`、`memory_tool_allowed_when_approval_not_required`、`extraction_allowed_without_ui_by_default`；命令 `cargo nextest run -p kiana-session -E 'test(memory_tool_fails_closed_without_ui) | test(memory_tool_allowed_when_tool_source_auto_approved) | test(memory_tool_allowed_when_approval_not_required) | test(extraction_allowed_without_ui_by_default)'`。
- 通过判据：A 无 topic 文件、错误串精确；B/C 文件存在且 audit applied；D 提取成功（与 AC03 共享断言辅助）。

### WP11-AC14 兼容性（旧配置/旧数据/提示字节）

- 场景：A 只设 `KIANA_MEMORY=1`（无 settings 块）→ `memory_enabled()==true`、`auto_extract==false`，行为与现状一致；B `memory` 块存在时 `KIANA_MEMORY=0` 不生效；C 已提交的 v1 数据 fixture（新目录 `crates/kiana-session/tests/fixtures/memory/v1/`，含 `MEMORY.md`、`topics/deploy-rule.md`、`audit.jsonl`、`state/*`）经 `MemoryAdmin::list` 输出 snapshot `memory_v1_listing`，与手工编写的期望完全一致；D scope 无 `memory_summary.md` 时 `system_prompt_index()` 字节与基线 snapshot `memory_prompt_without_summary` 相同；E 有 summary 时追加 `<memory-summary>` 块（snapshot `memory_prompt_with_summary`）。
- 验证方式：`crates/kiana-session/tests/memory_compat.rs`（新）的 `env_only_configuration_still_works`、`settings_block_ignores_env`、`v1_fixture_lists_unchanged`、`system_prompt_bytes_unchanged_without_summary`；`insta::assert_snapshot!` 三个快照。命令：`cargo nextest run -p kiana-session -E 'test(memory_compat_) | test(v1_fixture_lists_unchanged) | test(system_prompt_bytes_unchanged_without_summary)'`、`cargo nextest run -p kiana-memory -E 'test(read_summary)'`。
- 通过判据：A/B 字段断言；三个 `.snap` 提交且 D 与改动前基线**逐字节**相同（改动前先跑一次存基线的方法写在测试注释里）；C 的 revision/entries/审计字段与 fixture 一致；旧 `MEMORY.md` 的 `<!-- kiana-memory-format: 1 -->` 未被改写。

### WP11-AC15 死代码清理与 lint/DoD

- 场景：完成后 `memory_wiring.rs` 无 `#[allow(dead_code)]`；`MemoryService::stage_replace`/`approve` 有生产调用方（`/memory edit`、`kiana memory edit`）；`MemoryStore::read_summary` 有生产调用方（`prompt_section`）；`MemoryService::trusted` 有生产调用方（admin 写）。
- 验证方式：`grep -n "allow(dead_code)" crates/kiana-session/src/memory_wiring.rs` 输出为空；`grep -rn "stage_replace\|\.approve(" crates/kiana-session/src crates/kiana-coding-agent/src` 至少各一处非测试命中；`cargo clippy -p kiana-memory -p kiana-session -p kiana-core -p kiana-interactive -p kiana-coding-agent` 的输出中没有 `warning:` 行指向本包新增/修改文件（`grep -E "warning:" -A2` 人工核对）；`cargo test --doc -p kiana-session -p kiana-memory`；`cargo fmt --check -p kiana-session -p kiana-memory -p kiana-core -p kiana-interactive -p kiana-coding-agent`。
- 通过判据：grep 计数 0/≥1 如述；clippy 无新增 warning（对照改动前 `cargo clippy` 记录）；doctest exit 0；fmt `--check` exit 0（**不得**运行 `cargo fmt` 改文件）。

### WP11-AC16 并发写者的锁超时（业务文件零写入）

- 场景：project scope 根为 temp。测试先用 `kiana_memory::lock::FileLock::acquire(&paths.lock_path, Duration::from_secs(5))` 持有 `.memory.lock`（路径见 `config.rs:240`；`lock` 是 `pub mod`，同进程两个 open file description 在 flock 下互斥）。A：用 `MemoryConfig{ lock_timeout: Duration::from_millis(100), ..Default::default() }` 打开 store 与 `MemoryService::trusted`，`apply(add)` → `MemoryError::LockTimeout{..}`，`Display` 匹配 `^memory lock timed out after \d+ ms at `（`error.rs:132-140`；`lock.rs:36+` 的 `FileLock::acquire`）；`rebuild_index(now)` 同样 `LockTimeout`。B：超时前后比对 `MEMORY.md`、`topics/`、`state/` 的业务文件（文件集合 + 字节）→ 完全不变；`audit.jsonl` **允许**新增一条 `outcome=rejected` 记录（审计走独立的 `audit.lock`，不受 `.memory.lock` 保护；`lock.rs:1-6` 的「不写任何字节」只承诺受保护文件）。C：drop 锁后同参数 `apply` 成功，`MEMORY.md` revision 恰为 1，`topics/` 只有 1 个新文件。D（CLI）：settings 写 `{"memory":{"enabled":true,"lockTimeoutMs":100}}`、`.memory.lock` 由测试持有 → `kiana memory rebuild` exit 1，stderr 一行含 `memory lock timed out after`，`MEMORY.md` 字节不变。
- 验证方式：新文件 `crates/kiana-memory/tests/lock_timeout.rs` 的 `write_lock_timeout_does_not_touch_disk`；`crates/kiana-coding-agent/tests/memory_cli.rs` 的 `memory_rebuild_reports_lock_timeout`（先 `FileLock::acquire` 同一 `.memory.lock`，再 `handle_memory_command(vec!["rebuild".into()], options)`）。命令：`cargo nextest run -p kiana-memory -E 'test(write_lock_timeout)'`、`cargo nextest run -p kiana-coding-agent -E 'test(memory_rebuild_reports_lock_timeout)'`。
- 通过判据：A 的错误 variant 与文案正则匹配；B 的 `MEMORY.md`/`topics/`/`state/` 快照相等；C 的 revision 与文件数；D 的退出码 1、stderr 匹配、`MEMORY.md` 字节相等；两测试 exit 0。

### WP11-AC17 文档漂移可测化（`docs/guide/memory.md` 与代码注释一致）

- 场景：`docs/guide/memory.md` 的「当前状态」段仍写「记忆需权限层，否则不可用」这类与实现相反的描述；`crates/kiana-config/src/settings/layers.rs:79` 与 `crates/kiana-session/src/agent_session/setup.rs:45` 的注释写 `~/.kiana/settings.json`（实际 `<agentDir>/settings.json`，后者由 WP03-AC28 负责修）。本次把「文档已按 DoD 第 4 条重写」变成可执行断言。
- 验证：
  1. 新增 `crates/kiana-coding-agent/tests/docs_memory.rs::memory_guide_matches_contract`：`include_str!("../../../docs/guide/memory.md")`，断言必含子串：`"memory.enabled"`、`"autoApproveSources"`、`"/memory status"`、`"kiana memory list"`、`"--memory"`、`"fail-closed"`、`"memory_summary.md"`、`"lockTimeoutMs"`、`"<agentDir>/settings.json"`；
  2. 同测试断言**不含**旧描述子串：`"没有 /memory"`、`"不支持配置"`、`"~/.kiana/settings.json"`。
- 通过：`cargo nextest run -p kiana-coding-agent -E 'test(memory_guide_matches_contract)'` exit 0；重写后的文档仍保留迁移说明一节（从旧版「需权限层」升级的注意事项），该节标题含 `迁移`。
- 负向：把文档回滚到旧版 → 测试红；文案里再出现 `~/.kiana/settings.json` → 测试红。
- 兼容：只改文档 + 新增只读测试，不动运行时代码；不新增依赖；`include_str!` 路径相对 crate 根，测试随 crate 一起编译。

### 完成定义（DoD）

1. WP11-AC01…AC17 全部通过，命令逐条记录在提交说明里。
2. 指定 crate 测试零失败：`cargo nextest run -p kiana-memory`、`-p kiana-session`、`-p kiana-core`、`-p kiana-interactive`、`-p kiana-coding-agent`。
3. `cargo clippy` 对上述 crate 无新增 warning；`cargo fmt --check` 通过（只校验）。
4. 文档更新（逐处）：
   - `docs/guide/memory.md`：重写第 7-9 行「当前状态」，新增 settings 块（含示例 JSON）、优先级表、`/memory` 六个子命令、`kiana memory` 子命令、headless 行为（默认 fail-closed + 两种放行）、`AllowAlways` 的 Session 语义、`memory_summary.md` 注入、重建/编辑语义、写锁超时（`memory.lockTimeoutMs`）行为。
   - `docs/guide/settings.md`：新增 `memory` 段（键、默认、钳制、诊断）。
   - `docs/guide/cli.md`：`--memory`/`--no-memory` 与 `kiana memory list|show|edit|rebuild|audit`（含 `--scope`/`--json`/`--force`、退出码）。
   - `docs/guide/interactive-mode.md` 与 `docs/guide/getting-started.md`：`/memory` 条目（仓库无 `docs/slash-commands.md`，不要新建）。
   - `docs/guide/headless.md`：无 UI 时 memory 写入默认拒绝与放行配置。
   - `docs/guide/README.md:69,103`、`docs/guide/_inventory.md:340-341`：命令/环境变量清单同步。
   - `ARCHITECTURE.md`：`crates/kiana-session` 模块树（:1360-1417）补 `memory_config.rs`、`memory_admin.rs`、`memory_wiring.rs`；`kiana-interactive` 树补 `interactive_mode/commands/memory.rs`；`kiana-coding-agent` 树补 `memory_cli.rs`；依赖边说明（:118-145）记录两处新增 dev-dependency；附录 A 不需新增外部依赖。
5. 不新增外部依赖；仅两处 workspace 内 dev-dependency：`crates/kiana-interactive/Cargo.toml` 与 `crates/kiana-coding-agent/Cargo.toml` 的 `[dev-dependencies]` 加 `kiana-memory = { workspace = true }`。
6. 所有落盘/CLI JSON 走 `kiana_json::stringify`；无 `serde_json::to_string` 新调用（`grep -rn "serde_json::to_string" crates/kiana-session/src/memory_admin.rs crates/kiana-coding-agent/src/memory_cli.rs` 为空）。

## 任务切片

### S1 settings 解析器与接线（2 天）

- 前置：无。
- 目标：新增 `memory_config.rs`（`MemoryWritePolicy`/`MemoryResolution`/`MemoryEnv`/`MemorySettingsInput`/`resolve_memory_settings`/`resolve_memory_settings_for_session`），映射与校验表；`core_init.rs:32` 改接；`AgentSessionConfig`/`CreateAgentSessionOptions` 新增 `memory_enabled_override`；`--memory/--no-memory` 解析与 help golden；`Core.memory_resolution`。解析器自测要锁死不变量 `config.auto_extract == options.auto_extract`；`memory_wiring::env_truthy` 提为 `pub(crate)` 复用。
- 抄写来源：codex `config/src/types.rs:322-458`（结构+默认+逐字段回退）；ClaudeCode `supportedSettings.ts:59-68`（命名与描述）。
- 改动落点：`crates/kiana-session/src/memory_config.rs`（新）、`crates/kiana-session/src/lib.rs`（导出）、`crates/kiana-session/src/agent_session/core_init.rs`、`agent_session/types.rs:670-722`、`agent_session/permissions_api.rs:281-307`、`crates/kiana-session/src/sdk.rs:179-215/793-818`、`agent_session_services.rs:458-500`、`crates/kiana-session/src/memory_wiring.rs:99-106`（`env_truthy` 可见性）、`crates/kiana-coding-agent/src/cli/args.rs:131+/621`、`app.rs` 透传、`tests/args.rs`、`tests/golden/help.txt`、`tests/golden/help_with_extensions.txt`。
- 覆盖 AC：AC01、AC02。
- 完成标志：`memory_settings_precedence_and_mapping`、`memory_settings_validation_fails_closed`、`memory_explicit_options_win_over_settings`、`cli_parses_memory_overrides`、`help_matches_ts_cli_golden` 全绿。

### S2 门状态机 + 自动放行 + Deny 优先 + 入口校验 + 权限关闭 Trusted（2 天）

- 前置：S1。
- 目标：`GateState{DenyUntilEngine,Engine,Trusted}`；`SessionMemoryGate.writes`；`validate_explicit_ids`（显式 id 校验，三态共用）+ `resolve()`（先校验、再全量引擎求值、Deny 立即返回、Ask 后置覆盖）；`authorize`/`evaluate`/`write_authorization` 共用；`ScopeMemory::new` 增 `writes` 参数、`SessionMemory::new_resolved`；`forget` 改 `WriteSource::Tool`。
- 抄写来源：ClaudeCode `extractMemories.ts:171-222,371`（按 source + 路径自动放行）。
- 改动落点：`crates/kiana-session/src/memory_wiring.rs:692-715,719-748,755-773,783-790,1002-1030,1228-1305,1500-1520`、`crates/kiana-memory/src/service.rs:97-125`（如需 `MemoryWriteGate` 文档）。
- 覆盖 AC：AC03、AC04、AC05、AC07。
- 完成标志：AC03/AC04/AC05/AC07 测试全绿；`cargo nextest run -p kiana-session` 既有 memory 测试无回归。

### S3 AllowAlways 与 headless 卡片路径（1 天）

- 前置：S2。
- 目标：`approve_if_needed` 的 `always_scopes`、`record_session_approval`、`AllowAlways` 分支、无 UI 错误文案；`memory_wiring.rs` 的 `run_with_ui` 单一决策路径（预计算 `(request, authorization)`，仅 `NeedsApproval` 弹卡，再 `approve_write` + `apply`）；修订 `kiana-ext-api/src/ui.rs:571-573` 注释。
- 抄写来源：gemini-cli `packages/cli/src/ui/components/messages/ToolConfirmationMessage.tsx:158-166,290-345`（once / session / permanent 三档与受信门控）；卡片协议本身复用本仓 `kiana-ext-api`。
- 改动落点：`crates/kiana-session/src/memory_wiring.rs:1604-1655`、`crates/kiana-ext-api/src/ui.rs:565-628`、`crates/kiana-session/tests/memory_wiring_integration.rs`、`crates/kiana-session/tests/permissions_integration.rs`（复用 `settings_with_permissions` 形态，若需可在 memory 测试文件内复制该 helper）。
- 覆盖 AC：AC06、AC13。
- 完成标志：`allow_always_session_approves_subsequent_memory_writes` 与四个 headless 变体测试全绿；既有 `interactive_mode_permission_card` 测试无回归。

### S4 store 扩展 + 摘要注入（1.5 天）

- 前置：无（与 S1-S3 并行）。
- 目标：`MemoryStore::open_existing`、`read_summary`、`rebuild_index_with`、`StoreRebuildOutcome`；`MemoryService::rebuild_index_with`/`RebuildReport`；`ScopeMemory::prompt_section()` + `system_prompt_index()` 用 section；`after_compaction` 并入摘要变化；写锁超时的库层验证（复用现有 `FileLock::acquire(&paths.lock_path, timeout)` 与 `MemoryConfig.lock_timeout`，不新增 API）。
- 抄写来源：codex `codex-rs/ext/memories/src/prompts.rs:35-64`（摘要按预算截断后注入；内部 :40-41 预算、:46-49 模板、:50-52 截断）；codex `codex-rs/memories/write/src/storage.rs:13-78`（version 头 + 临时文件 + rename 的原子写与 `.bak` 备份）；codex `codex-rs/memories/write/src/workspace_lock.rs:1-35`（跨进程文件锁与超时退避）。
- 改动落点：`crates/kiana-memory/src/store.rs:347-352/520-548/861-897/1060-1105`、`crates/kiana-memory/src/service.rs:369-446`、`crates/kiana-memory/src/lib.rs`、`crates/kiana-session/src/memory_wiring.rs:767-790,896-908`、`crates/kiana-memory/tests/lock_timeout.rs`（新）。
- 覆盖 AC：AC11（store 部分）、AC14、AC15（部分）、AC16（库层 A/B/C）。
- 完成标志：`cargo nextest run -p kiana-memory` 全绿 + 新 store 测试；`write_lock_timeout_does_not_touch_disk` 通过；`system_prompt_bytes_unchanged_without_summary` 快照通过。

### S5 MemoryAdmin 与 AgentSession 访问器（1.5 天）

- 前置：S1、S4。
- 目标：`memory_admin.rs` 的 DTO/错误/方法（status/list/show/audit/rebuild/entry_text/replace_from_text）；`AgentSession::memory_admin()`；`memory_enabled()` 保留、`memory_prompt_index()` 不变；删除 `memory_wiring.rs` 的 `audit()`/`last_extraction()` 死代码并把 `last_extraction` 暴露到 `MemoryStatus`。
- 抄写来源：gemini-cli `packages/core/src/commands/memory.ts:39-98`（三态文案结构）。
- 改动落点：`crates/kiana-session/src/memory_admin.rs`（新）、`crates/kiana-session/src/lib.rs`、`crates/kiana-session/src/agent_session/permissions_api.rs:281-308`、`crates/kiana-session/src/memory_wiring.rs:1083-1097`、`crates/kiana-memory/src/service.rs:812`（复用 `read_audit`）。
- 覆盖 AC：AC08（数据面）、AC10（JSON 形状）、AC15（部分）。
- 完成标志：`memory_edit_round_trip`/`memory_edit_rejects_*`/`memory_edit_pinned_change_retries` 之外的 admin 单测通过；`grep allow(dead_code)` 在 memory_wiring 归零。

### S6 `/memory` TUI 命令 + 注册表 26（1.5 天）

- 前置：S5。
- 目标：`commands/memory.rs`（`handle_memory_command`/`test_handle_memory_command`）；`dispatch_submit` 分支；`pub mod memory;` 与模块文档；注册表插入 `memory`（compact 之后）；fixture 与三个测试更新（`table_has_the_25_builtin_entries_in_order` 改名 26、`argument_hints_match_the_builtin_table`、`serialization_round_trips_the_fixture`），并确保 `docs_only_commands_are_not_in_the_table` 仍通过；`external_editor.rs` 补 `code -w`/`subl --wait` 与失败原因。
- 抄写来源：ClaudeCode `src/commands/memory/index.ts:1-10` + `memory.tsx:15-89`（注册形态与编辑器流程）；gemini-cli `memoryCommand.ts:23-103`（子命令拆分）。
- 改动落点：`crates/kiana-interactive/src/interactive_mode/commands/memory.rs`（新）、`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:43-64/881-1258/1281`、`crates/kiana-core/src/slash_commands.rs:1-236`、`crates/kiana-core/tests/slash_commands.rs:23`、`crates/kiana-core/tests/fixtures/builtin_slash_commands.json`、`crates/kiana-interactive/src/external_editor.rs:42-47,74-160`、`crates/kiana-interactive/tests/interactive_mode_memory.rs`（新）。
- 覆盖 AC：AC08。
- 完成标志：`memory_command_*` 三测 + 核心 26 项测试（含 `argument_hints_match_the_builtin_table` 与 `serialization_round_trips_the_fixture`）全绿。

### S7 `kiana memory` CLI（1.5 天）

- 前置：S5、S6（复用文案与 DTO）。
- 目标：`memory_cli.rs`（子命令、`--scope`/`--json`/`--force`、退出码、ordered JSON）；`app.rs` 第 10.5 步；`create_command_settings_manager` 提升 `pub(crate)`；help Commands 段与末行；`lockTimeoutMs` 映射到解析后的 `MemoryConfig.lock_timeout` 并以「退出码 1 + stderr 原文」呈现 `LockTimeout`；`kiana-coding-agent` dev-dep `kiana-memory` + 测试。
- 抄写来源：gemini-cli `packages/cli/src/ui/commands/memoryCommand.ts:23-103,148-163`（子命令分发与空态文案结构）。
- 改动落点：`crates/kiana-coding-agent/src/memory_cli.rs`（新）、`crates/kiana-coding-agent/src/app.rs:330-343/345-363`、`crates/kiana-coding-agent/src/lib.rs`（若模块需导出）、`crates/kiana-coding-agent/src/package_manager_cli.rs:1918-2026/2059-2090`、`crates/kiana-coding-agent/tests/memory_cli.rs`（新，照 `tests/package_command_paths.rs:105-113,155-170` 的 `Output::capture()` 模式）、`crates/kiana-coding-agent/Cargo.toml:53`、`crates/kiana-coding-agent/tests/golden/help*.txt`。
- 覆盖 AC：AC10、AC11（CLI 部分）、AC16（CLI 部分）。
- 完成标志：`memory_cli_*` 与 `memory_rebuild_*`（含 `memory_rebuild_reports_lock_timeout`）全绿；三个 JSON 快照提交；help golden 通过。

### S8 `/memory edit` + `refresh_memory` + `/reload`（2 天）

- 前置：S5、S6。
- 目标：`replace_from_text` 的 stage→pin→approve 流程与 rejected-edits；`refresh_memory_after_compaction -> bool`；`AgentSession::refresh_memory()`；`reload` 早退前刷新；`/memory edit` 的编辑器停/启接线与文案。
- 抄写来源：ClaudeCode `utils/promptEditor.ts:16-19,31-101,138-188`（编辑器覆盖表、退出码、单尾换行）。
- 改动落点：`crates/kiana-session/src/memory_admin.rs`、`crates/kiana-memory/src/service.rs:305-410`（如需要轻量调整，不改语义）、`crates/kiana-session/src/agent_session/tool_loadout.rs:351-365`、`crates/kiana-session/src/agent_session/extension_api.rs:108-199`、`crates/kiana-session/src/agent_session/permissions_api.rs`（`refresh_memory`）、`crates/kiana-interactive/src/interactive_mode/commands/memory.rs`、`crates/kiana-interactive/src/interactive_mode/input.rs:467-505`（复用编辑流程）、`crates/kiana-session/tests/memory_edit.rs`（新）、`crates/kiana-session/tests/memory_reload.rs`（新）。
- 覆盖 AC：AC09、AC12。
- 完成标志：`memory_edit_*` 五测 + `refresh_memory_reloads_snapshot` + `reload_refreshes_memory_before_no_runner_return` 全绿；`interactive_mode_reload.rs` 无改动且通过。

### S9 文档 + 兼容夹具 + DoD 清扫（1 天）

- 前置：S1-S8。
- 目标：DoD 第 4 条全部文档（含 `docs/guide/memory.md` 的写锁超时 `memory.lockTimeoutMs` 行为段）；v1 fixture 与三个快照；AC14/AC15/AC16 的 grep/clippy/fmt/doctest 清扫；`ARCHITECTURE.md` 模块树与依赖说明。
- 抄写来源：无（文档自写）。
- 改动落点：`docs/guide/memory.md`、`settings.md`、`cli.md`、`interactive-mode.md`、`getting-started.md`、`headless.md`、`README.md:69,103`、`_inventory.md:340-341`、`ARCHITECTURE.md:118-145/1360-1417/1523/1542`、`crates/kiana-session/tests/fixtures/memory/v1/**`、`crates/kiana-session/tests/memory_compat.rs`（新）。
- 覆盖 AC：AC14、AC15、AC16（文档部分）。
- 完成标志：DoD 1-6 全部勾选；`cargo nextest run -p kiana-memory -p kiana-session -p kiana-core -p kiana-interactive -p kiana-coding-agent` 零失败；`cargo fmt --check` 与 clippy 记录归档。

## 依赖与开放问题

### 依赖

- **WP01 配置真源（硬）**：`memory` 块必须从合并层读取，`MergedConfig::value()`（`crates/kiana-config/src/settings/layers.rs:583`）与 `origin(key_path)`（:596-610）是解析器输入；若 WP01 未落地，本包用 `settings.raw("memory")` 临时兜底，但 origin 诊断会退化为 `Unknown`（需在 S1 注释标注）。
- **WP02 CLI/profiles（硬）**：`--memory/--no-memory` 依赖 `Args` 与 help golden 的既有管线；子命令分发沿用 `Args` 首 token。
- **WP04 权限规则（硬）**：`SessionMemoryGate` 的 Ask/Deny 判定、`approval_can_persist`、受保护 `.kiana` 语义都来自 `crates/kiana-permissions/src/policy.rs`；若 WP04 改动规则求值顺序，本包 AC04 的用例需同步。
- **WP03 配置诊断热加载（软）**：`memory:` 诊断复用 `config_diagnostics` 通道（`core_init.rs:246-264`）；WP03 若引入统一诊断结构，S1 的诊断字符串需映射进去。
- **WP13 headless/SDK（软）**：`CreateAgentSessionOptions.memory_enabled_override` 与 headless 的 `--memory` 一致；AC13 的 fail-closed 语义是 WP13「headless 单结果契约」的前置条件之一。
- **WP15 命令与 TUI（硬）**：`dispatch_submit` 的冻结 if-chain、`BUILTIN_SLASH_COMMANDS` 表与 fixture、`show_panel_text`/`show_warning`、`RuntimeHostOptions` 测试宿主都由该包维护；本包只做增量。
- 相关但不阻塞：WP07 项目信任门（决定项目层 settings 是否被读取，从而影响 `memory` 块的项目层可见性）；WP10 项目指令（共享 system prompt 记忆段与指令段的顺序，不得互相覆盖）；WP12 子代理（`definition.memory` 仍不消费，本包不处理）；WP14 会话检查点（无会话 schema 变化）；WP20 集成（收口全链路 e2e）；WP21 控制面协议（若暴露 `/memory` 的 RPC 投影，复用本包 DTO）；WP22/WP23 桌面（消费 `kiana memory --json` 形状）。

### 开放问题

1. **settings 显式开启 memory 时 `autoExtract` 的默认值**：本计划取 `false`（沿用 `MemoryConfig::default()`），只有显式写 `autoExtract: true` 才跑后台提取。若产品希望「开启记忆即开启提取」，需要改默认并同步 AC01/AC03。建议：保持 `false`，在 `/memory status` 与文档里提示。
2. **`autoApproveSources` 默认 `["extraction"]`**：这是让「权限层开启 + autoExtract」开箱可用的最小默认；代价是后台提取无需人工批准。建议：采纳，并在文档明示可用 `[]` 关闭、引擎 Deny 仍然优先。
3. **`permissions_disabled=true` 时把 memory 写入视为 Trusted**：等价于用户显式选择「无权限层」，本计划保留脱敏与审计。若安全侧要求「关闭权限层也必须拒绝 memory 写」，则 AC07 场景 A 改为拒绝。建议：采纳 Trusted（否则与「关闭权限层」的语义自相矛盾）。
4. **headless 默认 fail-closed**：无 UI 时 `memory` 工具写默认拒绝，需 `autoApproveSources:["tool"]` 或 `requireApproval:false` 才可用。建议：采纳，避免无审批的静默写入；文档给出两种放行写法。
5. **`memory_summary.md` 注入默认开启**：只在文件非空时注入，并截断 4000 字符。若担心提示注入，可加 `memory.recall.includeSummary=false`。建议：默认注入，不新增配置键（本包范围外再加开关）。
6. **损坏索引自愈 vs `--force`**：`CorruptIndex` 自动备份+重建；`UnsupportedFormat` 必须 `--force`。建议：采纳（损坏恢复是用户预期；未知版本涉及数据语义，必须显式）。
7. **用户发起的写（rebuild/edit）绕过权限卡**：`/memory rebuild`、`/memory edit`、`kiana memory edit|rebuild` 走 `MemoryService::trusted`（仍脱敏+审计）。若要求这些写也弹卡，则交互路径需额外卡片且 TUI/CLI 语义不一致。建议：采纳 Trusted，理由是「用户主动输入命令」本身即批准。
8. **项目/本地层不能设置 `memory.root`/`userRoot`**：防止仓库通过 `.kiana/settings.json` 把记忆写盘指向任意路径。若未来要允许项目自定义记忆目录，需要 WP07 信任门 + 目录白名单。建议：本包禁止，只允许 User/Cli/Managed/Enterprise 层。
9. **运行时 `/memory enable|disable`**：本包不做，要求重启；命令只打印提示。建议：延后到 WP15 的配置热加载一体实现。
10. **`--memory-dir`**：不做；目录通过 `memory.root`/`memory.userRoot` 配置。建议：不新增 CLI 参数，避免与 settings 优先级再叠一层。
11. **memory 禁用时 `/memory list` 是否展示 user scope**：本计划 `status` 总是展示两个 scope 的只读状态，`list` 在禁用时也允许（只读）。建议：允许，便于用户排查；若产品要求禁用时命令整体不可用，则 AC08 需改。
12. **审批粒度只到 Session**：`AllowAlways` 只注册会话级 `(scope, source)`，不写项目/本机 settings；新会话重新询问。若用户期望「记住这个项目的选择」，需要新增 `memory.writes` 的持久化审批存储（跨会话），属安全敏感变更。建议：本包只做 Session，跨会话持久化另行立项。
13. **`/memory edit` 是否允许编辑 `MEMORY.md` 本身**：本计划只编辑 `topics/<id>.md`，索引由 `rebuild` 重建，避免破坏严格机器格式。建议：采纳；若需要手工改索引，走 `rebuild --force`。
