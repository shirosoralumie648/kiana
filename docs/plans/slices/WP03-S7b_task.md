# WP03-S7b：配置热加载的应用层、会话订阅与信任门

【上一切片已提交（527781aee827d52c61e8ee560aa061fc02999790）：WP03-S7a ConfigChange hook 事件、policy 来源与不可阻塞降级】

## 目标

外部修改设置文件后，运行中的会话要在不重启的前提下依次完成：跑 `ConfigChange` hooks 做准入 →
过项目信任门 → 重载配置并重建 hook runner / 工作区层栈 / 配置快照 → 向事件流发出
`config_changed`。headless 会话同样生效；interactive 的主题刷新与提示留给 S7c。

本片的验收行为：

1. 外部编辑 user settings（`theme` 从 `dark` 改成 `light`）后，会话在 1 秒内完成重载：
   `settings_config_fingerprint()` 变化，事件流出现恰好一条
   `config_changed { source: "user_settings", applied: true, blockReason: null }`，
   不需要任何 UI 参与。
2. user settings 里配置的 `ConfigChange` hook 返回 deny / exit 2 时，本次变更**不应用**：
   `applied: false`、`blockReason` 是 hook 给出的原因、指纹不变，并写一条
   `action: "blocked"` 的配置审计（`actor: "session"`）。
3. `ConfigChange` hook 超时不算阻塞：照常重载、`applied: true`，并产生一条含
   `timed out` 的 warning 通知。
4. 项目未受信（`set_project_trusted(false)`）时，项目设置文件的变更永不应用：
   `applied: false`、`blockReason` 固定为
   `"project settings changed but the project is not trusted"`，并写一条
   `action: "skipped"` 的配置审计。
5. policy 层（managed settings）里的 deny hook 不阻塞配置变更：runner 按 S7a 的规则把
   deny 降级为 Passthrough 并产生含 `downgraded` 的 warning，变更照常应用。

## 切片说明

WP03-S7 原为一片，实际拆成三片：S7a（hooks 层，已提交）、**S7b（本片：config 应用层 +
session 订阅与信任门 + headless）**、S7c（interactive 主题刷新与提示）。本片不碰 TUI。

关键架构决定（实现时不要偏离）：

- **watcher 的监听目标由 `SettingsManager` 自己决定**（新增 `SettingsWatchSource`：
  cwd、agent_dir、`ConfigPaths`），与会话 cwd 解耦。测试因此可以把 manager 放进独立
  tempdir 注入 `HarnessOptions.settings_manager`，不必让会话 cwd 与 manager cwd 一致。
- **信任门只有一处**：`SettingsManager::apply_external_change`。Project/Local 层在项目
  未受信时跳过并写 skipped 审计；其它层或已受信时调用 `reload()`。
- **hooks 在重载之前**用旧 runner 判定；阻止时写 blocked 审计并发出
  `config_changed(applied=false)`，不重载。
- **watcher 在会话线程的常驻 `LocalSet` 上运行**（`session_local_set()`）。watcher 本体与
  消费循环都持 `CancellationToken`（`Core::config_watch_cancel`）；消费循环持
  `Weak<Core>`，会话释放后自然退出。
- **`SettingsWatcher::start` 必须在 `new_with_env` 内同步调用**，保证在会话构造返回前
  记录 `last_keys` 快照；否则构造后立即发生的编辑会被当成初始状态而漏报。

## 实现要求

### D1 `kiana-config`：监听目标与访问器

文件：`crates/kiana-config/src/settings/mod.rs`。

1. 在 `SettingsManagerCreateOptions` 定义附近新增：

   ```rust
   /// 文件后端的监听目标：watcher 需要的 cwd、agent dir 与四层路径。
   ///
   /// 由构造器从**自身的** cwd/agent_dir/paths 生成，与会话 cwd 无关；
   /// 内存后端（`from_storage_with_options`）没有监听目标。
   #[derive(Clone, Debug, PartialEq, Eq)]
   pub struct SettingsWatchSource {
       pub cwd: PathBuf,
       pub agent_dir: PathBuf,
       pub paths: ConfigPaths,
   }
   ```

2. `Shared` 新增字段 `watch_source: Option<SettingsWatchSource>`。

3. 私有 `from_storage_with_paths` 增加第 7 个参数
   `watch_source: Option<SettingsWatchSource>`，并在构造 `Shared` 时写入该字段。

