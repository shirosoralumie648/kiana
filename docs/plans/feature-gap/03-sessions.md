# 会话持久化、恢复与回退

## 现状

会话子系统已经不是"能用"的程度，而是这个仓库里完成度最高的一块：磁盘格式是自描述的追加式 JSONL 会话树（`SessionHeader` + `id/parentId` + 内存 leaf 指针，`crates/kiana-session-core/src/session_manager.rs:838/1330/4828`），带 schema v1→v3 迁移、迁移前最多 5 份备份、temp+rename 原子重写、`Unknown` 条目向前兼容，以及跨进程 flock 写者租约（`session_writer_lease.rs:65-152`）。上层入口基本齐备：`--continue` / `--resume` 选择器 / `--session` / `--session-id` / `--fork` / `--session-dir` / `--no-session`、`/new` `/resume` `/fork` `/clone` `/tree` `/name` `/export` `/import` `/share` `/bug` `/compact`、带搜索/预览/删除/跨项目范围的选择器，以及一套显式的崩溃恢复分类与续跑（`recovery.rs:60-100`、`RecoveryContinuation`、`RecoveryPlan::apply`）。真正的差距不在"存"，而在"回退"这条用户回路：Claude Code 的 `/rewind`（六选项、100 检查点、对话+代码统一回退）在 Kiana 没有对应入口，能力散在 `/tree`（切分支 + 摘要）与面板 `/restore`（只能回滚最新检查点，`panel_commands.rs:114`、`agent_session/mod.rs:2164-2175` 固定传 `None`）两处；检查点默认关闭（`core_init.rs:43-50`）；`/undo`、`/clear`、`/cd`、会话 GC 全缺；体检/修复只有库 API（`diagnose_session_file:2677`、`repair_session_file:2766`，文档 `docs/guide/troubleshooting.md:487` 自己写明"CLI 子命令尚未接线"）；检查点与账本保留期硬编码 30 天 / 1 GiB / 10000 条（`checkpoint/mod.rs:911-925`、`continuity.rs:553-557`）。配置侧入口存在但碎片化：`sessionDir` 已进严格 schema 却没有值校验与设置 UI，`continuity` 仍是 `FieldSchema::any()` 未类型化、不进 `--help`、默认关，文档 `settings.md:380` 的 continuity 形状还漏了代码里有的 `work`。

