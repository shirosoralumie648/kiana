# WP14 会话：检查点默认开、/rewind /undo、会话 GC/retention、kiana sessions list|doctor|repair、/side

> 执行者：codex（gpt-6.2-sol）。本 WP 只做会话与检查点这一条竖线；跨 WP 的命令注册、CLI 路由、运维调度按「依赖」一节对接。
> 序列化边界硬约束：凡写入磁盘或输出到 stdout 的 JSON 字节（session JSONL 追加行、`sessions --json`、checkpoint 映射条目）必须由 `kiana-json` 产出（`js_object::stringify`，需要稳定键序时先 `sort_js_keys`）。内存中间值沿用现有 `serde_json::Value`（workspace 开 `preserve_order`）不算违规；现有 `StoredFileEntry::json_string`（`session_manager.rs:1796-1798` → `safe_json_stringify` → `kiana_json::js_object::stringify`）已经正确，禁止另起 `serde_json::to_string` 写盘。
> 禁止改动已落盘格式的字节；新增字段只允许通过 `custom` 条目与未知键容忍实现，不升 schema 版本。

## 目标与范围（含明确不做的内容）

### 目标（可验收的终态）

1. **检查点默认开（仅交互模式）**：`kiana` 交互模式在用户没有通过 settings 或环境变量显式配置 continuity 时，默认开启**只有 checkpoints** 的 continuity（execution/background/work/acceptance 仍关闭）。headless/SDK/`kiana exec` 默认仍全关。显式 `continuity: false` 或 `KIANA_CONTINUITY=0` 不能被默认值重新打开。
2. **检查点与会话消息建立映射**：每在某个 turn 第一次真正创建 checkpoint（Created，非 Unchanged）时，向 session JSONL 追加一条 `custom` 条目 `customType:"kiana.checkpoint"`，记录 `workdir/workdirKey/commit/turnId/atMs`。不升 schema 版本，旧会话无映射时降级为「只能恢复最新检查点」并给出提示。
3. **`/rewind`（别名 `/checkpoint`）与 `/undo`**：交互模式提供消息选择器恢复点，支持「代码 + 对话」「仅对话」「仅代码」「取消」四种；`/undo` 等价于对上一轮同时回退代码与对话。代码恢复复用现有 `CheckpointManager::restore`（用户改动跳过、嵌套仓库拒绝、事务回滚），对话恢复复用 `navigate_tree`。流式/压缩中拒绝且不写任何文件。
4. **`/restore` 升级为可列举/指定提交**：保留现有裸 `/restore` 预览与 `/restore confirm` 行为不变，新增 `/restore list`、`/restore <short-sha>`、`/restore <short-sha> confirm`。
5. **会话 GC/retention**：新增 settings 顶层键 `sessionRetention`（`cleanupPeriodDays`、`maxSessionsPerProject`、`dryRun`、`trashFirst`、`keepNamed`），默认 **dry-run**；`cleanupPeriodDays` 是唯一的年龄阈值——会话文件 mtime 早于 `now - cleanupPeriodDays` 天进入候选，`0` 表示禁用整个 session retention（与 ClaudeCode 的 `cleanupPeriodDays:0` 一致；不另设 `olderThanDays`，避免两套阈值语义重叠）。由 `kiana sessions purge` 与 `/sessions purge` 共用同一引擎。先移动到 `<agent_dir>/sessions/.trash/<run-id>/`（同文件系统 rename，可回滚），持有目录级维护锁，跳过有活跃 writer 的会话。
6. **`kiana sessions list|doctor|repair|purge`**：`list` 只读列出会话（表格 + `--json`，JSON 键序稳定）；`doctor` 复用 `diagnose_session_file/dir`，退出码 0（OK/WARN）/1（FAIL/用法错误）；`repair` 默认 dry-run，`--apply` 才写并留 `.bak`，幂等；`purge` 走上面引擎。`list/doctor/repair` 在设置加载、迁移、日志初始化之前短路返回。
7. **`/side`**：交互模式从当前叶子分叉一条旁路会话，主会话文件字节不变；side 首条消息是固定的 boundary 提示，工具全部禁用；`/side exit` 丢弃 side 回到主会话，`/side save` 保留 side 会话文件；headless 拒绝。
8. **检查点 retention 可配**：`continuity` 对象内新增 `checkpointRetention`（`retentionDays`、`maxBytes`、`maxCheckpointsPerSession`），驱动启动时的 `prune_checkpoints`；`retentionDays: 0` 表示关闭清理。`maxCheckpointsPerSession` 只限制 `/rewind list` 与 `/rewind` 选择器的展示条数，**不删** commit 链。

### 明确不做

- 不做逐 commit 的检查点垃圾回收：checkpoint commit 是一条父子链，删中间节点会破坏旧恢复点。只做「按项目 prune」（现有逻辑）与展示上限。
- 不做 `summarize` / `summarize_up_to` 两种恢复选项（ClaudeCode 的压缩式恢复）；v1 选择器只有 four 项。列入开放问题。
- 不做 side 与主会话同屏双栏、不做 side 内工具白名单；v1 全禁。
- 不做自动定时 GC（cron/后台调度）。GC 只由 `sessions purge` / `/sessions purge` 触发；启动时自动跑留给 WP19。
- 不做跨机器的会话同步、不做 `.trash` 的自动过期清理（只保证 list/scan 忽略它）。
- 不改 session schema 版本、不改已有条目字段顺序、不为旧数据做一次性迁移。
- 不在本 WP 重做命令注册框架（WP15）与 CLI 顶层路由（WP02）；只按现有 if-chain/hand-written parse_args 追加。

## 现状（证据）

### 配置与 continuity 解析

- `crates/kiana-session/src/sdk.rs:789-792`：从 settings 读顶层原始键 `continuity`（789），得到 `settings_disable_continuity`（790-791）与 `ContinuityOptions::from_settings`（792），在 815-816 传入 `AgentSessionConfig`。两者都缺省时为 `None`。
- `crates/kiana-session/src/agent_session/core_init.rs:42-53`：`continuity_disabled` 为真则 `None`；否则 `Some(options).with_env_overrides()`，`None` 时 `ContinuityOptions::from_env()`（49-51）；最后 `map(ContinuityRuntime::new)`（53）。这是「交互默认只开 checkpoints」的唯一注入点。
- `crates/kiana-session/src/continuity.rs`：`ContinuityOptions` 69-84（5 个 bool）；`new()` 88-98 全 true；`from_env` 109-116；`from_lookup` 122-139；私有 `from_features` 142-152；`with_env_overrides` 162-169；`settings_disable_continuity` 180-199；`from_settings` 217-240 支持 bool 或对象并读 `dir`；`FeatureToggles` 261-311（struct 261-267、impl 269-294、`FeatureSet` 297-311），`FeatureToggles::from_settings` 只读 5 个已知分项、非 bool 当未设置（因此 `checkpointRetention` 不会让旧解析器报错）；`ContinuityRuntime::new` 368 起；444 `begin_session` 在 447 在启动时调用 `prune_checkpoints()`；553 的 prune 使用 `RetentionPolicy::default()`（557）。
- `crates/kiana-session/src/agent_session/types.rs:670-722`：`AgentSessionConfig` 含 `continuity: Option<ContinuityOptions>`（712）与 `continuity_disabled: bool`（717）。全仓库只有 3 处字面量构造（`sdk.rs:793`、`tests/agent_session_compaction_live.rs:79`、`tests/common/mod.rs:634`）加 `core_init.rs:8` 一处解构，新增字段成本可控。
- `crates/kiana-config/src/settings/schema.rs`：`settings_schema_accepts` 1029-1031、`validate_settings_schema` 1046-1154 对未知顶层键放行；`sessionDir` 见 1062；`doubleEscapeAction` 在 1114 用 `expect_one_of(["fork","tree","none"])`。`DoubleEscapeAction` 文档在 333、枚举 336-340；默认值 `Tree` 在 `crates/kiana-config/src/settings/defaults.rs:222`。
- `crates/kiana-config/src/settings/strict.rs:292-294`：`continuity` 与 `cron` 注册为 `FieldSchema::any()`；测试已允许 `{"continuity": {"enabled": true}}` 这类对象。

### 检查点引擎