4. 三个调用点：

   - `create_with_policy_and_options`（约 :1822）：传
     `Some(SettingsWatchSource { cwd: resolved_cwd.clone().into(), agent_dir: resolved_agent_dir.clone().into(), paths: ConfigPaths { user_settings: PathBuf::from(storage.global_settings_path()), ..ConfigPaths::default() } })`。
     注意此时 `storage` 还是 `Arc<FileSettingsStorage>`（尚未 erase 成 `dyn`），可以在
     移动前先取一次 `global_settings_path()`；用户路径必须与 storage 实际读写目标一致，
     不能直接用 `ConfigPaths::default()` 的 home 路径。
   - `create_with_config_paths_and_policy`（约 :1866）：传 `Some`，
     `cwd: PathBuf::from(&cwd)`（该函数里 `cwd` 是 `resolve_from_cwd` 之后的 String），
     `agent_dir: resolved_agent_dir.clone().into()`，
     `paths: ConfigPaths { user_settings: user_path.clone(), ..paths.clone() }`
     （`user_path` 已做 `std::path::absolute`，watcher 报告的 `file` 与它一致）。
   - `from_storage_with_options`（约 :1909）：传 `None`（内存/任意后端没有文件监听目标）。

5. 新增两个公开访问器（放在构造区或 `reload` 附近）：

   ```rust
   /// 文件后端的监听目标；内存后端返回 `None`。
   pub fn watch_source(&self) -> Option<SettingsWatchSource> {
       self.shared.watch_source.clone()
   }

   /// 设置管理器自己的 agent dir（配置审计与 watcher 心跳所在目录）。
   pub fn agent_dir(&self) -> PathBuf {
       self.shared.agent_dir.clone()
   }
   ```

### D2 `kiana-config`：`ConfigChangeOutcome` 与 `apply_external_change`

文件：`crates/kiana-config/src/settings/watch.rs` 与 `mod.rs`。

1. `watch.rs` 在 `ConfigChange` 之后新增（**不** derive serde）：

   ```rust
   /// 一次外部配置变更经过信任门与重载后的结果。
   #[derive(Clone, Debug, PartialEq, Eq)]
   pub struct ConfigChangeOutcome {
       /// 原始变更。
       pub change: ConfigChange,
       /// 是否已重载生效。
       pub applied: bool,
       /// 未生效的原因（项目未受信等）。
       pub block_reason: Option<String>,
       /// 审计写入失败的告警；不影响 `applied`。
       pub audit_warning: Option<String>,
   }
   ```

2. `mod.rs` 在「重载 / 覆盖 / 错误」段、`reload()` 之前新增：

   ```rust
   /// 应用一次外部配置变更：Project/Local 层在项目未受信时跳过并写审计，否则重载。
   ///
   /// hooks 的准入由会话层在调用本方法之前完成；本方法只负责信任门与重载。
   pub async fn apply_external_change(
       &self,
       change: &watch::ConfigChange,
   ) -> watch::ConfigChangeOutcome {
       let untrusted_project = matches!(
           change.scope,
           ConfigLayerSource::Project | ConfigLayerSource::Local
       ) && !self.is_project_trusted();
       if untrusted_project {
           let reason = "project settings changed but the project is not trusted".to_string();
           let entry = audit::ConfigAuditEntry::new(
               audit::ACTOR_SESSION,
               audit::AuditAction::Skipped,
               Some(change.scope.as_str().to_string()),
               audit::AuditResult::Skipped,
           )
           .with_file(Some(change.file.display().to_string()))
           .with_detail(serde_json::json!({ "reason": reason.clone() }));
           let audit_warning = audit::append(&self.shared.agent_dir, &entry)
               .err()
               .map(|error| error.to_string());
           return watch::ConfigChangeOutcome {
               change: change.clone(),
               applied: false,
               block_reason: Some(reason),
               audit_warning,
           };
       }
       self.reload().await;
       watch::ConfigChangeOutcome {
           change: change.clone(),
           applied: true,
           block_reason: None,
           audit_warning: None,
       }
   }
   ```

   语义要点：System/Managed/Enterprise/User 层不受项目信任影响；Local 与 Project 同门。
   `reload()` 保持 `pub async fn reload(&self)` 签名不变。

### D3 `kiana-config`：`ACTOR_SESSION`

`crates/kiana-config/src/settings/audit.rs` 在 `pub const ACTOR_CLI: &str = "cli";` 之后新增：

```rust
pub const ACTOR_SESSION: &str = "session";
```

### D4 会话事件：`config_changed`

文件：`crates/kiana-session/src/agent_session/types.rs`。

1. 在 `HookNotification` 变体之后新增（枚举已有
   `#[serde(tag = "type", rename_all_fields = "camelCase")]`，JSON 键为
   `type/file/source/keys/applied/blockReason`）：

   ```rust
   /// 一次外部配置变更已被处理（S7b）。
   ///
   /// `source` 与 `ConfigChange` hook stdin 的 `source` 一致；`applied` 为假时
   /// `block_reason` 给出原因（hook 阻止、项目未受信等）。
   ConfigChanged {
       file: String,
       source: String,
       keys: Vec<String>,
       applied: bool,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       block_reason: Option<String>,
   },
   ```