## 功能清单

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
|---|---|---|---|---|---|---|---|
| 追加式 JSONL 会话树（header + id/parentId + leaf） | 每会话一个 JSONL 转录 | 有本地会话记录（存储路径待确认） | ✅完整 | `session_manager.rs:838` `SessionHeader`、`:1330` `SessionEntry`、`:4828` `LeafPointer` | P0 | M | 保持格式；新增字段只走版本化迁移 |
| 会话头元数据 id/cwd/version | ✅ | 待确认 | ✅完整 | `session_manager.rs:838` | P0 | S | 头里补 agent 版本与 worktree 标识 |
| 未知条目向前兼容 | 待确认 | 待确认 | ✅完整 | `SessionEntry::Unknown` `:1371/1386/1430` | P1 | S | 保留未知行，导入时原样透传 |
| schema 版本与 v1→v3 迁移 | ✅ | 待确认 | ✅完整 | `CURRENT_SESSION_VERSION=3.0` `:95`；`migrate_session_entries:2186`；`:2197-2270` | P0 | M | 加 v4 时补迁移快照测试 |
| 迁移前备份（最多 5 份） | 无对应机制 | 待确认 | ✅完整 | `MAX_SESSION_FILE_BACKUPS:125`；`create_session_backup:2274`；`prune_session_backups:2312` | P1 | S | 增加"从 .bak 恢复"命令 |
| 原子重写（temp + rename） | 待确认 | 待确认 | ✅完整 | `session_manager.rs` 重写/迁移路径 | P1 | S | 导出 JSONL 也改原子写（见下） |
| 字节稳定 JSON 序列化 | 待确认 | 待确认 | ✅完整 | `entry_json_string:1739`；`kiana-json`（CLAUDE.md 硬约束 #3） | P0 | M | 不变量测试固化 |
| 坏行容错解析 | 待确认 | 待确认 | 🟡部分 | `parse_session_entries:2377-2420` 静默丢弃坏行，无计数、无告警 | P1 | S | 丢弃时计数并在 `/doctor` 显示 |
| 会话体检 diagnose | 无 | 待确认 | ⚪stub | `diagnose_session_file:2677`、`diagnose_session_dir:2687`；唯一调用方是 `crates/kiana-session-core/tests/session_manager_repair.rs`；CLI 未接线 | P1 | M | `kiana sessions doctor` + `/sessions doctor` |
| 会话修复 repair | 无 | 待确认 | ⚪stub | `repair_session_file:2766`、`SessionRepairStrategy`；同上仅测试调用 | P1 | M | CLI 接线，默认 dry-run，必须留 .bak |
| 跨进程写者租约 | 无 | 待确认 | ✅完整（独有） | `session_writer_lease.rs:65/71-108`；锁文件 `.<file>.lock` `:145-152`；获取顺序 `core_init.rs:53-75` | P1 | M | 增加 stale lock 诊断与 `--force-unlock` |
| 会话 GC / 保留期清理 | `/cleanupPeriodDays` 默认 30 天 | `history.max_bytes` 按大小截断 | ❌缺失 | 全仓库无会话清理代码；`schema.rs` 无 cleanupPeriodDays/sessionRetention | P1 | M | `sessionRetention` + `sessions purge` |
| 默认会话目录编码（`--<cwd>--`） | 按项目目录 | 待确认 | ✅完整 | `get_default_session_dir_path:3186-3213`；`get_default_session_dir:3213` | P0 | S | 文档化编码规则与冲突情况 |
| sessionDir 三层优先级 | 无（固定目录） | 待确认 | ✅完整 | `args.rs:165`；`app.rs:500-520`；`settings/mod.rs:1711-1719`；`docs/guide/sessions.md:61-68` | P0 | S | 加绝对路径/可写校验与设置 UI |
| 会话 ID 生成 UUIDv7（回退 v4） | UUID 文件名 | 待确认 | ✅完整 | `create_session_id:1969-1976` | P0 | S | 保持 |
| 会话 ID 校验 | `--session-id` 校验 UUID | 待确认 | ✅完整 | `assert_valid_session_id:1982-2004`（首尾字母数字，中间 `-_.`） | P0 | S | 错误信息给出示例 |
| `--continue` 续最近会话 | `--continue` | `codex resume` | ✅完整 | `args.rs:144`；`app.rs:1781-1784`；`continue_recent:5351`；`find_most_recent_session:3249` | P0 | S | 支持 `-c <name>` |
| `--resume` 启动选择器 | `--resume` + 选择器（Space/Ctrl+R/Ctrl+A） | `codex resume` + 搜索 | 🟡部分 | `args.rs:146` 为 bool；`app.rs:1725-1772`；启动端 `cli/session_picker.rs:153-157` 传 `rename_session: None`，无法重命名 | P0 | S | 启动选择器开放重命名回调 |
| `--session <path/id>` | `--resume <id/name/path>` | `codex resume <id>` | ✅完整（不含名称） | `app.rs:1712-1724`；`resolve_session_path:1425-1484`（路径/精确 id/本地前缀/全局精确或前缀） | P0 | M | 接受名称与 `name#id` 简写 |
| `--session-id` 指定新会话 ID | `--session-id <uuid>` | 待确认 | ✅完整 | `args.rs:161`；`app.rs:1788-1802`；`validate_session_id_flags:1562` | P1 | S | 与 `--fork` 冲突矩阵补测试 |
| 按名称定位会话（CLI 侧） | `--resume <name>` | `/resume` 可搜索名称 | ❌缺失 | `resolve_session_path:1425-1484` 无名称分支；`get_session_name:6430` 仅用于展示 | P2 | S | 名称精确/前缀匹配，歧义时回退选择器 |
| 选择器搜索（短语/模糊/`re:`/排序） | 选择器搜索 | 搜索 | ✅完整 | `session_selector_search.rs:1113/1422/1448`；`SortMode:920`；`NameFilter:934` | P1 | M | 增加按名称排序列 |
| 选择器预览（f3，尾部 64 KiB） | Space 预览 | 待确认 | ✅完整 | `session_selector.rs:115/1367/1640` | P1 | S | 模块注释 `:31/:37` 仍写 `→`，改 f3（文档漂移） |
| 选择器删除（trash → unlink） | 待确认 | 待确认 | ✅完整 | `delete_session_file:1293`；`keybindings.rs:351` ctrl+d | P1 | S | 默认改为归档，删除需二次确认 |
| 跨项目范围 all | Ctrl+A 所有项目 | 待确认 | ✅完整 | `SessionScope:119`；`toggle_scope:1126` | P2 | S | 记住上次范围 |
| 路径列 / 排序切换 | 有 | 待确认 | ✅完整 | `keybindings.rs:340/345` `toggleSessionPath/toggleSessionSort` | P2 | S | 列宽可配置 |
| `sessions list` 子命令 | 无 | `codex resume` 列表 | ❌缺失 | `args.rs` 无；`docs/guide/sessions.md:90-110` 无 | P2 | S | 与 doctor/purge 合并成一个子命令组 |
| 会话树 + leaf 指针 | `/branch` 分支 | 线性（fork 复制） | ✅完整 | `LeafPointer:4828`；`get_tree:6927`；`build_context_entries:4004`；`build_session_projection:4062` | P1 | M | 树导出可视化增强 |
| `/tree` 交互切换分支 | 无对应 UI | ❌ | ✅完整 | `commands/session.rs:479` `show_tree_selector`、`:597` `navigate_tree_from_selector`；`agent_session/mod.rs:4519` `navigate_tree` | P1 | M | 记住上次过滤设置 |
| 分支摘要（三选一、可取消、扩展钩子） | summarize from here | ❌ | ✅完整 | `navigate_tree:4519+`；`abort_branch_summary:3689`；`branchSummary` 默认 16384/不追问 `defaults.rs` | P1 | L | 摘要结果可编辑后再落盘 |
| `/fork` 到任意历史用户消息 | `/fork` / `--fork-session` | `codex fork`、Esc×2 | ✅完整 | `commands/session.rs:421`、`:341`；`fork_from:5401` | P1 | M | 分叉时可选摘要 |
| `/clone` 在 leaf 复制 | 待确认 | 待确认 | ✅完整 | `commands/session.rs:442`；`fork_from:5401` | P2 | S | — |
| `--fork` CLI | `--fork-session` | `codex fork` | ✅完整 | `args.rs:163`；`app.rs:1682-1708`；`validate_fork_flags:1536` | P1 | S | 支持 fork 到名称 |
| 条目标签与时间戳显示 | 待确认 | 待确认 | ✅完整 | `tree_selector.rs:920/1066`；`SessionEntry` label 类型 | P2 | S | 标签搜索 |
| 双 Esc 回填上一用户消息并分叉 | 无（用 rewind） | Esc×2 编辑并 fork | 🟡部分 | `handle_escape:714-740`（500ms）；`doubleEscapeAction` 默认 Tree `defaults.rs:222`；`fork_to_user_message:421` 回填编辑器 | P1 | M | 新增 `"rewind"` 取值并默认 rewind |
| `/undo` 撤销上一轮（对话+代码） | `/undo` 即 `/rewind` | ❌ | ❌缺失 | `BUILTIN_SLASH_COMMANDS` 25 条无 undo（`slash_commands.rs`）；`PANEL_COMMANDS` 无 | P1 | S | `/undo` 直接映射 rewind 的"对话+代码" |
| `/rewind` 六选项回退菜单 | `/rewind`（对话/代码/两者/摘要/取消，100 检查点） | ❌ | ❌缺失 | `slash_commands.rs` 无；能力散在 `/tree` 与 `/restore` | P1 | L | 统一 rewind 入口，聚合 tree + checkpoint |
| `/checkpoint` 别名与检查点列表 | `/rewind` 列检查点 | ❌ | ❌缺失 | 无 slash 命令；`get_session_stats:4780` 不含检查点 | P2 | S | `/checkpoint list` 展示时间/工具/提交 |
| `/clear`（= `/reset` = `/new`） | `/clear` 有，`/reset`/`/new` 别名 | `/clear` | 🟡部分 | 仅 `/new`（`commands/mod.rs:1086-1094`；`misc.rs:322-350` 提示 "New session started"），无 `/clear` `/reset` 别名 | P1 | S | 加别名，语义区分"新会话"与"清屏" |
| 检查点：变更工具前自动快照 | 自动（每轮） | 待确认 | 🟡部分（默认关） | `continuity.rs:73-91/109-137`；`core_init.rs:43-50` 默认 OFF；`tool_policy.rs:58` `checkpoint_before_mutating_tool`；`checkpoint/mod.rs:53-65` `MUTATING_TOOL_NAMES` | P1 | L | 交互 TUI 默认开，非交互保持关 |
| 检查点触发覆盖 bash/powershell | 覆盖工作树 | 待确认 | ✅完整 | `MUTATING_TOOL_NAMES` 含 `bash/powershell` `checkpoint/mod.rs:53-65`；`is_mutating_tool:69` | P1 | S | 文档澄清"工具前全树快照"而非按效果枚举 |
| 检查点恢复跳过项（用户改动/符号链接/嵌套仓库） | 有 rewind 限制说明 | 待确认 | 🟡部分 | `checkpoint/mod.rs:371-450` `restore(workdir, commit, ledger)`；`RestoreReport` 跳过字段 `~:948-950`；嵌套仓库拒绝 | P2 | M | 恢复前展示将跳过清单并要求确认 |
| `/restore` 只回滚最新检查点 | `/rewind` 可选任一 | ❌ | 🟡部分 | `panel_commands.rs:114` "Usage: /restore [confirm]"、`:527-570` 仅 `[]`/`["confirm"]`；`agent_session/mod.rs:2164-2175` 固定传 `None`（API 本身支持 commit `checkpoint/mod.rs:371-450`） | P1 | M | `/restore list`、`/restore <commit>`、`/restore confirm` |
| 检查点/账本保留策略可配置 | `cleanupPeriodDays` | 待确认 | ❌缺失 | `checkpoint/mod.rs:911-925` 默认 30 天 / 1 GiB；`continuity.rs:553-557` 硬编码 `RetentionPolicy::default()`；`ledger.rs:31/33` 30 天 / 10000 条 | P1 | S | `continuity.checkpointRetention` |
| 恢复分类（Clean/InterruptedPrompt/InterruptedTurn/Degraded） | 待确认 | 待确认 | ✅完整 | `recovery.rs:60-100`；`agent_session/mod.rs:2051` `recovery_classification` | P1 | M | 状态栏/`/status` 可见 |
| 恢复续跑（重放用户/合成工具结果） | 待确认 | 待确认 | ✅完整 | `RecoveryContinuation` `recovery.rs:~215`；`RecoveryPlan::continuation:~245`；`resume_recovery_continuation:2080`；`app.rs:817-833` | P1 | M | 续跑前提示用户 |
| 幂等规范化修复 | — | — | ✅完整 | `RecoveryPlan::apply:279+`；`core_init.rs:53-75` 仅 InterruptedTurn 写 canonical repair | P1 | M | 加回归测试锁幂等性 |
| HTML 导出（整树 + 叶子） | ❌（文本导出） | ❌（Markdown） | ✅完整（独有） | `kiana-export/src/index.rs:1190-1240/163`；`agent_session/mod.rs:4790` | P1 | M | 支持导出指定分支 |
| JSONL 导出（当前分支线性） | 原生 JSONL | 待确认 | 🟡部分 | `session_export.rs:163-196` 截断式非原子写；`export_to_jsonl:4870` | P1 | S | 原子写 + `--all-branches` |
| Markdown / 纯文本导出 | `/export` 纯文本 | `/export` Markdown | ❌缺失 | `export_import_share.rs:67-90` 只有 `.jsonl` 与 HTML | P2 | S | 新增 md 渲染器，与 HTML 共用中间表示 |
| `/export` 格式选择 | 固定文本 | 固定 Markdown | 🟡部分 | `export_import_share.rs:67-90` 按后缀判定；CLI `--export` 恒 HTML（`app.rs:396-402`、`kiana-export/index.rs:1251+` `export_from_file`） | P2 | S | `sessionExport.defaultFormat` + `--export-format` |
| `/import`（仅 Kiana JSONL） | 待确认 | 待确认 | 🟡部分 | `agent_session_runtime.rs:1005` `import_from_jsonl`；原子 staging；`MissingSessionCwd` 处理 | P1 | M | 支持选择导入 leaf 与冲突改名 |
| 跨工具导入（CC/Codex 转录） | — | — | ❌缺失 | 仅识别 Kiana JSONL | P2 | L | 适配器：CC JSONL、Codex rollout |
| `/share`（Radius / gist / auto） | 待确认 | `codex cloud` | ✅完整 | `session_share.rs:551/664`；Auto 回退 `:575-610`；`settings` 默认 Auto | P2 | M | 分享前脱敏预览 |
| `/bug` 报告打包 | `/bug` | 待确认 | ✅完整 | `export_import_share.rs:241`；`summarize_for_bug_report` `agent_session/mod.rs:~4902` | P2 | S | 附诊断摘要（接 doctor） |
| `--serve` 守护（SSE/WS/REST + token） | 无 | 待确认 | ✅完整（独有） | `kiana-rpc-print/src/daemon.rs:51-78/109`；`app.rs:2751` | P2 | L | 多会话与恢复事件流 |
| 会话命名 | `/rename` | 待确认 | 🟡部分 | 仅 `/name`（`export_import_share.rs:352`）；`append_session_info:6395`；`slash_commands.rs` 无 rename | P2 | S | 加 `/rename` 别名 |
| `--worktree` 工作树隔离 | `--worktree/-w` | 待确认 | ❌缺失 | `args.rs` 无 worktree 参数 | P1 | L | 与检查点/会话目录映射协同 |
| 后台 / 云端会话 | `/fork` 后台会话、agents 视图 | `codex cloud` | ❌缺失 | 无对应 crate 与入口 | P2 | L | 后置；先做本地后台任务 |
| `/cd` 切换目录并重定位会话 | `/cd` | `/cd`、`/pwd` | ❌缺失 | `slash_commands.rs` 无 cd；CLI 亦无 `--cd` | P1 | M | 切换后按新 cwd 计算默认会话目录 |
| 会话归档 | 待确认 | 待确认 | ❌缺失 | 会话头无 archived 字段；选择器只有物理删除（`delete_session_file:1293`） | P2 | M | 头加 `archivedAt`，选择器过滤 |
| 压缩后落盘与续跑 | `/compact` | `/compact` | ✅完整 | `get_latest_compaction_entry:4137`；`build_session_projection:4062` | P1 | M | 压缩前强制检查点 |
| 会话统计 | `/status` | `/status` | ✅完整 | `get_session_stats:4780` | P2 | S | 增加检查点/保留期信息 |
| 全屏转录搜索 | 有搜索 | 待确认 | ✅完整 | `alt_screen.rs:2150/3015`；`alt_screen_search.rs:472/486`；`keybindings.rs:413-414` 默认 ctrl+shift+f | P2 | S | 搜索历史跨会话 |

