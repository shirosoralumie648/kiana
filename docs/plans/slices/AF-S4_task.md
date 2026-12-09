# Slice `AF-S4`: 主会话 7 层 Prompt 正式切换、输出语言 `auto`/全角色透传、`billion-context` 摘要工艺快赢与 Context X-Ray i18n/缓存归因

## 上位依据
- [docs/plans/plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md](../plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md) Batch 2B `AF-S4`
- [docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) §5.1–§5.4、§7（`MAW-10`、`MAW-12`）
- [docs/plans/PROJECT-MASTER-PLAN.md](../PROJECT-MASTER-PLAN.md) 2026-12-06 增量修订

## 精确可写路径（严格边界）
- `crates/kiana-compaction/src/{structured_summary,compaction/summary,fallback}.rs`（及必要拆分子模块与 `crates/kiana-compaction/tests/**`）
- `crates/kiana-resources/src/system_prompt/{language,layered,templates}.rs`（及 `crates/kiana-resources/tests/**`）
- `crates/kiana-session/src/agent_session/{tool_loadout,tool_registry,core_init,mod}.rs`（仅切换 7 层组装与透传 `output_language`，保留旧入口兼容）
- `crates/kiana-session/src/work_pm_v2/roles.rs`、`crates/kiana-session/src/fleet/session_executor.rs`、`crates/kiana-session/src/cockpit_projection.rs`、`crates/kiana-session/tests/**`
- `crates/kiana-rpc-print/src/daemon/**`、`crates/kiana-host/src/ide/**`（透出 Cache Miss 归因与 `<output_language>` 层）
- `crates/kiana-interactive/src/cockpit/**`、`crates/kiana-interactive/src/workbench/operations/i18n.rs`、`crates/kiana-interactive/tests/**`
- `desktop/ui/src/cockpit/ContextXRayPanel.tsx`、`desktop/ui/src/state/**`、`desktop/ui/src/api/**`、`desktop/ui/src/i18n/{en,zh-CN}.json`、`desktop/ui/tests/**`
- `docs/plans/slices/AF-S4_result.md`

**严禁修改**：根 `Cargo.toml`/`Cargo.lock`、`.config/arch-ratchet.json`；禁止直接复制 `billion-context` 源码（独立洁净室 Rust 实现）；严禁新增任何严格 CPO 违规（全仓保持 0/0）或破坏 7/7 WASM 严格可移植；严禁执行 git 写命令。

## 核心交付要求
1. **主会话 7 层 Prompt 正式切换与输出语言 `auto`/全角色透传（`kiana-resources` + `kiana-session`）**：
   - 系统提示词静态正文（`mode_contract`、`truth_and_cockpit`、`tools`、`rules`、内置角色模板）坚守**英文单一真源**，绝不翻译多套指令正文；
   - 在 `crates/kiana-resources/src/system_prompt/language.rs` 补齐默认 `auto`（指示模型跟随用户当轮输入语言进行解释与决策说明，同时保持代码、文件路径、命令与协议状态字 `Submitted` / `Accepted` / `Passed` / `SpecTestConflict` / `GoalContract` 原样），并支持显式锁定语言（如 `zh`/`en`/`ja`）；
   - 在 `crates/kiana-resources/src/system_prompt/layered.rs` 显式将 `output_language` 固定在 `DYNAMIC_BOUNDARY` 之下（`4e` 槽位，位于 `addendum` 之后、`project_context` 之前），切语言**100% 不击穿静态前缀 KV-Cache**，并在分段元数据中输出 `output_language` 的 Token 估算；
   - 将默认单 Agent 主会话切换至 `build_layered_system_prompt(PromptMode::AgentPrecision, ...)`（保留旧兼容入口不破既有外部调用），并将 `output_language`（含默认 `auto`）统一透传给主会话、Work Master PM / Sub-PM 与 Fleet 子代理。
2. **吸收 `billion-context` 摘要工艺快赢（独立 Rust 实现进 `kiana-compaction`，保 7/7 WASM）**：
   - **防旧指令复燃标注**：结构化摘要模板及确定性回退将历史任务状态显式标注为历史快照（`TASK AS OF THIS BLOCK`），用户原话引用必须附带来源锚点（如 turn/msg/`file:line`）否则只能转述，防止已过时的旧指令在压缩后复燃；
   - **未完成目标跨代透传**：尚未完成的用户诉求以 `Open objectives` 单行条目强制跨代保留；
   - **丢弃大块输出功能摘要 + 媒体句柄保留**：丢弃超大输出时保留“功能内容摘要”而非仅记录文件路径，并保留媒体/产物句柄（如 `artifact://`、图片/音频/附件引用）；
   - **源语言保持规则**：明确要求摘要保留对话源语言（不擅自把中文对话压缩成英文摘要），并在确定性回退与结构化摘要测试中实测覆盖中文对话。
3. **Context X-Ray 展示层 i18n 与 4 类轻量 Cache Miss 归因（`kiana-session` + Daemon + Desktop + TUI）**：
   - 参考 `billion-context` Cache Ledger 口径，在会话/投影层实现 4 类轻量 **Cache Miss 归因**：
     1. `normal_suffix_growth`（正常新增后缀）
     2. `compaction_repay`（压缩重付）
     3. `upstream_ttl_expired`（上游 TTL 过期）
     4. `model_or_prefix_changed`（模型或前缀变更）
   - 在 Desktop `ContextXRayPanel.tsx` 与 TUI `/context inspect`（`kiana-interactive/src/cockpit/**`）中，将 7 层标签、说明文案、`CACHED_PREFIX`/`DYNAMIC_SUFFIX` 徽标与 4 类 Cache Miss 归因全部接入 `en`/`zh-CN` i18n，同时**展开原始 Prompt 时忠实显示实际发送给模型的英文原文**。

## 验收命令（全部必须退出 0）
1. `cargo fmt --all -- --check`；
2. `cargo clippy --locked -p kiana-compaction -p kiana-resources -p kiana-session -p kiana-rpc-print -p kiana-interactive -p kiana-host --all-targets -- -D warnings`；
3. `cargo nextest run --locked -p kiana-compaction -p kiana-resources -p kiana-session -p kiana-rpc-print -p kiana-interactive -p kiana-host`（0 失败，含主会话/Work/Fleet 切语言静态前缀 SHA-256 不变抓包、中文摘要保源语/防复燃/`Open objectives` 回归与 4 类 Cache Miss 归因测试）；
4. `(cd desktop/ui && npm run build && npm test && npm run check:branding)` 及全套 Playwright E2E（23/23）；
5. `python3 scripts/check_architecture.py`（5/5）、`python3 scripts/check_cpo_redlines.py --check --strict`（0/0）、`python3 scripts/check_wasm_portability.py --strict-all`（7/7）、`python3 scripts/check_desktop_isolation.py`、`python3 scripts/check_i18n_catalog.py`。