- `crates/kiana-session/src/checkpoint/mod.rs`：`MUTATING_TOOL_NAMES` 53-65；`is_mutating_tool` 67-69；`ensure_checkpoint_before_tool` 73-83（非 mutating 返回 `Ok(None)`，否则 `Ok(Some(CheckpointOutcome))`）；`CheckpointOptions` 87；**`CheckpointOutcome` 已存在**于 140-154（`Created`/`Unchanged`/`AlreadyCheckedThisTurn`/`Skipped`）；`CheckpointMetadata` 159-184 只有 version/workdir/workdir_key/ref_name/commit/tree/created_at_ms/last_touch_ms/snapshots/parent_dev/parent_ino，**没有 session/turn 字段**；`CheckpointManager` 237、`new` 246；`ensure_checkpoint` 271-306 已返回 `Result<CheckpointOutcome, CheckpointError>`，按 `(turn_id, workdir)` 去重（第二次返回 `AlreadyCheckedThisTurn`），去重标记只在 `take` 成功后写入；`latest_checkpoint` 346；`restore` 371；`prune` 537-655：保留期与总量两条规则都只删除「workdir 已不存在 + 陈旧 + orphaned（父目录存在且 dev/ino 与记录一致，可证明已删除）」的项目，未挂载但无法证明删除的项目进 `kept_unreachable` 不删，活跃/已挂载项目永不删；ledger 只为**保留下来的**项目裁剪（635-653）；`take` 704-840（`git init --bare`、write-tree、按 tree 去重成 Unchanged、799 以 `kiana checkpoint: <reason>` commit-tree、update-ref CAS）；`RetentionPolicy` 911-926，默认 30 天 / 1 GiB。
- `crates/kiana-session/src/agent_session/tool_policy.rs:52`：变更工具调用前触发 checkpoint；58-68 用 `format!("{}:{}", run_sequence, turn_index)` 算 `turn_id`，但 `ContinuityRuntime::checkpoint_before_tool`（`crates/kiana-session/src/continuity.rs:698-707`）返回 `()` 并把 `Option<CheckpointOutcome>` 丢弃，所以 tool policy 侧无法知道 Created/Unchanged——这是 S3 真正要改的点（outcome 已存在，只是被吞掉）。
- `crates/kiana-session/src/agent_session/recovery_api.rs:114` 暴露 `checkpoint_manager`；123-135 的 `restore_checkpoint` 永远 `manager.restore(workdir, None, &ledger)`，只能恢复最新。
- `crates/kiana-session/src/agent_session/accessors.rs:327/333`：`session_manager()` 与 `with_session_manager_mut<R>(&self, f: impl FnOnce(&mut SessionManager) -> R) -> R`，可从 tool policy 侧追加条目。
- `crates/kiana-session-core/src/session_manager.rs:6372`：`append_custom_entry(custom_type, data: Option<JsonValue>) -> Result<String, SessionManagerError>`（父为当前叶子；`CustomEntry` 键序 `type,customType,data?,id,parentId,timestamp`；`JsonValue` 是 `kiana_ai::types::JsonValue = serde_json::Value`，workspace 开 `preserve_order`）。最终落盘字节由 `StoredFileEntry::json_string`（1796-1798）→ `safe_json_stringify` → `kiana_json::js_object::stringify` 产出，调用方只传 `JsonValue`，不要自己 stringify。

### 会话存储、诊断与 CLI

- `crates/kiana-session-core/src/session_manager.rs`：`SessionDoctorReport` 2637；`diagnose_session_file` 2677；`diagnose_session_dir` 2687-2707——**非递归**，只扫该目录下 `*.jsonl`，不扫 `.bak-*`；CLI 要自己遍历 `<session_root>/--*--` 逐项目目录调用；`SessionRepairStrategy` 2727；`SessionRepairOutcome` 2742；`repair_session_file` 2766 注释已写明它是 `sessions doctor / --repair` 的库 API，且 writer lease 覆盖读/判定/备份/rename；`get_default_session_dir_path` 3186 返回 `<agentDir>/sessions/--<cwd>--`；`list` 5525；`list_all` 5588；`list_all_in` 5706；`set_session_file` 5726。
- `crates/kiana-session-core/src/session_writer_lease.rs:65/71`：`SessionWriterLease::acquire(&Path)`，冲突返回 Busy。
- `crates/kiana-core/src/file_lock.rs:25/39`：`FileLock::try_acquire_exclusive` 返回 `io::Result<Option<Self>>`，可直接用作目录维护锁。
- `crates/kiana-coding-agent/src/doctor.rs:1322` `is_doctor_command`、1327 `run_doctor_command`；`crates/kiana-coding-agent/src/app.rs` 233-235 在迁移/settings/logs 之前短路 doctor；`create_agent_session_from_services(...)` 调用在 2359-2374。`AppMode` 在 `crates/kiana-config/src/trust/project_trust.rs:65`。
- `crates/kiana-coding-agent/tests/doctor.rs:30-75`：进程级 harness（`CARGO_BIN_EXE_kiana`、`env_clear`、临时 HOME/agent dir、`KIANA_OFFLINE=1`、10s 超时、捕获 stdout/stderr/code），可直接复用到 `sessions_cli.rs`。
- `crates/kiana-coding-agent/tests/product_e2e.rs:285-365`：mock provider/models.json（约 311）、预写 v3 header（319）、设置 `KIANA_CONTINUITY=1` 与 `KIANA_CONTINUITY_DIR`（352-353）。
- `crates/kiana-session/tests/continuity_wiring.rs`：`continuity_checkpoints_and_records_accepted_writes` 240、`continuity_is_off_by_default` 337、`explicit_settings_disable_keeps_continuity_off` 846；helper `WriteProbe`/`manager_with`/`tool_call`/`assistant_with_call`。
- `crates/kiana-session/tests/work_command.rs:158-172`：现有 `/restore` 行为契约——裸命令预览最新、`confirm` 恢复、`bogus` 返回 usage 常量。WP14 必须保持这三条不变。

### 命令与 TUI

- `crates/kiana-core/src/slash_commands.rs`：`BUILTIN_SLASH_COMMANDS` 25 条；183 行测试 `table_has_the_25_builtin_entries_in_order`。新增 `/rewind`、`/undo` 后为 27 条（`/checkpoint` 作别名解析，不占表项）。
- `crates/kiana-session/src/panel_commands.rs`：`PANEL_COMMANDS` 81-108（permissions/tasks/work/restore）；`RESTORE_COMMAND_USAGE` 114；`execute_headless` 143；`/restore` 分支 159-161；`execute_restore` 527-577。
- `crates/kiana-interactive/src/interactive_mode/commands/mod.rs:714-741`：双击 Escape 处理，500 ms 内、空编辑器才触发；`Tree` 开树选择器、`_`（Fork）开用户消息选择器、`None` 什么都不做。新增 `DoubleEscapeAction::Rewind` 时必须显式加 match 臂（现有 `_` 捕获 Fork，不能靠通配）。测试钩子 345-392：`test_dispatch_submit`、`test_last_status_message`、`test_selector_render_text`、`test_has_active_selector`，尚无 `handle_escape` 钩子。
- `crates/kiana-interactive/src/interactive_mode/commands/session.rs:341` `show_user_message_selector`；415-420 注释说明 fork 到用户消息「把叶子设成该消息的父条目」、421 `fork_to_user_message`；442 `handle_clone_command`；479 `show_tree_selector`；597 `navigate_tree_from_selector`。
- `crates/kiana-session/src/agent_session/navigation.rs:24`：`navigate_tree(target_id, NavigateTreeOptions)` 返回 `TreeNavigationResult`；流式/压缩中分别 `TreeWhileStreaming` 等错误；内部处理 branch summary。
- `crates/kiana-session/src/agent_session_runtime.rs`：`ForkSessionOptions` 337-344（`position` Before 默认 / At、`with_session`）；`fork` 813 起；`switch_session` 606；`new_session` 676。交互模式只有单个 `runtime_host: Rc<AgentSessionRuntime>`（`crates/kiana-interactive/src/interactive_mode.rs:932`）。

### 字节稳定

- `crates/kiana-json/src/js_object.rs`：`stringify` 232、`stringify_pretty` 253、`sort_js_keys` 118。