## 用户现在怎么配置

**配置文件位置（实际生效的两层）**

- 全局：`<agent_dir>/settings.json`，`agent_dir` 默认 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖；配置目录名 `.kiana` 见 `crates/kiana-core/src/config.rs:163/178`，`get_agent_dir:1638`。
- 项目：`<cwd>/.kiana/settings.json`，仅在项目被信任时合并。装配点是 `crates/kiana-config/src/settings/mod.rs:1199-1218` `create_with_options`（`SettingsPaths:706-709`）。
- 另有独立的 `ConfigLayers` 分层栈：`managed-settings.json`、`enterprise-settings.json`、`~/.kiana/settings.json`、`.kiana/settings.local.json`（`crates/kiana-config/src/settings/layers.rs:160-162`，说明见 `:79-83`）。这套栈**不**参与 `sessionDir` 与 `continuity` 的取值（coding-agent / interactive 中无读取方），只用于配置来源展示。这是当前最容易误解的一处"两套配置栈"。

**格式**：JSON，经 `Settings` 严格 schema 校验（未知键在严格模式下报错）。与会话相关的键：

| 键 | 类型/默认 | 作用 | 证据 |
|---|---|---|---|
| `sessionDir` | string，无默认（未设则按默认编码） | 覆盖会话目录；优先级 `--session-dir` > `KIANA_CODING_AGENT_SESSION_DIR` > `settings.sessionDir` > 默认；空串视为未设 | `schema.rs:889`；`settings/mod.rs:1711-1719`；`app.rs:500-520`；`docs/guide/sessions.md:61-68` |
| `sessionShareDestination` | `auto` / `gist` / `radius`，默认 `auto` | `/share` 的去向 | `defaults.rs:182`；`settings/mod.rs:2143` |
| `doubleEscapeAction` | `fork` / `tree` / `none`，默认 `tree` | 双 Esc 行为（500ms 内） | `schema.rs:333`；`defaults.rs:222`；`settings/mod.rs:3351`；`commands/mod.rs:714-740` |
| `treeFilterMode` | 默认 `default` | `/tree` 初始过滤 | `defaults.rs:223`；`settings/mod.rs:3372` |
| `branchSummary.reserveTokens` | 默认 16384 | 分支摘要预留 token | `defaults.rs:652-655`；`settings/mod.rs:2203` |
| `branchSummary.skipPrompt` | 默认 `false` | 切分支时不询问是否摘要 | 同上 |
| `continuity` | `bool` 或对象 `{enabled, dir, execution, checkpoints, background, work, acceptance}`；默认关闭 | 检查点/执行连续性总开关（生产环境实际开关在 settings；环境变量只作总闸与逐项覆盖） | `continuity.rs:73-91/207-235`；`core_init.rs:43-50`；`strict.rs:292`（`FieldSchema::any()`，未类型化）；`docs/guide/sessions.md:301-357` |