2. `crates/kiana-session/tests/common/mod.rs::event_type_name` 补一条：
   `AgentSessionEvent::ConfigChanged { .. } => "config_changed",`。
   `rpc_print` 与 `interactive` 的事件 match 已有 `other =>` / `_ => {}` 兜底，不要改。

### D5 Core：配置快照可热更新

文件：`crates/kiana-session/src/agent_session/mod.rs`、`core_init.rs`、
`builtin_tools.rs`、`permissions_api.rs`、`recovery_api.rs`。

1. `mod.rs`：在 `Core` 定义之前新增

   ```rust
   /// 可在运行期整体替换的配置快照（外部配置变更后重建）。
   ///
   /// 不含 effective env、profile 选择与执行策略——这些不随热加载变化。
   struct ConfigSnapshot {
       fingerprint: String,
       origins: std::collections::BTreeMap<String, ConfigLayerSource>,
       diagnostics: Vec<String>,
   }
   ```

2. `mod.rs` 的 `Core`：删除 `config_fingerprint`、`config_origins`、`config_diagnostics`
   三个字段，改为：

   ```rust
   /// 会话当前的配置快照；外部配置变更后整体替换。
   config_snapshot: Mutex<ConfigSnapshot>,
   /// 配置快照里不随重载变化的后缀诊断（env、prebuilt、memory、recovery、执行所有权）。
   config_diagnostics_tail: Vec<String>,
   /// 外部配置 watcher 的取消令牌；`dispose` 时取消。
   config_watch_cancel: CancellationToken,
   ```

   `config_profile` 保留原样（profile 不做热切换）。`CancellationToken` 已在 `mod.rs`
   导入，无需新增 use。

3. `core_init.rs`：把当前 `:246-267` 的组装改成先构建 tail、再拼 prefix：

   ```rust
   let config_fingerprint = effective_config.fingerprint().to_string();
   let config_origins = effective_config.origins().clone();
   let mut config_diagnostics_tail: Vec<String> = effective_env
       .diagnostics()
       .iter()
       .map(ToString::to_string)
       .collect();
   if warn_prebuilt_runtime {
       config_diagnostics_tail.push(PREBUILT_RUNTIME_ENV_WARNING.to_string());
   }
   if let Some(diagnostic) = memory_diagnostic {
       config_diagnostics_tail.push(diagnostic);
   }
   if let Some(diagnostic) = recovery_diagnostic {
       config_diagnostics_tail.push(diagnostic);
   }
   if let Some(refusal) = &execution_refusal {
       config_diagnostics_tail.push(format!("execution ownership: {refusal}"));
   }
   let mut config_diagnostics: Vec<String> = settings_manager
       .layer_load_diagnostics()
       .into_iter()
       .chain(
           effective_config
               .diagnostics()
               .iter()
               .map(ToString::to_string),
       )
       .chain(config_diagnostics_tail.iter().cloned())
       .collect();
   ```

   hooks 段保持不变（`config_diagnostics.extend(hook_diagnostics);`）。之后构造快照：

   ```rust
   let config_snapshot = ConfigSnapshot {
       fingerprint: config_fingerprint,
       origins: config_origins,
       diagnostics: config_diagnostics,
   };
   ```

   并把初始化列表里的三项换成：

   ```rust
   config_snapshot: Mutex::new(config_snapshot),
   config_profile,
   config_diagnostics_tail,
   config_watch_cancel: CancellationToken::new(),
   ```

   注意 `Mutex` 是 `mod.rs` 里 `lock()` 使用的那个（`std::sync::Mutex`）。

4. `builtin_tools.rs:184-208` 三个 getter 改成按快照克隆返回：

   ```rust
   /// 配置层整体指纹（`sha256:<hex>`）。
   pub(super) fn config_fingerprint(&self) -> String {
       lock(&self.config_snapshot).fingerprint.clone()
   }

   /// 某个 key path 的配置来源。
   pub(super) fn config_origin(&self, key_path: &str) -> Option<ConfigLayerSource> {
       let snapshot = lock(&self.config_snapshot);
       if let Some(source) = snapshot.origins.get(key_path) {
           return Some(*source);
       }
       let prefix = if key_path.is_empty() {
           String::new()
       } else {
           format!("{key_path}.")
       };
       snapshot
           .origins
           .iter()
           .filter(|(candidate, _)| candidate.starts_with(&prefix))
           .map(|(_, source)| *source)
           .max()
   }

   /// 配置层加载/严格诊断。
   pub(super) fn config_diagnostics(&self) -> Vec<String> {
       lock(&self.config_snapshot).diagnostics.clone()
   }
   ```

5. 三个调用点跟着改：

   - `permissions_api.rs:290`：`self.core.config_fingerprint()`（去掉 `.to_string()`）；
   - `permissions_api.rs:314`：`self.core.config_diagnostics()`（去掉 `.to_vec()`）；
   - `recovery_api.rs:81`：`let mut diagnostics = self.core.config_diagnostics();`。

