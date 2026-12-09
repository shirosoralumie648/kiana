# Slice `M0-S2`: 动态模型 `/v1/models` 远端发现、Preflight 实测与 Desktop/TUI 可视化管理闭环

## 上位依据
- [docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) §2.1–§2.4、§6、§7（`MAW-02`、`MAW-03`）
- 前置已完成：`M0-S1`（三层合并引擎 + 逐条容错 + 真 Ultra/Thinking 钳制）与 `U1-S1`（`kiana-host --protocol http` Local Daemon）。

## 精确可写路径（严格边界）
- `crates/kiana-config/src/models/remote_catalog.rs`（及相关 `crates/kiana-config/src/models/mod.rs` 导出）
- `crates/kiana-host/src/ide/models_api.rs`（及 `crates/kiana-host/src/ide/mod.rs` 路由挂载）
- `crates/kiana-interactive/src/cockpit/model_manager.rs`（及 `crates/kiana-interactive/src/cockpit/mod.rs` 导出，不重写巨石 selector）
- `desktop/ui/src/ide/settings/ModelsSettings.tsx`（及对应单测 `desktop/ui/tests/unit/models_settings.test.ts`）
- `desktop/ui/src/i18n/{en,zh-CN}.json`
- `docs/plans/slices/M0-S2_result.md`

**严禁修改**：根 `Cargo.toml`/`Cargo.lock`、`.config/arch-ratchet.json`、`crates/kiana-ai/**`；严禁执行 git 写命令。

## 核心交付要求
1. **`remote_catalog.rs`（`/v1/models` 动态发现 + ETag 缓存 + Preflight 体检）**：
   - 支持任意 OpenAI-compatible 网关、Anthropic/Google 兼容端点、本地引擎（Ollama `:11434`、LM Studio `:1234`、vLLM、`llama-server`）或 `new-api` 网关拉取 `/v1/models`；
   - 写入/读取 `models-store.json` 缓存（带 `etag`、`fetched_at`、离线优雅回退），自动推断合理基础元数据并可被 `models.json` Patch 覆写；
   - 实现 `preflight_model(...)`：发起真实或本地 mock-server 可测的轻量探测请求，依次核验连通性/TLS/鉴权、流式首包、Tool Calling（可选）以及请求 Thinking 档位与真实生效档位（返回 `{ ok, latency_ms, requested_thinking, effective_thinking, clamped, warnings, error }`）。
2. **Local Daemon REST API（`crates/kiana-host/src/ide/models_api.rs`）**：
   - `GET /api/v1/models`：返回三层合并后的完整模型目录（标明 `source: seed|discovered|override|define`、诊断告警列表、以及有效思考预算表）；
   - `POST/PUT/DELETE /api/v1/providers/:id`：Provider 与模型增量 Patch 的可视化 CRUD（写入 `~/.kiana/agent/models.json` 或受托路径，保持逐条容错、不破坏未编辑项，严禁回显明文密钥）；
   - `POST /api/v1/providers/:id/discover`：一键触发 `/v1/models` 发现并刷新运行时目录；
   - `POST /api/v1/models/preflight`：运行连通与思考档位实测；
   - 同步推送 `model.effort_applied` 事件载荷（含 `requested` / `effective` / `clamped` / `budget_tokens`）。
3. **Desktop 可视化模型管理器（`ModelsSettings.tsx`）+ TUI 新管理组件（`model_manager.rs`）**：
   - Desktop：提供 Provider 列表/新增/编辑/删除、一键“刷新 `/v1/models`”、单模型字段编辑（`contextWindow`、`maxOutputTokens`、6 档 `thinking.budgets`、费率、`extraBody`）、一键 Preflight 实测与状态回显；
   - TUI：新建精简模块 `crates/kiana-interactive/src/cockpit/model_manager.rs`（≤ 600 生产行），支持列表筛选、显示 `source` 来源、显示 `requested → effective` 档位与预算、触发发现与预检，零新增架构 ratchet/CPO 违规。
4. **真机回环自测（覆盖 `MAW-02`）**：
   - 启动本地 loopback 模拟 OpenAI-compatible `/v1/models` + `/v1/chat/completions` 服务端，验证从 `discover` → CRUD 修改预算与费率 → 合并重读 → `preflight` 返回真实 `requested → effective` 全闭环。

## 验收命令与证据输出
1. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo nextest run -p kiana-config -p kiana-host -p kiana-interactive` 全绿；
2. `(cd desktop/ui && npm run build && npm test)` 退出 0；
3. `python3 scripts/check_architecture.py && python3 scripts/check_i18n_catalog.py && python3 scripts/check_desktop_isolation.py && python3 scripts/check_cpo_redlines.py --check` 退出 0；
4. 完整结果与 `MAW-02` 实测证据写入 `docs/plans/slices/M0-S2_result.md`。