## 可抄来源（表格：来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点）

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/commands/rewind/index.ts:4-9`、`ClaudeCode/src/commands/rewind/rewind.ts:4-11` | 无 LICENSE 文件（`package.json` 写 SEE LICENSE IN LICENSE.md，但文件缺失；README 版权 Anthropic） | `/rewind` 命令定义，别名 `checkpoint`（6），`supportsNonInteractive: false`（8），进入消息选择器 | 映射为 slash 表两项；`/checkpoint` 走别名解析；headless 直接返回不可用 | `crates/kiana-core/src/slash_commands.rs`；`crates/kiana-interactive/src/interactive_mode/commands/rewind.rs` |
| `ClaudeCode/src/components/MessageSelector.tsx:31`、`:45`、`:93-131`、`:177-240` | 同上 | `RestoreOption = both/conversation/code/summarize/summarize_up_to/nevermind`；最多 7 条可见；选项生成与选择执行 | 只取 both/conversation/code/nevermind；复用现有用户消息选择器的渲染与键位 | `crates/kiana-interactive/src/components/rewind_selector.rs` |
| `ClaudeCode/src/utils/fileHistory.ts:54`、`:198`、`:347-408`、`:414-484` | 同上 | 快照上限 `MAX_SNAPSHOTS=100`（54）；`:198` 是 `fileHistoryMakeSnapshot`（建快照，不是 rewind）；`fileHistoryRewind` 347-397、`fileHistoryCanRestore` 399-408、`fileHistoryGetDiffStats` 414-484 | 快照上限改成 checkpoint 列表展示上限；恢复仍调用 Kiana 自己的 `restore` | `crates/kiana-session/src/checkpoint/mod.rs`；`rewind.rs` |
| `ClaudeCode/src/utils/fileHistory.ts:537-591`、`:600-634` | 同上 | `applySnapshot`（537-591）、`checkOriginFileChanged`（600-634，用户改过的文件跳过） | 不引入并行快照存储；复用 Kiana `restore` 已有的 user-edit skip 与事务回滚 | `crates/kiana-session/src/checkpoint/mod.rs`（不改） |
| `ClaudeCode/src/utils/sessionStorage.ts:960-980`、`:1092-1097` | 同上 | `shouldSkipPersistence`（960-970）；`type:'file-history-snapshot'` 条目形状（1092-1097） | 改为 `custom` + `customType:"kiana.checkpoint"`；`data` 传 `JsonValue`，最终字节由现有 `StoredFileEntry::json_string` → `kiana_json::js_object::stringify` 产出，切片不得自建序列化 | `crates/kiana-session/src/agent_session/checkpoint_mapping.rs` |
| `ClaudeCode/src/utils/cleanup.ts:23`、`:155-265` | 同上 | `DEFAULT_CLEANUP_PERIOD_DAYS=30`；按 mtime cutoff 扫描并删除 `.jsonl`、`.cast`、tool-results | 默认 30 天；改为 dry-run 默认 + 先移入 `.trash`；加维护锁与活跃 writer 跳过 | `crates/kiana-session-core/src/session_maintenance.rs` |
| `ClaudeCode/src/utils/sideQuestion.ts:16`、`:53`、`:86-90`、`:125-154` | 同上 | `/btw` 单轮旁问；deny-all `canUseTool`；答案抽取 | 保留 boundary 与全禁工具；会话形态改为持久分叉，不是单轮问答 | `crates/kiana-interactive/src/interactive_mode/commands/side.rs`；`crates/kiana-session/src/agent_session/side.rs` |
| `codex/codex-rs/context-fragments/src/side_conversation.rs:10-46`、`:100` | Apache-2.0 | `SIDE_BOUNDARY_TITLE`、`SIDE_BOUNDARY_PROMPT`、`SIDE_DEVELOPER_INSTRUCTIONS`、boundary 文本格式 | 原样作为 side 首条 custom 消息与系统提示文本 | `crates/kiana-session/src/agent_session/side.rs` |
| `codex/codex-rs/tui/src/app/side.rs:15-57`、`:178-185` | Apache-2.0 | side 阻止 rename、父会话状态枚举、side 临时存储 | 主/侧 session 文件分离；exit 删除 side 文件、save 保留 | `crates/kiana-interactive/src/interactive_mode/side_state.rs` |
| `codex/codex-rs/rollout/src/maintenance.rs:16-52` | Apache-2.0 | `rollout-maintenance.lock`；`try_acquire`；`WouldBlock → Ok(None)` | 用 `FileLock::try_acquire_exclusive`，拿不到锁则本轮跳过并报告 | `crates/kiana-session-core/src/session_maintenance.rs` |
| `codex/codex-rs/thread-store/src/local/archive_thread.rs:15-146` | Apache-2.0 | 归档流程：lifecycle + writer 锁、拒绝活跃 writer、`fs::rename` 到归档目录、元数据失败时回滚已移动 rollout | 改为移入 `.trash/<run-id>/`；rename 失败保持源文件；失败时回滚本次已移动项 | 同上 |
| `codex/codex-rs/cli/src/main.rs:213-234`、`:364-426` | Apache-2.0 | Resume/Archive/Delete/Unarchive/Fork 子命令与参数形状 | 只取「子命令 + 目标 + --all/--json」形状；语义换成 list/doctor/repair/purge | `crates/kiana-coding-agent/src/sessions_cli.rs` |
| `opencode/packages/core/src/session/revert.ts:22-112`、`opencode/packages/cli-rs/crates/tui/src/routes/session/messages/revert.rs:1,121` | MIT | revert 的 stage/clear/commit/plan 与 “N messages reverted” 文案 | `/undo` 用 `navigate_tree` 实现对话回退，状态行显示回退条数 | `crates/kiana-session/src/agent_session/rewind.rs`；interactive `commands/rewind.rs` |
| `gemini-cli/packages/core/src/services/gitService.ts:65-136`、`:379-410` | Apache-2.0 | shadow git 仓库初始化（65-136）、`getCurrentCommitHash`（379-382）、`createFileSnapshot` 的按路径串行锁（384-410，`withPathLock`） | Kiana 已有私有 checkpoint repo；只借鉴「按 workdir 路径加锁」与元数据布局，不换实现 | `crates/kiana-session/src/checkpoint/mod.rs`（仅在必要处） |
| `aider/aider/commands.py:553-655` | Apache-2.0 | `cmd_undo`/`raw_cmd_undo`：只恢复最近一次 aider 提交涉及的文件（`checkout HEAD~1 <file>`，626-631）再 `reset --soft HEAD~1`（644）；已推送（615-621）、多父提交（581-585）、脏文件（590-595）、文件不在父提交（597-605）都拒绝。**不做对话截断** | `/undo` 的「文件级回滚 + 拒绝条件」参考；对话截断语义改用 opencode `revert.ts` 的 stage/plan 与 ClaudeCode rewind | `crates/kiana-session/src/agent_session/rewind.rs` |
| `cline/apps/vscode/src/core/controller/checkpoints/checkpointRestore.ts:1-23`、`cline/apps/cli/src/tui/components/dialogs/checkpoint-picker.tsx:7-166`、`cline/apps/cli/src/tui/checkpoint-picker-items.ts:58` | Apache-2.0 | 恢复点选择与恢复入口的 UI 组织；`CheckpointPickerItem`（7）、`CheckpointPickerContent`（33）、`buildCheckpointPickerItems`（58，run-count 与核心对齐的易错点） | 只参考交互分层（选择器 → 恢复执行 → 状态反馈） | `crates/kiana-interactive/src/components/rewind_selector.rs` |
| `opencode/packages/cli-rs/crates/cli/src/commands/session.rs:23-125` | MIT | **Rust** 会话子命令分发（list/delete/export）、`--format table\|json`、空表静默、`summary` 投影、pager | 改成 list/doctor/repair/purge；不做 pager，保证 headless 输出稳定；JSON 走 kiana-json | `crates/kiana-coding-agent/src/sessions_cli.rs` |
| `goose/crates/goose/src/session/legacy.rs:14-60` | Apache-2.0 | **Rust** 旧会话目录 `*.jsonl` 枚举与容错加载（`MAX_FILE_SIZE` 50 MiB、空文件、逐行解析） | 作为 `sessions list/doctor` 读取旧文件的错误分类参考；Kiana 优先复用现有 `diagnose_*` | `crates/kiana-session-core/src/session_manager.rs`（不改）/`sessions_cli.rs` |
| `hermes-agent/agent/checkpoints/maintenance.py:38-365`、`:481-564` | MIT | `_workdir_is_observably_gone`（父目录存在 + dev/ino 一致 + 非空或挂载点才判定 orphan）、`prune_checkpoints`（orphan/retention/size 上限、store 锁、永不抛出）、`store_status`（481-564） | Kiana 现有 prune 已按同口径实现；S7 用它核对「可证明删除」判定与状态输出字段 | `crates/kiana-session/src/checkpoint/mod.rs`（不改语义）/`session_maintenance.rs` |
| `hermes-agent/hermes_cli/checkpoints.py:28-188` | MIT | `checkpoints status\|prune\|clear` CLI：WORKDIR/COMMITS/LAST TOUCH/STATE(live\|orphan) 表格与确认 | 作 `sessions doctor` / `sessions purge --dry-run` 的输出与确认参考 | `crates/kiana-coding-agent/src/sessions_cli.rs` |

说明：`reference_project/hermes-agent` 下没有 `checkpoint_manager.py`，但存在 `agent/checkpoints/{maintenance,manager,pruning,undo_hint}.py` 与 `hermes_cli/checkpoints.py`，已按实际路径加入来源。ClaudeCode 无 LICENSE 文件，许可按现状如实记录；按用户指示，来源是否禁抄不影响采用。

## 验收条件

> 所有命令在仓库根 `/home/ctyun/code/kiana` 执行；`-E 'test(...)'` 为 nextest 子串匹配。每个 AC 的测试文件若未特别说明，均为本 WP 新建。

### WP14-AC01 `sessionRetention` 解析、默认值与非法值
- 场景：settings 顶层出现 `sessionRetention`，合法对象生效，非法对象明确报错；键缺省时全部取默认值。
- 验证：`cargo nextest run -p kiana-config -E 'test(session_retention_schema)'` 与 `cargo nextest run -p kiana-session-core -E 'test(session_retention)'`，测试文件 `crates/kiana-config/tests/session_settings.rs`、`crates/kiana-session-core/tests/session_retention.rs`。
- 通过判据：`{cleanupPeriodDays:30,maxSessionsPerProject:500,dryRun:true,trashFirst:true,keepNamed:[]}` 为默认；部分对象（如只写 `{"cleanupPeriodDays":7}`）其余键取默认；`cleanupPeriodDays:0` 表示禁用整个 retention 且解析成功（不产生任何候选）；`maxSessionsPerProject:0`、负值、浮点、字符串、布尔、未知字段、`keepNamed` 非字符串数组、`dryRun`/`trashFirst` 非布尔均解析失败并带字段名；数值上限被拒绝（> u32::MAX）。
- 反例：`sessionRetention` 为数组/null/字符串时报错；`cleanupPeriodDays` 为字符串 `"30"` 不隐式转换而是报错。
- 兼容：`strict.rs` 中 `sessionRetention` 以 `any()` 注册（与 `continuity`/`cron` 同法，292-294），现有未知键放行测试不受影响。

### WP14-AC02 `checkpointRetention` 与 `doubleEscapeAction:"rewind"`
- 场景：`continuity` 对象内新增 `checkpointRetention`；`doubleEscapeAction` 接受 `rewind`。
- 验证：`cargo nextest run -p kiana-config -E 'test(checkpoint_retention_and_rewind_escape)'`；`cargo nextest run -p kiana-session -E 'test(checkpoint_retention)'`。
- 通过判据：`retentionDays` 默认 30、`0` 关闭清理；`maxBytes` 默认 1 GiB、必须 ≥1；`maxCheckpointsPerSession` 默认 100、`0` 表示不限；`doubleEscapeAction` 四值 `fork/tree/none/rewind` 全部接受，其它值仍报错；默认仍为 `tree`。
- 反例：`checkpointRetention` 放在 `continuity` 之外由 managed/严格策略报 unknown-field（`validate_strict_settings` 的根 schema `allow_unknown:false`）；`continuity.checkpointRetention` 为数组或字段类型不符时由 `validate_settings_schema` 新增的 `continuity` 分支返回 `Err`（该分支对未列出的嵌套键仍放行，保持现有容忍语义）。
- 兼容：`{"continuity":true}` 与 `{"continuity":{"checkpoints":false}}` 继续可解析；`FeatureToggles` 忽略未知嵌套键的行为有单测锁定。

### WP14-AC03 旧 settings 与旧会话兼容
- 场景：升级后旧配置文件、旧 SDK 调用、旧会话文件都不需要手工迁移。
- 验证：`cargo nextest run -p kiana-config -E 'test(settings)'`；`cargo nextest run -p kiana-session -E 'test(continuity_is_off_by_default)'`；`cargo nextest run -p kiana-session -E 'test(explicit_settings_disable_keeps_continuity_off)'`；新增 `new_settings_keys_are_accepted_by_strict_policy`。
- 通过判据：不含新键的旧 settings 字面量逐字节不变地通过校验；`SettingsInput` 的 61 个顶层属性镜像测试仍通过（新键走 raw，不加入结构体）；`continuity_is_off_by_default` 在**非交互构造路径**下仍通过。
- 反例：旧 settings 中未知顶层键仍被容忍；写入新键不会导致旧版本读取时校验失败（只增键，不改类型）。

### WP14-AC04 交互模式默认只开 checkpoints
- 场景：交互模式、无 settings、无环境变量时，session 有 checkpoint manager，但 execution/background/work/acceptance 目录不创建。
- 验证：`cargo nextest run -p kiana-session -E 'test(interactive_default_enables_only_checkpoints)'`（`crates/kiana-session/tests/checkpoint_defaults.rs`）；`cargo nextest run -p kiana-coding-agent -E 'test(interactive_app_mode_requests)'`。
- 通过判据：`AgentSessionConfig.continuity_default = Some(checkpoints-only)` 时，`continuity` 运行时存在；`<state_dir>/checkpoints` 存在；`executions/background/work/acceptance` 目录均不存在；coding-agent 在 `AppMode::Interactive` 时构造的 options 带该默认值。
- 反例：只读工具轮次不产生任何 checkpoint commit；未发生变更工具调用时不追加映射条目。
- 兼容：非交互构造（`continuity_default: None`）行为与现状逐字节一致。

### WP14-AC05 显式关闭与 headless 不被默认值重开
- 场景：用户明确关闭 continuity，或运行 headless/`kiana exec`/SDK 时不默认开。
- 验证：`cargo nextest run -p kiana-session -E 'test(interactive_default)'`；`cargo nextest run -p kiana-coding-agent -E 'test(headless_does_not_enable_checkpoints)'`。
- 通过判据：`continuity_disabled=true` + `continuity_default=Some(...)` → 无 runtime；`settings.continuity=false` + 默认值 → 仍无 runtime；`KIANA_CONTINUITY=0` + 默认值 → 仍无 runtime；headless 构造不设置 `continuity_default`，checkpoint 目录不存在。
- 反例：`KIANA_CONTINUITY=1` 在显式 settings false 时也不能重开（沿用现有优先级测试）。
- 兼容：现有 `explicit_settings_disable_keeps_continuity_off` 不改语义。

### WP14-AC06 checkpoint 映射条目（字节稳定）
- 场景：Created checkpoint 后追加一条 custom 条目，能定位 turn 与 workdir；Unchanged / AlreadyCheckedThisTurn 不重复追加。
- 验证：`cargo nextest run -p kiana-session -E 'test(checkpoint_mapping)'`；快照用 `insta::assert_snapshot!`，文件按 insta 默认命名落在 `crates/kiana-session/tests/snapshots/`（`*.snap` 必须提交，`.snap.new` 不提交）。
- 通过判据：条目为 `{"type":"custom","customType":"kiana.checkpoint","data":{"workdir":...,"workdirKey":...,"commit":...,"turnId":...,"atMs":...},"id":...,"parentId":...,"timestamp":...}`，键序与现有 `append_custom_entry` 一致，`data` 由现有落盘序列化器（`kiana_json::js_object::stringify`）产出；同一 `(turn_id, workdir)` 第二次调用 `ensure_checkpoint` 返回 `AlreadyCheckedThisTurn`，条目数不增；`Unchanged` 路径条目数为 0；`parentId` 等于追加前的叶子。
- 反例：`ensure_checkpoint` 返回错误时不追加条目；流式过程中不追加（由 AC07 拒绝前置）。
- 兼容：**未知 `customType` 不是 `SessionEntry::Unknown`**——`parse_entry_object`（`session_manager.rs:1387-1431`）只在 `type` 未知时落 `Unknown`；`type:"custom"` 一律解析为 `SessionEntry::Custom(CustomEntry)`，`custom_type` 是任意 `String`，因此旧读取方原样保留该条目、不进 LLM 上下文、不需 schema 升级。

### WP14-AC07 旧会话无映射、旧格式与流式拒绝
- 场景：老会话没有 `kiana.checkpoint` 条目；v1/v2 会话仍可加载；流式时 `/rewind` 拒绝。
- 验证：`cargo nextest run -p kiana-session -E 'test(rewind_legacy_session_without_mapping)'`；`cargo nextest run -p kiana-session -E 'test(rewind_old_session_formats_still_load)'`；`cargo nextest run -p kiana-session -E 'test(rewind_rejects_while_streaming)'`。
- 通过判据：无映射时会话可加载，`/rewind` 的「仅代码」降级为最新检查点，返回值必须包含固定常量 `REWIND_NO_MAPPING_WARNING`（建议文案 `No checkpoint mapping for this message; restoring the latest checkpoint instead.`；测试断言该常量本身，不比对自由文本），不 panic；v1/v2 文件只读加载成功，写回仍是 v3 格式（沿用现有 migration）；流式状态返回 `TreeWhileStreaming` 类错误且工作区 mtime、会话文件字节均不变。
- 反例：损坏 JSONL 行仍按现有 recovery 分类处理，不因新增 custom 条目改变判定。
- 兼容：会话头部与未知条目字节保持原样；不重写未修改的会话文件。

### WP14-AC08 仅代码恢复的安全性
- 场景：`/rewind` 选「仅代码」或 `/restore <commit> confirm` 恢复工作区文件。
- 验证：`cargo nextest run -p kiana-session -E 'test(rewind_code)'`。
- 通过判据：agent 未改动的文件恢复到 commit 版本；用户手改过的文件被跳过并在结果里列出；目标目录含嵌套 `.git` 时拒绝且不写任何文件；格式非法（非 hex/超长/空）的 commit 由现有 `validate_commit`（`checkpoint/mod.rs:1279-1288`）返回 `CheckpointError::InvalidCommit`，不存在或歧义的 short-sha 返回 `InvalidCommit` 或明确 git 错误，两者均无写入（歧义候选列表由 rewind 层在调用 `restore` 前解析，见 AC10）；workdir 只读（目录 `0555`、文件 `0444`）时恢复失败、错误含路径、无部分写入（`RestoreTransaction` 回滚）；恢复中途失败时按现有 `RestoreTransaction`（`RestoreTransaction`，`checkpoint/mod.rs:958/970`）回滚，工作区字节与恢复前一致。
- 反例：commit 不属于当前 workdir 时拒绝；checkpoint 项目未挂载时按现有 prune 语义不复活。
- 兼容：复用现有 `restore(workdir, Some(commit), &ledger)`，不改变其语义。

### WP14-AC09 对话恢复与「代码 + 对话」
- 场景：选「仅对话」把叶子移到该用户消息的父条目，编辑器文本恢复；选「代码 + 对话」两者都做。
- 验证：`cargo nextest run -p kiana-session -E 'test(rewind_conversation)'`；`cargo nextest run -p kiana-session -E 'test(rewind_both)'`。
- 通过判据：`navigate_tree(target=user_message.parent)` 成功，返回的编辑器文本与记录一致；会话文件只追加导航所需条目（沿用现有规则），旧分支保留；`both` 先恢复代码再导航，代码失败则不导航且会话不变；仅对话在无 checkpoint 映射时仍可用。
- 反例：目标消息不是用户消息、目标 id 不存在、目标在当前叶子之后时全部拒绝且不写；压缩中拒绝。
- 兼容：`navigate_tree` 的 branch summary 行为不变，现有 tree navigation 测试零失败。

### WP14-AC10 `/restore` 列举与指定提交
- 场景：在现有预览/确认之上增加列举与指定提交，且旧调用不变。
- 验证：`cargo nextest run -p kiana-session -E 'test(restore_)'`；`cargo nextest run -p kiana-session -E 'test(work_command)'`（含既有 `crates/kiana-session/tests/work_command.rs:158-172`）。
- 通过判据：裸 `/restore` 仍预览最新；`/restore confirm` 仍恢复最新；`/restore list` 按时间倒序列出 commit 短 sha、时间、snapshots；`/restore <sha>` 预览该提交（输出该 commit 的 snapshots/time，数据来自 `list_checkpoints`）；`/restore <sha> confirm` 恢复该提交；`/restore bogus` 返回新 usage 文本且无写入；多余参数报 usage。
- 反例：`list` 与 `confirm` 组合非法；歧义 short-sha 报错并列出候选；checkpoint 为空时 `list` 返回明确空态而非错误（库层契约：`list_checkpoints` 对不存在的项目/ref 返回空 `Vec`，不返回 `NoCheckpoint`）。
- 兼容：`RESTORE_COMMAND_USAGE` 常量更新后仍为单行，现有断言同步更新（只改文案，不改裸/confirm/bogus 分支行为）。

### WP14-AC11 `/rewind`、`/checkpoint`、`/undo` 命令
- 场景：交互模式三个入口都工作，slash 表与帮助同步。
- 验证：`cargo nextest run -p kiana-core -E 'test(table_has_the_27_builtin_entries_in_order)'`；`cargo nextest run -p kiana-interactive -E 'test(rewind_command_mounts_the_rewind_selector)'`；`... -E 'test(undo_command)'`；`... -E 'test(checkpoint_list)'`。
- 通过判据：表内新增 `rewind`、`undo` 两项且顺序固定；`/checkpoint` 作为 `rewind` 别名解析，不新增第三项，`/checkpoint list` 等价于 `/rewind list`；`/rewind` 打开四项选择器；`/undo` 对上一轮同时回退代码与对话，状态行按 `format!("{} message{} reverted", n, if n == 1 { "" } else { "s" })` 输出（与 `opencode/packages/cli-rs/crates/tui/src/routes/session/messages/revert.rs:121` 同格式）；`/rewind list` 按时间倒序逐行输出 `短sha 时间 snapshots`（最新在首），`/rewind show` 输出最新提交的完整元数据，非法子命令返回 usage；空会话 `/rewind` 显示“无检查点”状态而非崩溃。
- 反例：headless 调 `/rewind`、`/checkpoint`、`/undo` 返回“仅交互模式可用”，退出码/返回错误可判定；`/undo` 无可回退轮次时明确提示且不改文件。
- 兼容：`/fork`、`/clone`、`/tree` 现有测试零失败；别名解析不影响未知命令的现有报错。

### WP14-AC12 双击 Escape `rewind`
- 场景：`doubleEscapeAction:"rewind"` 双击 Escape 打开 rewind 选择器；`none` 不动作；超时不触发。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(double_escape)'`，新增 `handle_escape` 测试钩子（与 345-392 的 test hooks 同风格）。
- 通过判据：500 ms 内两次 Escape 且编辑器为空 → 选择器挂载（`test_has_active_selector` 为真）；间隔 >500 ms 不触发；编辑器非空不触发；`none` 不触发；流式/压缩中不触发；`fork`/`tree` 现有行为不变。
- 反例：连续三次 Escape 只触发一次；触发后选择器已挂载时再次双击不重复挂载。
- 兼容：现有 `handle_escape` 的三条分支测试全部保留通过。