注意 `continuity` 对象缺 `enabled` 时按"开"处理（`settings/mod.rs`? 实为 `continuity.rs:207-235` `from_settings`），全部子项都关时整体返回 `None`。

**环境变量**

- `KIANA_CODING_AGENT_DIR`：agent 根目录（连带默认会话目录）。
- `KIANA_CODING_AGENT_SESSION_DIR`：会话目录，优先级介于 CLI 与 settings 之间。
- `KIANA_CONTINUITY`：连续性总开关（kill-switch）。
- `KIANA_CONTINUITY_EXECUTION` / `_CHECKPOINTS` / `_BACKGROUND` / `_WORK` / `_ACCEPTANCE`：逐项覆盖（`continuity.rs:109-137/156-168`）。
- `KIANA_CONTINUITY_DIR`：连续性状态根目录，默认 `<agent_dir>/continuity`。

CLI `--help` 的 env 段只列了前两个（`cli/args.rs:924`），`KIANA_CONTINUITY*` 全部未出现在帮助里。

**CLI 参数**（`crates/kiana-coding-agent/src/cli/args.rs`）

- `--continue` / `-c`（:144，bool）、`--resume` / `-r`（:146，bool，只能开选择器）、`--session <path|id>`（:159）、`--session-id <id>`（:161）、`--fork <path|id>`（:163）、`--session-dir <dir>`（:165）、`--no-session`（:157）、`--name` / `-n`（:155）。
- `--export <file> [output]`（:210-211，恒 HTML）、`--serve` / `--serve-addr` / `--serve-token`（:238-243）。
- 冲突校验：`--fork` 与 `--session`/`--continue`/`--resume`/`--no-session` 互斥（`app.rs:1536` `validate_fork_flags`）；`--session-id` 与 `--session`/`--continue`/`--resume` 互斥（`:1562` `validate_session_id_flags`）。
- 不存在：`--list-sessions`、`--cd`、`--worktree`、`--export-format`、任何 retention/GC 参数。