### D6 新建 `crates/kiana-session/src/agent_session/config_watch.rs`

`mod.rs` 的模块声明区新增 `mod config_watch;`（放在 `mod hooks;` 附近）。文件内容：

```rust
//! 外部配置变更的会话侧应用：变更前 hooks、信任门、派生状态重建与事件通知。
//!
//! watcher 在会话线程的常驻 `LocalSet` 上运行（[`Core::start_config_watch`]），
//! 每个 `ConfigChange` 依次经过：
//! 1. 变更**前**的 hooks（`ConfigChange` 事件）；Deny/Ask 或 hook 阻止时不重载；
//! 2. 信任门与重载（[`SettingsManager::apply_external_change`]）；
//! 3. 重建 hook runner、工作区配置层栈与配置快照；
//! 4. 发出 [`AgentSessionEvent::ConfigChanged`]。
//!
//! 热更新不覆盖：effective env、profile 选择、权限引擎、工具表与 system prompt。

use super::session_thread::session_local_set;
use super::*;
use kiana_config::settings::audit::{
    self, ACTOR_SESSION, AuditAction, AuditResult, ConfigAuditEntry,
};
use kiana_config::settings::watch::{ConfigChange, SettingsWatcher};
use kiana_hooks::{HookDecision, POLICY_SETTINGS_SOURCE};

/// 配置来源 → `ConfigChange` hook stdin 的 `source`（参考实现兼容取值）。
fn config_change_source(scope: ConfigLayerSource) -> Option<&'static str> {
    match scope {
        ConfigLayerSource::System
        | ConfigLayerSource::Managed
        | ConfigLayerSource::Enterprise => Some(POLICY_SETTINGS_SOURCE),
        ConfigLayerSource::User => Some("user_settings"),
        ConfigLayerSource::Project => Some("project_settings"),
        ConfigLayerSource::Local => Some("local_settings"),
        _ => None,
    }
}

/// hook 决策是否阻止本次配置应用（Deny 用 blocking_error，Ask 用 reason）。
fn config_change_block_reason(outcome: Option<&HookOutcome>) -> Option<String> {
    let outcome = outcome?;
    match outcome.decision {
        HookDecision::Deny => outcome.blocking_error().map(str::to_string),
        HookDecision::Ask => Some(
            outcome
                .reason
                .clone()
                .unwrap_or_else(|| "Blocked by hook".to_string()),
        ),
        HookDecision::Passthrough | HookDecision::Allow => None,
    }
}

impl Core {
    /// 在会话线程的常驻 `LocalSet` 上启动配置 watcher 与消费循环。
    ///
    /// 只有文件后端（[`SettingsManager::watch_source`] 有值）且在 `LocalSet` 上下文
    /// 中才启动。watcher 本体在这里**同步**构造（记录初始 key 快照），消费循环持
    /// `Weak<Core>`，会话释放后自然退出。
    pub(super) fn start_config_watch(self: &Arc<Self>) {
        let Some(source) = self.settings_manager.watch_source() else {
            return;
        };
        let Some(local_set) = session_local_set() else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = self.config_watch_cancel.clone();
        local_set.spawn_local(
            SettingsWatcher::start(&source.cwd, &source.agent_dir, &source.paths)
                .run(tx, cancel.clone()),
        );
        let weak = Arc::downgrade(self);
        local_set.spawn_local(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    change = rx.recv() => {
                        let Some(change) = change else { return };
                        let Some(core) = weak.upgrade() else { return };
                        core.apply_config_change(change).await;
                    }
                }
            }
        });
    }

    /// 处理一次外部配置变更（顺序见模块文档）。
    async fn apply_config_change(&self, change: ConfigChange) {
        let Some(source) = config_change_source(change.scope) else {
            return;
        };
        // 用变更前的 runner 判定；apply 成功后 runner 会被重建。
        let input = self
            .hook_input(HookEvent::ConfigChange)
            .with_source(source)
            .with_file_path(change.file.to_string_lossy().into_owned());
        let outcome = match self.run_hook_event(&input).await {
            Ok(outcome) => outcome,
            Err(error) => {
                self.emit_config_watch_warning(format!("config change hooks failed: {error}"));
                None
            }
        };
        if let Some(reason) = config_change_block_reason(outcome.as_ref()) {
            if let Some(warning) = self.audit_config_change(
                &change,
                AuditAction::Blocked,
                AuditResult::Blocked,
                serde_json::json!({ "reason": reason.clone() }),
            ) {
                self.emit_config_watch_warning(format!("config change audit failed: {warning}"));
            }
            self.emit_config_watch_warning(format!("config change blocked: {reason}"));
            self.emit_config_changed(&change, source, false, Some(reason));
            return;
        }

        let outcome = self.settings_manager.apply_external_change(&change).await;
        if outcome.applied {
            self.rebuild_after_config_reload();
        }
        if let Some(warning) = &outcome.audit_warning {
            self.emit_config_watch_warning(format!("config change audit failed: {warning}"));
        }
        self.emit_config_changed(&change, source, outcome.applied, outcome.block_reason);
    }

    /// 用重载后的配置层重建 hook runner、工作区层栈与配置快照。
    fn rebuild_after_config_reload(&self) {
        let (layers, effective, _profile) = self.settings_manager.resolved_with_layers();
        let (hook_runner, hook_diagnostics) = build_hook_runner(
            &layers,
            &effective,
            &self.settings_manager,
            &self.cwd,
            Arc::clone(&self.hook_audit),
        );
        *lock(&self.workspace_config_layers) = layers;
        *lock(&self.hook_runner) = hook_runner;
        let mut snapshot = lock(&self.config_snapshot);
        snapshot.fingerprint = effective.fingerprint().to_string();
        snapshot.origins = effective.origins().clone();
        snapshot.diagnostics = self
            .settings_manager
            .layer_load_diagnostics()
            .into_iter()
            .chain(effective.diagnostics().iter().map(ToString::to_string))
            .chain(self.config_diagnostics_tail.iter().cloned())
            .chain(hook_diagnostics)
            .collect();
    }

    /// 写一条配置审计记录；失败返回告警（不阻断热加载）。
    fn audit_config_change(
        &self,
        change: &ConfigChange,
        action: AuditAction,
        result: AuditResult,
        detail: serde_json::Value,
    ) -> Option<String> {
        let entry = ConfigAuditEntry::new(
            ACTOR_SESSION,
            action,
            Some(change.scope.as_str().to_string()),
            result,
        )
        .with_file(Some(change.file.display().to_string()))
        .with_detail(detail);
        audit::append(&self.settings_manager.agent_dir(), &entry)
            .err()
            .map(|error| error.to_string())
    }

    /// 发一条 `ConfigChange` 事件的 warning 通知。
    fn emit_config_watch_warning(&self, message: String) {
        self.emit(AgentSessionEvent::HookNotification {
            message,
            level: "warning".to_string(),
            hook_event: HookEvent::ConfigChange.as_str().to_string(),
        });
    }

    /// 发出 `config_changed` 事件。
    fn emit_config_changed(
        &self,
        change: &ConfigChange,
        source: &str,
        applied: bool,
        block_reason: Option<String>,
    ) {
        self.emit(AgentSessionEvent::ConfigChanged {
            file: change.file.display().to_string(),
            source: source.to_string(),
            keys: change.keys.clone(),
            applied,
            block_reason,
        });
    }
}
```