### WP14-AC13 `kiana sessions list`
- 场景：只读列出当前项目（默认）或全部项目的会话；支持 `--json`。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(sessions_list)'`，测试文件 `crates/kiana-coding-agent/tests/sessions_cli.rs`（复用 `tests/doctor.rs:30-75` harness）。
- 通过判据：表格含 id、短标题、更新时间、消息数、大小、健康标记（`ok`/`warn`/`fail`/`empty`/`unreadable`，映射自 `SessionFileHealth`：`Loadable{malformed_lines:0}`→`ok`、`Loadable{malformed_lines>0}`→`warn`、`InvalidSessionFile`→`fail`、`Empty`→`empty`、`diagnose_session_file` 返回 `Err`→`unreadable`；list 自行逐文件调用 `diagnose_session_file`，不调用会因单文件错误整体失败的 `diagnose_session_dir`，读失败不中止整表）；`--all` 跨所有 `--<cwd>--` 目录；空目录输出明确 “No sessions” 且退出 0；`--json` 先 `kiana_json::js_object::sort_js_keys` 再 `stringify`（两者均来自 `kiana_json::js_object`），同一 fixture 两次输出字节相同；非法参数退出 1；进程级用例套用 `tests/doctor.rs` 的 10s 超时，超时即失败。
- 反例：无法读取的会话文件标为 unreadable 而不是中止整表；参数 `--json --all` 组合合法。
- 兼容：`list` 不创建 agent state、不写日志、不改 session mtime（见 AC16）。