**斜杠命令与面板命令**

- 已接通：`/new`（`commands/mod.rs:1086-1094`）、`/resume`（`:1138`）、`/fork`（`:1032`）、`/clone`（`:1037`）、`/tree`（`:1047`）、`/name`（`:996`）、`/session`（`:1001`）、`/export`（`:928`）、`/import`（`:940`）、`/share`（`:952`）、`/bug`（`:963`）、`/compact`。
- 面板命令 `/restore [confirm]`（`panel_commands.rs:81/114/527-570`），不是 BUILTIN 斜杠命令，仅在面板上下文可用。
- 不存在：`/clear`、`/reset`、`/undo`、`/rewind`、`/checkpoint`、`/cd`、`/archive`、`/rename`、`/sessions`、`/doctor`。

**键位**（`crates/kiana-config/src/keybindings/mod.rs`，共 90 个 id）

- `app.session.new` / `app.session.tree` / `app.session.fork` / `app.session.resume`（:311-314）**默认均未绑定**。
- `app.session.rename` = ctrl+r（:349）、`app.session.preview` = f3（:350）、`app.session.delete` = ctrl+d（:351）、`toggleSessionPath`（:340）、`toggleSessionSort`（:345）。
- 全屏转录搜索 `tui.altScreen.search` 默认 ctrl+shift+f（`kiana-tui/src/keybindings.rs:413-414`）。
- 双 Esc 500ms 窗口内生效（`commands/mod.rs:714-740`）。