实现注意：

- `hook_input`、`run_hook_event` 需要从私有改为 `pub(super)`（见 D7）；`HookOutcome` 已在
  `mod.rs` 导入，`HookDecision` 需按上面的 `use` 显式导入。
- `run_hook_event` 内部会经 `emit_hook_notifications` 发出 hook 自己的 warning（例如 policy
  降级、超时），不要重复发。
- 阻止路径**不调用** `reload()`，也不重建 runner；`config_changed` 必须在审计与 warning
  之后发出。
- `keys` 直接克隆 `ConfigChange.keys`（watcher 已给出变更的顶层键）。

### D7 接线、可见性与取消

1. `hooks.rs`：`fn hook_input` 与 `async fn run_hook_event` 改为 `pub(super) fn` /
   `pub(super) async fn`，其余不变。
2. `session_init.rs`：在 `Ok(session)` 之前、`restore_tools_from_transcript` 之后加一行
   `core.start_config_watch();`。
3. `accessors.rs::dispose()`：在 `abort_branch_summary` 之后加
   `self.core.config_watch_cancel.cancel();`。
4. `mod.rs` 声明 `mod config_watch;`（或 `pub(super) mod`，按现有模块声明风格）。

### D8 测试

**A. `crates/kiana-config/tests/config_watch.rs`（追加 3 个测试，复用现有
`TestPaths` / `write_settings` / `write_theme` 辅助函数，不要改既有测试）**

1. `watch_source_reports_file_backend_paths`（同步测试）：

   ```rust
   let paths = TestPaths::new();
   let manager = paths.manager();
   let source = manager.watch_source().expect("file backend exposes a watch source");
   assert_eq!(source.cwd, paths.cwd);
   assert_eq!(source.agent_dir, paths.agent);
   assert_eq!(source.paths, paths.config);
   assert_eq!(manager.agent_dir(), paths.agent);
   assert!(SettingsManager::in_memory(Default::default()).watch_source().is_none());
   ```