### WP14-AC14 `kiana sessions doctor`
- 场景：诊断单文件、单项目目录或全部；退出码可脚本判断。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(sessions_doctor)'`。
- 通过判据：健康 → 退出 0 且含 OK；可修复问题 → 退出 0 且含 WARN 与建议；不可修复/损坏 → 退出 1；未知参数、缺失目标 → 退出 1；输出分类计数与 `SessionDoctorReport` 一致；目录发现口径明确：`diagnose_session_dir` 只扫**传入的那一个**目录下的 `*.jsonl`（不递归、不扫 `.bak-*`），CLI 对 `<session_root>/--*--` 每个项目目录各调一次再合并统计（`--all` 时遍历所有项目目录）。
- 反例：只读文件系统下诊断不报错（因为不写）；损坏 UTF-8 文件被报告而非 panic；无读权限的会话文件或目录必须被报告：`diagnose_session_dir` 对 `read_dir` 与任一文件读取错误均返回 `Err`（现有实现即如此，`session_manager.rs:2687-2707`），CLI 必须打印出错路径并以退出码 1 结束，不静默跳过、不 panic。
- 兼容：doctor 只读，不生成 `.bak`、不改 mtime；无目标时默认当前项目目录（`get_default_session_dir_path`）而不是进程 CWD 的裸目录。