**当前问题**

1. **命名碎片化**：同一语义多套名字——`/name` 无 `/rename`；`/new` 无 `/clear` `/reset`；回退能力分裂为 `/tree`（切分支）与 `/restore`（回滚文件），没有 `/rewind` `/undo` 这一层用户心智入口。
2. **`sessionDir` 校验只到类型**：已进 `known_keys` 与严格 schema（`schema.rs:963` 附近、`strict.rs`），但没有绝对路径/可写/存在性校验，也没有设置 UI；空串在 `get_session_dir:1711-1719` 返回 `Some("")`，由调用方各自判空（`app.rs:500-520`），属于约定而非校验。
3. **`continuity` 未类型化**：`strict.rs:292` 用 `FieldSchema::any()`，文档承认"运行时通过 `Settings::raw` 读取，但不在 known_keys 的声明表里"；默认关闭、不进 `--help`、设置 UI 不暴露；`docs/guide/settings.md:380` 的形状漏了代码支持的 `work`。
4. **无保留期/GC**：会话只增不减；检查点与账本保留期写死（`checkpoint/mod.rs:911-925`、`ledger.rs:31/33`），用户无法调。
5. **启动选择器不能重命名**：`cli/session_picker.rs:153-157` 传 `rename_session: None`、`show_rename_hint: Some(false)`，而会话内 `/resume` 选择器有重命名回调（`session_selector.rs:800+`），两处能力不一致。
6. **体检/修复无入口**：`diagnose_*` / `repair_*` 只有库 API 与测试调用，`docs/guide/troubleshooting.md:487` 明确写"当前为库 API，CLI 子命令尚未接线"。
7. **导出/导入不对称**：CLI `--export` 恒 HTML，TUI 靠 `.jsonl` 后缀切换；没有 Markdown/纯文本；`/import` 只认 Kiana JSONL。
8. **文档漂移**：选择器模块注释写预览键是 `→`（`session_selector.rs:31/37`），实际是 f3（`:115`）；`settings.md:380` 与 `sessions.md:318` 的 continuity 形状不一致。
9. **两套配置栈**：`SettingsManager`（生效）与 `ConfigLayers`（来源展示）并存，用户在 `~/.kiana/settings.json` 里写 `sessionDir` 不会生效，且文档未说明。