2. `apply_external_change_skips_untrusted_project`（`#[tokio::test]`）：
   `TestPaths::new()` → `manager()` → `set_project_trusted(false)`；用
   `project_settings_path(&paths.cwd)` 得到文件路径，先 `fs::create_dir_all` 父目录并写
   `{"theme": "dark"}`；构造
   `ConfigChange { kind: WatchKind::Modify, file: file.clone(), scope: ConfigLayerSource::Project, keys: vec!["theme".into()], fingerprint: None }`；
   断言 `outcome.applied == false`、`block_reason == Some("project settings changed but the project is not trusted")`、`audit_warning.is_none()`；读取审计 JSONL（`audit_path(&paths.agent)`，
   逐行 `serde_json::from_str`），最后一条的 `action == "skipped"`、`result == "skipped"`、
   `actor == "session"`、`scope == "project"`、`detail.reason` 与上面一致。

3. `apply_external_change_applies_user_change`（`#[tokio::test]`）：
   `TestPaths::new()` → `manager()`；`write_theme(&paths.config.user_settings, "dark")`；
   构造 scope 为 `User`、`keys: vec!["theme".into()]` 的变更；断言 `applied == true`、
   `block_reason == None`、`audit_warning == None`、`manager.get_theme().as_deref() == Some("dark")`。

**B. 新建 `crates/kiana-session/tests/config_reload.rs`**

文件头：

```rust
//! WP03-S7b：外部配置变更的会话侧热加载（hooks 准入、信任门、事件与审计）。

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{Harness, HarnessOptions, create_harness, run};
use kiana_config::settings::audit::audit_path;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::{ConfigPaths, SettingsManager};
use kiana_session::agent_session::AgentSessionEvent;
use serde_json::{Value, json};
```

辅助函数（自行补齐 `tempfile` 的使用；`tempfile` 已是 dev-dependency）：

```rust
/// 写入 JSON 设置文件（父目录自动创建）。
fn write_settings(path: &Path, value: &Value) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create settings dir");
    std::fs::write(path, kiana_json::stringify(value)).expect("write settings");
}

/// 文件后端的测试路径：项目 cwd 与 agent dir 都与 harness 自己的临时目录分离。
struct SettingsFiles {
    _root: tempfile::TempDir,
    cwd: String,
    agent_dir: String,
    paths: ConfigPaths,
}

fn settings_files() -> SettingsFiles {
    let root = tempfile::tempdir().expect("settings root");
    let cwd = root.path().join("project");
    let agent_dir = root.path().join("agent");
    std::fs::create_dir_all(&cwd).expect("project dir");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    let paths = ConfigPaths {
        system_dir: root.path().join("system"),
        managed_settings: root.path().join("system/managed-settings.json"),
        enterprise_settings: root.path().join("system/enterprise-settings.json"),
        user_settings: root.path().join("user/settings.json"),
    };
    SettingsFiles {
        cwd: cwd.to_string_lossy().into_owned(),
        agent_dir: agent_dir.to_string_lossy().into_owned(),
        paths,
        _root: root,
    }
}

impl SettingsFiles {
    fn manager(&self) -> SettingsManager {
        SettingsManager::create_with_config_paths(
            &self.cwd,
            &self.agent_dir,
            Default::default(),
            &self.paths,
        )
    }

    fn project_settings(&self) -> PathBuf {
        ConfigLayerSource::Project
            .standard_path_with(&self.paths, Path::new(&self.cwd))
            .expect("project settings path")
    }
}

async fn harness_with(manager: SettingsManager) -> Harness {
    create_harness(HarnessOptions {
        settings_manager: Some(manager),
        ..Default::default()
    })
    .await
}

/// 等到第一条 `config_changed`（debounce 250ms + poll 25ms；5 秒超时）。
async fn next_config_changed(harness: &Harness) -> AgentSessionEvent {
    for _ in 0..200 {
        if let Some(event) = harness.events_of_type("config_changed").into_iter().next() {
            return event;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("5 秒内没有观察到 config_changed 事件");
}

/// 读取配置审计 JSONL。
fn audit_entries(manager: &SettingsManager) -> Vec<Value> {
    std::fs::read_to_string(audit_path(&manager.agent_dir()))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}
```

五个测试，全部形如
`#[tokio::test] async fn xxx() { run(async { ... }).await }`，结尾调用
`harness.cleanup();`：

1. `blocked_config_change_does_not_apply`：
   - 先向 `files.paths.user_settings` 写一个只含 deny hook 的配置：
     `{"hooks":{"ConfigChange":[{"hooks":[{"type":"command","command":"printf 'settings blocked' >&2; exit 2"}]}]}}`；
   - 创建 manager 与 harness，记录 `before = harness.session.settings_config_fingerprint()`；
   - 再写同样的配置并加 `"theme": "dark"`；
   - 断言 `config_changed` 的 `source == "user_settings"`、`applied == false`、
     `block_reason.as_deref() == Some("settings blocked")`；
   - 断言指纹仍是 `before`；
   - 审计里存在 `action == "blocked"`、`result == "blocked"`、`actor == "session"`、
     `scope == "user"` 的条目。