### WP14-AC15 `kiana sessions repair`
- 场景：默认 dry-run 只报告将采用的策略；`--apply` 才写，且可重复执行。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(sessions_repair)'`；库层 `cargo nextest run -p kiana-session-core -E 'test(repair)'`。
- 通过判据：dry-run 后文件字节与 mtime 不变；`--apply` 前创建 `.bak`（沿用现有 5 份滚动），修复结果与 `SessionRepairStrategy` 一致；第二次 `--apply` 为 no-op（幂等，不再生成新 `.bak`）；持锁 writer 存在时返回 busy、不写；损坏到无法判定时明确报告且保留原文件。
- 反例：`--apply` 与 `--dry-run` 同时给出报 usage；对目录 `--apply` 逐文件独立成败并汇总退出码（任一失败 → 1）；agent 目录只读时 `--apply` 退出 1 且不产生 `.bak`、原文件不变。
- 兼容：`repair_session_file` 的 writer lease 跨度（读/判定/备份/rename）不变。

### WP14-AC16 CLI 短路与只读保证
- 场景：`sessions list/doctor/repair` 在 settings 加载、迁移、日志初始化之前执行；坏配置也能用。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(sessions_commands_skip)'`；`... -E 'test(sessions_subcommand_help)'`。
- 通过判据：放置非法 `settings.json`、只读 agent 目录、准备 v1 会话时，`sessions list`/`doctor` 仍退出 0/1 且不产生 `logs/`、不生成 `.bak`、不改 v1 文件 mtime；`kiana sessions --help` 与 `tests/golden/sessions_help.txt` 一致；未知子命令退出 1 并打印 usage；进程级用例全部复用 `tests/doctor.rs:30-75` harness（`CARGO_BIN_EXE_kiana`、`env_clear`、10s 超时、捕获 stdout/stderr/code），超时即失败。
- 反例：`sessions purge` 允许在 settings 加载之后执行（需要 retention 配置），坏 settings 时退出 1 且不删除任何东西。
- 兼容：顶层 `kiana doctor` 的短路位置（app.rs 约 233-235）不被移动；`sessions` 短路插在其后（约 step 1.6）。

### WP14-AC17 retention 计划与应用
- 场景：按年龄、项目上限、命名保留生成删除计划；dry-run 不删；apply 移入 `.trash`。
- 验证：`cargo nextest run -p kiana-session-core -E 'test(retention)'`；`cargo nextest run -p kiana-coding-agent -E 'test(sessions_purge)'`。
- 通过判据：`cleanupPeriodDays:0` → 计划为空且提示禁用；mtime 早于 `now - cleanupPeriodDays` 的会话入选；`keepNamed` 中的字符串与会话 id 完全相等、或是会话标题的前缀（大小写敏感）时该会话不入选；每个项目按 mtime 倒序保留最新 `maxSessionsPerProject` 个，其余入选；`dryRun:true` 下文件数与 mtime 均不变；apply 后源文件消失、`.trash/<run-id>/` 出现同名文件；`trashFirst:false` 时直接 unlink；计划与执行输出相同的候选列表。
- 反例：不存在/空项目目录不报错；`maxSessionsPerProject:1` 不删唯一会话；符号链接不作为会话删除。
- 兼容：`keepNamed` 与年龄规则同时命中时保留优先；`.trash` 不参与 list 与下一轮扫描。

### WP14-AC18 GC 并发、崩溃与权限安全
- 场景：两个 purge 同时跑；有活跃 writer；trash 移动失败；进程被 `kill -9`；目录只读；用户取消。
- 验证：`cargo nextest run -p kiana-session-core -E 'test(maintenance)'`；`... -E 'test(retention_apply)'`；进程级 `cargo nextest run -p kiana-coding-agent -E 'test(sessions_purge_crash)'`、`... -E 'test(sessions_purge_locked)'`。
- 通过判据：
  - 第二个进程拿目录 `.maintenance.lock` 失败 → 输出 skipped 原因并退出 0，不删任何文件；拿到/拿不到都用 `FileLock::try_acquire_exclusive`，**非阻塞、不轮询、不设超时**（硬约束 #5）；实测第二次调用在 1s 内返回。
  - 持 `SessionWriterLease` 的会话被跳过并计数；trash 目标已存在导致 rename 失败时，源文件保留、本轮已移动项回滚、退出 1。
  - 崩溃（kill -9）恢复：purge 每移动一个文件输出一行进度；进程级测试读 stdout 到第一行进度后立即 `kill -9`。重启后断言：`list` 不含 `.trash` 内容；`源文件 ∪ .trash/<run-id>/ 文件` 恰等于初始集合（无丢失、无半写/零字节文件）；下一轮 purge 正常退出，不重复移动已在 trash 的文件。
  - 直接构造的崩溃残留（`.trash/<run-id>/` 半批文件 + 剩余源文件）不复活、不影响 list；同一输入重复 apply 幂等。
  - agent 目录只读时 `--apply` 退出 1、报告 EACCES 路径、不移动任何文件；交互侧 `/sessions purge` 持 `CancellationToken`，取消后停止移动并报告已完成批次，已入 trash 的文件保留（不自动回滚，避免二次失败）。
- 反例：锁文件本身损坏/不可写时报告错误而不是无锁继续；跨文件系统 rename 失败时按错误处理，不退回非原子复制删除。
- 兼容：`.trash` 目录名与现有 `sessions` 扫描互不冲突；`list_all_in` 现有测试零失败。

### WP14-AC19 检查点 retention 与展示上限
- 场景：`checkpointRetention` 驱动启动清理；`maxCheckpointsPerSession` 只截断展示。
- 验证：`cargo nextest run -p kiana-session -E 'test(retention_days_zero_disables_prune)'`；`... -E 'test(list_checkpoints_caps_at_max_per_session)'`；`... -E 'test(prune_keeps_active_project)'`。
- 通过判据：默认 30 天 / 1 GiB 与现状一致；`retentionDays:0` 时 `prune_checkpoints` 不删除任何项目；`maxBytes` 覆盖默认值；只有「workdir 已不存在 + 陈旧 + orphaned（父目录存在且 dev/ino 一致）」才被删，未挂载但无法证明删除的项目进 `kept_unreachable`，活跃/已挂载项目永不删；ledger 只为**保留下来的**项目裁剪（被删项目的目录整体消失，无需单独裁 ledger）；列表由新增 `CheckpointManager::list_checkpoints(workdir, Option<usize>)` 提供（只读 `git log` 按时间倒序遍历 commit 链，不写 repo；`latest_checkpoint` 保持现状），最多 `maxCheckpointsPerSession` 条且 commit 链完整（被截断的仍可经 short-sha 恢复）；`0` 表示不限。
- 反例：单个项目超过 maxBytes 但活跃时保留并报告；prune 失败不阻断会话启动（沿用现有容错）。
- 兼容：`RetentionPolicy::default()` 的 30 天 / 1 GiB 值不变；启动 prune 调用点（continuity.rs:447）不变。