## 建议的配置形态

原则：只演进现有 `settings.json` 与会话 JSONL，不引入第二套配置系统；所有新键先做"读时兼容、写时版本化"，默认行为保持今天的字节输出。

```jsonc
// <agent_dir>/settings.json 或 <cwd>/.kiana/settings.json
{
  // 已有：会话目录。新增值校验（必须绝对路径或 ~ 开头、必须可创建/可写）
  "sessionDir": "/data/kiana/sessions",

  // 新增：会话保留策略（对应 CC 的 cleanupPeriodDays），默认只提示不删除
  "sessionRetention": {
    "cleanupPeriodDays": 30,      // 0 表示永不清理
    "maxSessionsPerProject": 500,
    "keepNamed": true,            // 有 name 的会话永不自动删
    "trashFirst": true,           // 先移入回收目录，可 undo
    "dryRun": true                // 首版默认 dry-run，`sessions purge --apply` 才真删
  },

  // 新增：导出默认格式，CLI 与 /export 共用
  "sessionExport": {
    "defaultFormat": "html",      // html | jsonl | md
    "includeAllBranches": false
  },

  // 已有键升级：从 any() 提升为 bool 或对象；缺省字段语义不变
  "continuity": {
    "enabled": true,
    "dir": "~/.kiana/agent/continuity",
    "execution": false,
    "checkpoints": true,          // 交互 TUI 默认开；execution/background/work/acceptance 仍默认关
    "background": false,
    "work": false,
    "acceptance": false,
    "checkpointRetention": {      // 取代硬编码 30 天 / 1 GiB
      "retentionDays": 30,
      "maxBytes": 1073741824,
      "maxCheckpointsPerSession": 100
    }
  },

  // 已有键扩展：新增 rewind 取值；/rewind 落地后默认改为 rewind
  "doubleEscapeAction": "rewind", // fork | tree | none | rewind

  "branchSummary": { "reserveTokens": 16384, "skipPrompt": false }
}
```