2. `policy_config_change_is_never_blocked`：
   - 向 `files.paths.managed_settings` 写
     `{"hooks":{"ConfigChange":[{"hooks":[{"type":"command","command":"printf '{\"decision\":\"deny\",\"reason\":\"managed says no\"}'"}]}]}}`；
   - 创建 manager 与 harness，再写同样内容加 `"theme": "dark"`；
   - 断言 `source == "policy_settings"`、`applied == true`、`block_reason == None`；
   - 断言存在含 `"downgraded"` 的 `hook_notification` warning（这是 policy hook 的降级证据）。

3. `timed_out_config_change_hook_does_not_block`：
   - 向 user settings 写
     `{"hooks":{"ConfigChange":[{"hooks":[{"type":"command","command":"sleep 5","timeout":0.2}]}]}}`；
   - 创建 manager 与 harness，再写同样内容加 `"theme": "dark"`；
   - 断言 `applied == true`、`block_reason == None`，且存在含 `"timed out"` 的
     `hook_notification` warning。

4. `untrusted_project_edit_never_applies`：
   - 先写 `files.project_settings()` 为 `{"theme": "dark"}`（父目录由 `write_settings` 创建）；
   - 创建 manager 后立即 `manager.set_project_trusted(false)`，再注入 harness；
   - 记录 `before`；再把项目文件改写为 `{"theme": "light"}`；
   - 断言 `source == "project_settings"`、`applied == false`、`block_reason` 固定为
     `"project settings changed but the project is not trusted"`、指纹仍为 `before`；
   - 审计里存在 `action == "skipped"`、`result == "skipped"`、`actor == "session"`、
     `scope == "project"` 的条目。

5. `headless_session_applies_config_change_without_ui`：
   - 先写 user settings 为 `{"theme": "dark"}`；创建 manager 与 harness，记录 `before`；
   - 再写 `{"theme": "light"}`；
   - 断言 `source == "user_settings"`、`file == files.paths.user_settings.display().to_string()`、
     `keys` 含 `"theme"`、`applied == true`、`block_reason == None`；
   - 断言 `settings_config_fingerprint() != before`。

## 触点

| 文件 | 改动 |
|---|---|
| `crates/kiana-config/src/settings/mod.rs` | `SettingsWatchSource`、`Shared.watch_source`、三个构造点、两个访问器、`apply_external_change` |
| `crates/kiana-config/src/settings/watch.rs` | `ConfigChangeOutcome` |
| `crates/kiana-config/src/settings/audit.rs` | `ACTOR_SESSION` |
| `crates/kiana-config/tests/config_watch.rs` | 追加 3 个测试 |
| `crates/kiana-session/src/agent_session/mod.rs` | `ConfigSnapshot`、Core 字段替换、`mod config_watch;` |
| `crates/kiana-session/src/agent_session/config_watch.rs` | 新建：应用流程、重建、watcher 启动 |
| `crates/kiana-session/src/agent_session/core_init.rs` | tail 诊断 + 快照构造 |
| `crates/kiana-session/src/agent_session/session_init.rs` | 启动 watcher |
| `crates/kiana-session/src/agent_session/builtin_tools.rs` | 三个 getter 改快照克隆 |
| `crates/kiana-session/src/agent_session/permissions_api.rs` | 两个调用点 |
| `crates/kiana-session/src/agent_session/recovery_api.rs` | 一个调用点 |
| `crates/kiana-session/src/agent_session/hooks.rs` | `hook_input` / `run_hook_event` 改 `pub(super)` |
| `crates/kiana-session/src/agent_session/accessors.rs` | `dispose` 取消 watcher |
| `crates/kiana-session/src/agent_session/types.rs` | `ConfigChanged` 变体 |
| `crates/kiana-session/tests/common/mod.rs` | `event_type_name` 补臂 |
| `crates/kiana-session/tests/config_reload.rs` | 新建：5 个端到端测试 |

## 本切片不做

- interactive 的主题刷新、状态栏/对话框提示、`apply_theme_from_settings` 的调用点（S7c）。
- `/config`、`/doctor` 与 doctor 的层级视图（S8）。
- effective env、profile 选择、权限引擎、工具表、system prompt 的热更新（仍需重启会话）。
- rpc-print 的 `config_changed` 专属输出（现有兜底已保证不 panic）。
- 任何形式的新依赖、新线程或 `cargo fmt` 改文件。

## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`tokio-util`、`kiana-json`、
  `kiana-config`、`kiana-hooks` 已是 `kiana-session` 的现有依赖；`tempfile`/`serde_json` 已是
  dev-dependency。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要为了通过检查而
  重排无关代码。fmt 基线：`cargo fmt --check -p kiana-config` 当前是干净的（必须保持零输出）；
  `cargo fmt --check -p kiana-session` 当前有 54 处 `Diff in`、分布在 18 个既有文件，本切片
  **不得新增差异**（`Diff in` 数量不得增加）。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
  `docs/plans/`（本切片任务书/报告除外）、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。`event_type_name` 的穷举 match 是接口
  变化，按新契约补臂；其余测试保持原样。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`；测试里写设置文件用
  `kiana_json::stringify`。读取审计 JSONL 用 `serde_json::from_str`（只约束序列化）。
- 单线程事件循环：watcher 与消费循环跑在会话线程的常驻 `LocalSet` 上（`spawn_local`），
  不要引入线程或 `Send` 约束改造。
- 取消用 `CancellationToken`：watcher 与消费循环共用 `Core::config_watch_cancel`；
  `dispose()` 取消它，消费循环收到取消后立即返回。
- 应用层审计必须写 `actor: "session"`；skipped 由 `kiana-config` 写，blocked 由 session 写。
- 测试不得在 `ENV_LOCK` 之外改进程环境变量。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-config/src/settings/mod.rs`
  - `crates/kiana-config/src/settings/watch.rs`
  - `crates/kiana-config/src/settings/audit.rs`
  - `crates/kiana-config/tests/config_watch.rs`
  - `crates/kiana-session/src/agent_session/mod.rs`
  - `crates/kiana-session/src/agent_session/config_watch.rs`（新建）
  - `crates/kiana-session/src/agent_session/core_init.rs`
  - `crates/kiana-session/src/agent_session/session_init.rs`
  - `crates/kiana-session/src/agent_session/builtin_tools.rs`
  - `crates/kiana-session/src/agent_session/permissions_api.rs`
  - `crates/kiana-session/src/agent_session/recovery_api.rs`
  - `crates/kiana-session/src/agent_session/hooks.rs`
  - `crates/kiana-session/src/agent_session/accessors.rs`
  - `crates/kiana-session/src/agent_session/types.rs`
  - `crates/kiana-session/tests/common/mod.rs`
  - `crates/kiana-session/tests/config_reload.rs`（新建）
  - `docs/plans/slices/WP03-S7b_result.md`（报告本身）
- 新增测试必须是纯新增；修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明
  理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-config
cargo check -p kiana-session
cargo nextest run -p kiana-config
cargo nextest run -p kiana-session --test config_reload --test hooks_wiring --test permissions_integration
cargo fmt --check -p kiana-config
cargo fmt --check -p kiana-session
cargo clippy -p kiana-config
cargo clippy -p kiana-session
git diff --stat
git status --short
```

说明：

- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（本切片
  不涉及）；如遇其他时序失败，先重试两次并如实记录。
- 若 `hooks_wiring` 的 `http_hooks` 相关用例在沙箱内失败（wiremock 环境限制），记录失败的
  命令与原因并继续；不要因此改测试或放宽断言。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `Cargo.lock` 必须保持不变：`git status --short` 中出现 `Cargo.lock` 即为失败。
- `cargo fmt --check -p kiana-session` 的 `Diff in` 数量必须仍为 54；如果新增，先自行修掉
  本切片引入的格式问题（只改自己新增/改动的行，不要用 `cargo fmt` 批量重排）。

## 完成定义

- D1–D3 的 config 层接口按文中的签名落地：`SettingsWatchSource`、`watch_source()`、
  `agent_dir()`、`ConfigChangeOutcome`、`apply_external_change`、`ACTOR_SESSION`；三个构造点
  的 `watch_source` 取值符合「文件后端有值、内存后端 None」。
- `apply_external_change` 的信任门只对 Project/Local 生效；未受信时写 skipped 审计并返回固定
  `block_reason`，受信或其它层调用 `reload()` 并返回 `applied: true`。
- `AgentSessionEvent::ConfigChanged` 的 JSON 形状为
  `{"type":"config_changed","file":...,"source":...,"keys":[...],"applied":bool[,"blockReason":...]}`；
  `event_type_name` 已补臂。
- Core 的三个配置字段被 `ConfigSnapshot` + `config_diagnostics_tail` + `config_watch_cancel`
  替换；三个 getter 从快照克隆返回，所有调用点编译通过。
- `config_watch.rs` 按 D6 实现：`start_config_watch` 同步构造 watcher、消费循环持
  `Weak<Core>` 且响应取消；`apply_config_change` 顺序为 hooks → 阻止分支（审计 + warning +
  事件）或 信任门/重载 → 重建 → 审计告警 → 事件。
- `dispose()` 取消 `config_watch_cancel`；`session_init` 在返回前启动 watcher。
- D8 的 3 个 config 测试与 5 个 session 测试全部落地并通过；既有 `kiana-config` 与
  `hooks_wiring`、`permissions_integration` 测试全部通过。
- 报告六节齐全（目标与结论、变更清单、验证结果、越界与取舍说明、遗留问题、
  `git status --short`），末尾附 `git status --short` 一行。