### WP14-AC20 `/side`
- 场景：交互模式从当前叶子开 side，主会话不变；side 无工具；exit/save 行为明确；headless 拒绝。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(side_)'`；`cargo nextest run -p kiana-session -E 'test(side_session)'`。
- 通过判据：`/side` 后新建 side 会话文件，主会话文件字节与 mtime 不变；side 首条为 `{"type":"custom","customType":"kiana.side.boundary","data":{"parentSessionId":...,"title":"Side conversation boundary."}}`（标题/提示/developer 指令文本取自 codex `side_conversation.rs`），`set_active_tools_by_name(vec![])` 后任何工具调用被拒绝且错误文案为 “Side conversations cannot use tools”；`/side exit` 删除 side 文件并 `switch_session` 回主会话；`/side save` 保留 side 文件并回主会话；再次 `/side` 可开新 side；headless 返回“仅交互模式可用”。
- 反例：side 内再 `/side` 拒绝；主会话流式/压缩中开 side 拒绝；主会话文件被外部删除时 exit 报错但不 panic。
- 兼容：`fork`/`switch_session` 的现有测试零失败；side 不写 checkpoint 映射（side 不启用 continuity）。

### WP14-AC21 兼容、字节稳定与帮助黄金
- 场景：升级不改变旧数据字节与非变更路径输出。
- 验证：`cargo nextest run -p kiana-session-core -E 'test(migration)'`；`cargo nextest run -p kiana-session -E 'test(non_mutating_session_bytes)'`；`cargo nextest run -p kiana-coding-agent -E 'test(help)'`；`cargo nextest run -p kiana-coding-agent -E 'test(sessions_list_json_is_stable)'`。
- 通过判据：v1/v2/v3 会话加载测试全部通过，未写回时文件字节不变；交互默认开启但只有只读工具时，session JSONL 与关闭 continuity 的运行逐字节相同（无映射条目）；`kiana --help`、`help_with_extensions.txt`、`sessions_help.txt` 与新命令一致（golden 差异为空）；`sessions list --json` 使用固定 mtime fixture，insta 快照稳定；所有新增/更新的 `*.snap` 已提交，无 `.snap.new`。
- 反例：新键不会出现在旧版 `SettingsInput` 镜像测试中；未知 `customType` 仍原样保留。
- 兼容：不升 schema 版本；不新增依赖；`[profile.test] debug = 0` 不变。

### DoD（本 WP 完成定义）

- WP14-AC01..AC21 全部通过，测试无 `#[ignore]` 规避。
- 列出的 crate 测试零失败：`cargo nextest run -p kiana-config -p kiana-core -p kiana-session-core -p kiana-session -p kiana-coding-agent -p kiana-interactive`；doctest 若改公开 API 则 `cargo test --doc -p kiana-session -p kiana-session-core`。
- `cargo clippy -p kiana-config -p kiana-session-core -p kiana-session -p kiana-coding-agent -p kiana-interactive` 无新增 warning；`cargo fmt --check` 通过但**不运行** `cargo fmt` 改文件。
- 文档更新位置：`docs/guide/sessions.md`（checkpoint 默认、/rewind /undo、sessions 子命令、retention）、`docs/guide/cli.md`（`kiana sessions`）、`docs/guide/settings.md`（`sessionRetention`、`checkpointRetention`、`doubleEscapeAction:"rewind"`）、`docs/guide/interactive-mode.md`（新命令与双击）、`docs/guide/headless.md`（headless 默认关）、`ARCHITECTURE.md` §4/§5（新模块 `session_maintenance`、`rewind`、`side`、`sessions_cli`）。
- 无新增依赖；未改任何落盘格式版本；`.trash`、`kiana.checkpoint` 命名写入文档。
- 不引入线程/`Send` 重构；所有新增 JSON 输出走 kiana-json 序列化边界；维护锁用 `FileLock::try_acquire_exclusive`（非阻塞），取消用 `CancellationToken`。
- 合并前跑一次全量门禁：`cargo build -p kiana-env && cargo nextest run --workspace --profile ci`，已知时序 flake 允许重试两次，FLAKY 必须人工确认。

## 任务切片

> 每片 ≤2 天；顺序执行。每片结束都要求该片 AC 全绿、clippy 不新增 warning。

### S1 配置面与保留策略解析（1.5 天）
- 目标：新增 `sessionRetention`、`checkpointRetention`、`doubleEscapeAction:"rewind"` 的校验/解析/默认值；`SessionRetentionSettings` 与 `CheckpointRetentionSettings` 落到库层。`checkpointRetention` 的类型校验放在 `schema.rs` 新增的 `continuity` 对象分支（未列出的嵌套键继续放行），`retentionDays:-1` 等由该分支返回 `Err`。
- 可抄：`ClaudeCode/src/utils/cleanup.ts:23`（默认 30 天命名），其余自写。
- 落点：`crates/kiana-config/src/settings/schema.rs`、`strict.rs`、`defaults.rs`；`crates/kiana-session-core/src/session_retention.rs`；`crates/kiana-session/src/continuity.rs`（仅解析 `checkpointRetention`）。
- AC：AC01、AC02、AC03。
- 前置：WP01（配置单一来源约定）。

### S2 交互默认只开 checkpoints（1.5 天）
- 目标：`continuity_default` 贯穿 coding-agent → SDK → `AgentSessionConfig` → `core_init`；交互模式注入 checkpoints-only；headless 不注入；显式关闭优先。
- 可抄：无可抄源，自写（ClaudeCode 的默认开启是隐式的，无可复用代码）。
- 落点：`crates/kiana-coding-agent/src/app.rs`、`crates/kiana-session/src/sdk.rs`、`agent_session/types.rs`、`agent_session/core_init.rs`；测试 `crates/kiana-session/tests/checkpoint_defaults.rs`。
- AC：AC04、AC05。
- 前置：S1；WP13（headless/SDK 契约）确认交互判定口径。

### S3 checkpoint 与会话映射（2 天）
- 目标：把**已存在**的 `CheckpointOutcome`（`checkpoint/mod.rs:140-154`）从 `ensure_checkpoint_before_tool` 透传到 `ContinuityRuntime::checkpoint_before_tool`（现在 `continuity.rs:698-707` 返回 `()` 把它丢掉）再到 tool_policy；仅在 `Created` 时追加 `kiana.checkpoint` custom 条目；旧会话无映射可降级；条目字节稳定。
- 可抄：`ClaudeCode/src/utils/sessionStorage.ts:1092-1097`（条目形状）。
- 落点：`crates/kiana-session/src/agent_session/tool_policy.rs`、`crates/kiana-session/src/continuity.rs`（改返回类型）、新 `checkpoint_mapping.rs`、`accessors.rs` 使用处、`recovery_api.rs`；快照测试。
- AC：AC06、AC07。
- 前置：S2；AC01 的 kiana-json 序列化边界。

### S4 rewind 核心（2 天）
- 目标：新增 `rewind` 编排（代码/对话/两者），支持指定 commit、降级、流式拒绝；`/restore` 库层支持 list/短 sha。
- 可抄：`ClaudeCode/src/utils/fileHistory.ts:347-408,414-484,537-591,600-634`；`aider/aider/commands.py:553-655`（文件级回滚与拒绝条件）；`opencode/packages/core/src/session/revert.ts:22-112`（stage/plan 隐藏边界之后的 assistant 消息，对应对话回退）。
- 落点：新 `crates/kiana-session/src/agent_session/rewind.rs`；`crates/kiana-session/src/checkpoint/mod.rs`（新增 `list_checkpoints`，供 `/restore list` 与本片后的 `/rewind list` 使用）；`recovery_api.rs`；`panel_commands.rs`；测试 `crates/kiana-session/tests/rewind.rs`。
- AC：AC08、AC09、AC10。
- 前置：S3；现有 `navigate_tree`/`restore` 不改语义。