CLI 侧（只加参数，不改现有语义）：

```bash
kiana --continue                      # 已有
kiana --resume                        # 已有：选择器（开放重命名）
kiana --resume "fix login"            # 新增：名称/前缀直接恢复
kiana --session <name|id|path>        # 扩展：接受名称
kiana --export out.md --format md     # 新增：显式格式
kiana sessions list --all             # 新增子命令组
kiana sessions doctor <dir|id>        # 接线现有 diagnose
kiana sessions repair <id> --apply    # 接线现有 repair，默认 dry-run
kiana sessions purge --dry-run        # 按 sessionRetention 计算
```

斜杠命令（在现有 `/tree`、`/restore` 之上聚合，不新造底层能力）：

- `/rewind`：六选项——仅对话 / 仅代码 / 对话+代码 / 从此处摘要 / 摘要到此处 / 取消。对话侧复用 `navigate_tree`，代码侧复用检查点 `restore(commit)`。
- `/undo`：`/rewind` 的"对话+代码"快捷方式。
- `/restore [list|<commit>|confirm]`：把现有面板命令提升为斜杠命令，`list` 走 `latest_checkpoint` + ledger 枚举。
- `/checkpoint [list|show]`：展示检查点时间、触发工具、commit。
- `/clear`、`/reset`：别名到 `/new`；`/rename`：别名到 `/name`。
- `/sessions [list|purge|doctor]`：与 CLI 子命令共用实现。
- `/cd <dir>`：切换 cwd 后按新目录重算默认会话目录，并写一条 `session_info` 记录。

## Kiana 独有能力

- **版本化、可迁移、可备份的会话契约**：v1→v3 自动迁移 + 最多 5 份 `.bak`（`session_manager.rs:95/125/2186/2274`），迁移前原子备份，这是 CC/Codex 都没有明说的能力。
- **会话内真树 + `/tree` UI**：条目级 `parentId` 与 leaf 指针（`:4828`）、任意节点切换、三选项分支摘要、标签与时间戳显示（`tree_selector.rs:920/1066`），而 Codex 是 fork 复制、CC 是 `/branch`。
- **显式崩溃恢复语义**：`RecoveryClass` 四分类 + `RecoveryContinuation`（重放用户消息 / 合成工具结果）+ 幂等 canonical repair（`recovery.rs:60-100/279+`），恢复不是"猜"，而是分类后给出计划。
- **跨进程写者租约**：`.<session>.lock` flock，Busy 时零写入（`session_writer_lease.rs:65-152`），多进程/TUI+daemon 并存不会写坏会话。
- **每工作目录私有 git 检查点 + sha256 账本 + 事务回滚**：按 (turn, workdir) 去重，恢复失败整体回滚，跳过用户已编辑/符号链接/嵌套仓库文件（`checkpoint/mod.rs:371-450/911-925`，`ledger.rs`）。
- **整树 HTML 导出**：包含全部树条目、leaf、系统提示与工具清单（`kiana-export/src/index.rs:1190-1240`），同伴只有纯文本或 Markdown。
- **内置 `--serve` 守护**：单会话 SSE/WS/REST + Bearer token + `/healthz`（`kiana-rpc-print/src/daemon.rs:51-78`），加上 `/share`（Radius/gist/Auto）与 `/bug` 打包，会话可直接对外服务与分享。
- **未知条目无损保留**：`SessionEntry::Unknown`（`session_manager.rs:1371/1386/1430`）让旧版本打开新版本会话不丢数据，fork/clone 也保留未知行。
- **跨项目会话浏览**：选择器 all scope + f3 预览 + 搜索/排序（`session_selector.rs:115/119`，`session_selector_search.rs:1113`）。