### S5 TUI 命令、选择器与双击（2 天）
- 目标：`/rewind`（别名 `/checkpoint`）、`/undo`、`/restore` 新参数、`doubleEscapeAction:"rewind"` 的 UI 接线；选择器四项。
- 可抄：`ClaudeCode/src/components/MessageSelector.tsx:31,45,93-131,177-240`；`opencode/packages/cli-rs/crates/tui/src/routes/session/messages/revert.rs:1,121`；`cline/apps/cli/src/tui/components/dialogs/checkpoint-picker.tsx:7-166`。
- 落点：`crates/kiana-core/src/slash_commands.rs`；`crates/kiana-interactive/src/interactive_mode/commands/rewind.rs`、`commands/mod.rs`（handle_escape）、`src/components/rewind_selector.rs`；测试 `interactive_mode_rewind.rs`。
- AC：AC11、AC12。
- 前置：S4；WP15（命令注册/面板约定）。若 WP15 未落地，按现有 if-chain 实现并在交接说明中标注。

### S6 `kiana sessions` CLI（2 天）
- 目标：`list/doctor/repair` 子命令 + 早期短路；`--json` 稳定；repair dry-run/apply/.bak/幂等/busy。
- 可抄：`codex/codex-rs/cli/src/main.rs:213-234,364-426`（子命令形状）；`opencode/packages/cli-rs/crates/cli/src/commands/session.rs:23-125`（Rust 会话 list/delete、table/json、空态）；`goose/crates/goose/src/session/legacy.rs:14-60`（旧 `*.jsonl` 容错读取）；`ClaudeCode/src/utils/listSessionsImpl.ts:169-260,439-454`、`sessionRestore.ts:99-200`（列表字段）。
- 落点：新 `crates/kiana-coding-agent/src/sessions_cli.rs`；`app.rs` 短路；`tests/sessions_cli.rs`；golden `tests/golden/sessions_help.txt`。
- AC：AC13、AC14、AC15、AC16。
- 前置：S1（settings 键）；WP02（顶层 CLI 路由）；现有 `diagnose_*`/`repair_session_file` 不改语义。

### S7 会话 retention 引擎与 purge（2 天）
- 目标：`session_maintenance` 计划/执行、`.trash`、维护锁、writer 跳过、回滚；`sessions purge` 与 `/sessions purge` 共用；检查点 retention 接入启动 prune 与列表上限。
- 可抄：`ClaudeCode/src/utils/cleanup.ts:155-265`；`codex/codex-rs/rollout/src/maintenance.rs:16-52`；`codex/codex-rs/thread-store/src/local/archive_thread.rs:15-146`；`hermes-agent/agent/checkpoints/maintenance.py:38-365`（orphan 判定、prune 锁与永不抛出）；`hermes-agent/hermes_cli/checkpoints.py:28-188`（status/prune/clear 表格与确认）。
- 落点：新 `crates/kiana-session-core/src/session_maintenance.rs`；`crates/kiana-session/src/checkpoint/mod.rs`（把 `maxCheckpointsPerSession` 接到 S4 的 `list_checkpoints` 上限；prune 参数）；`crates/kiana-session/src/continuity.rs`（策略注入）；`sessions_cli.rs`；测试 `session_retention.rs`。
- 硬约束：不引入线程/`Send` 约束；CLI 侧保持同步 IO，交互侧 `/sessions purge` 走 `spawn_local` 并沿调用链传 `CancellationToken`（硬约束 #4/#5）；维护锁只用 `try_acquire_exclusive`，不用超时轮询。
- AC：AC17、AC18、AC19。
- 前置：S6；WP19（周期调度，本 WP 不接）。

### S8 `/side`（2 天）
- 目标：fork 出 side、boundary 消息、全禁工具、exit/save、headless 拒绝。
- 可抄：`codex/codex-rs/context-fragments/src/side_conversation.rs:10-46,100`；`codex/codex-rs/tui/src/app/side.rs:15-57,178-185`；`ClaudeCode/src/utils/sideQuestion.ts:86-90`。
- 落点：新 `crates/kiana-session/src/agent_session/side.rs`；`crates/kiana-interactive/src/interactive_mode/commands/side.rs`、`side_state.rs`；测试 `interactive_mode_side.rs`。
- AC：AC20。
- 前置：S5；`AgentSessionRuntime::fork/switch_session` 现成能力。

### S9 兼容验收、文档与全量门禁（1.5 天）
- 目标：补齐 AC21 的字节/迁移/帮助 golden；文档五处更新；跑全量门禁并记录 flake。
- 可抄：无可抄源，自写。
- 落点：`crates/kiana-coding-agent/tests/golden/*`；`crates/kiana-session-core/tests/session_manager_repair.rs`（新增只读 plan 测试）；`docs/guide/*.md`、`ARCHITECTURE.md`。
- AC：AC21 + DoD 全部。
- 前置：S1-S8 全部合入。

## 依赖与开放问题

### 依赖

- **WP01（配置单一来源）**：`sessionRetention` 的 schema/默认/文档归属与 WP01 一致；若 WP01 先落，S1 只加键不另建体系。
- **WP02（CLI 路由与 profiles）**：`kiana sessions` 子命令挂在哪个解析层、`--json/--all` 的通用约定，按 WP02 的 top-level 路由实现；本 WP 不重写 parse_args。
- **WP13（headless/SDK 契约）**：交互 vs headless 的判定必须复用 WP13 的 `AppMode`/入口分类；`/rewind`/`/side` 在 headless 的拒绝文案与错误类型需与 WP13 对齐。
- **WP15（命令与 TUI 注册）**：`/rewind`、`/undo`、`/sessions`、选择器、双击 Escape 的注册位与 help golden 归 WP15 管；本 WP 只提供命令实现与表项。若 WP15 未先落，按现有 if-chain 落地并在 PR 中标注将来迁移点。
- **WP19（运维/doctor/周期清理）**：自动定期 purge、doctor 汇总中的 retention 状态归 WP19；本 WP 只提供库与一次性 CLI。
- 软依赖：WP03（诊断/热重载）不影响本 WP，但 doctor 输出字段若被 WP03 调整，以 WP03 为准。

### 开放问题

1. **交互判定对 SDK 调用者的口径**：`continuity_default` 只在 coding-agent 的 Interactive 入口设置；外部 SDK 调用者是否也应有一个显式 `interactive: true` 开关？当前按「无默认、调用者显式传」处理。
2. **checkpointRetention 的作用域**：按 `<agent_dir>/continuity` 全局，还是按 session/项目？v1 取全局，避免每个 session 一套策略导致 prune 不可预测。
3. **per-commit 清理是否永远不做**：commit 链决定旧恢复点可用性，本 WP 明确不删；若未来要做，需要重写 checkpoint 存储模型（每个恢复点独立 ref 或 manifest）。
4. **purge 是否连带删除被删会话的 checkpoint 映射与 ledger**：v1 不删（映射在会话文件里随之进 `.trash`；checkpoint 项目由自己的 prune 按活跃度处理）。是否需要 `--with-checkpoints` 留给后续。
5. **`/side exit` 的交互形态**：v1 用显式 `/side exit` 与 `/side save`；是否需要在退出时弹确认、以及主会话若已前进是否允许切回，仍待产品确认。
6. **side 工具策略**：v1 全禁（对齐 ClaudeCode 的 deny-all）。是否允许只读工具（read/grep）需评估信息泄露与实现复杂度。
7. **自动 GC 的触发点**：本 WP 只手动触发；是否在启动时跑（类似 ClaudeCode 的 cleanup）以及是否受 `dryRun` 默认保护，交 WP19 决定。
8. **`/rewind` 与 compression 边界**：压缩后的会话中，压缩点之前的用户消息不可见时，选择器只展示可见范围还是允许按 checkpoint 时间恢复？v1 只展示消息树中可见的用户消息，压缩中等价拒绝。
9. **`/sessions` 面板命令归属**：`/sessions list|purge` 是否应作为 `PANEL_COMMANDS` 的一员、由 WP15 的 panel 框架承载；本 WP 先在 panel_commands 追加，若 WP15 有统一面板机制则迁移。
10. **`summarize` 恢复选项**：ClaudeCode 支持以摘要替代回退；Kiana 的 branch summary 机制不同，是否值得实现留待后续评估，本 WP 不做。
