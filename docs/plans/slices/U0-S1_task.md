# Slice `U0-S1`: 冻结 Local Daemon IDE+Agent HTTP/WS JSON Schema 与开源许可归属（`NOTICE`）

## 1. 严格边界与禁令
- **唯一可修改路径**：
  - `protocol/ide-local-v1.schema.json`（新建）
  - `NOTICE`
  - `docs/plans/slices/U0-S1_result.md`（新建）
- **绝对禁止修改**：任何 Rust 代码、`Cargo.toml`、`Cargo.lock`、`protocol/manifest.json` 既有 v3 契约或任何其他文件；禁止任何 `git` 写操作。
- **权威依据**：
  - `docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md` §2、§6、§10、§12
  - `docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md` §2、§3、§4、§6
  - `reference_project/opencode/LICENSE`、`reference_project/codex/LICENSE`、`NOTICE`

## 2. 核心交付清单
1. **创建 `protocol/ide-local-v1.schema.json`（JSON Schema Draft 2020-12，确定性键序与完整描述）**：
   - 定义 `kiana-local-http-v1` 启动握手帧（`ReadyFrame`：`ok`, `protocol`, `base_url`, `ws_url`, `pid`, `protocol_schema`, `capabilities`）；
   - 定义全部 REST/WS 请求与响应 `$defs`：
     - IDE 工作区：`SpaceInfo`, `OpenSpaceRequest`, `FileTreeNode`, `FileReadResponse`, `FileWriteRequest`, `EtagConflictResponse`, `FileOpRequest`, `SearchResponse`, `ReplaceRequest`, `ReplaceResponse`；
     - Git 与审查：`GitStatusResponse`, `GitDiffResponse`, `GitHunkActionRequest`, `GitHunkActionResponse`, `GitBlameEntry`, `GitCommitRequest`；
     - 终端与 LSP：`TerminalCreateRequest`, `TerminalWsFrame`, `LspBridgeHandshake`；
     - 四层透明驾驶舱事件：`CockpitExecCellEvent`, `CockpitDecisionEvent`, `CockpitFileTouchEvent`, `CockpitContextXRayEvent`, `SteerWithAnchorsParams`；
     - 动态模型管理：`ProviderConfigPatch`, `ModelOverridePatch`, `ThinkingConfig`, `PreflightResult`, `EffortAppliedEvent`；
     - Agent 动态集群、工作流与 PMP `RoleCharter`：`AgentDefinitionSpec`, `FleetSpawnRequest`, `FleetTreeNode`, `FleetPatchRequest`, `FleetHandoffRequest`, `WorkflowDagSpec`, `WorkflowPatchLiveRequest`, `RoleCharter`（6 字段 + 400 token 预算约束）, `ChangeRequest`。
2. **更新根 `NOTICE`**：
   - 保留既有 Pi / oh-my-pi 归属与 `reference_project/` 非发行声明；
   - 新增清晰的第三方开源归属条目：
     - OpenCode (`https://github.com/anomalyco/opencode`, MIT License) — 用于 Desktop UI 设计系统、组件与会话渲染底座及 TUI 视觉规范参考；
     - Monaco Editor (`https://github.com/microsoft/monaco-editor`, MIT License) — Desktop IDE 编辑器内核；
     - `@pierre/diffs` / `@pierre/trees` / `ghostty-web`（MIT License）；
     - OpenAI Codex CLI (`https://github.com/openai/codex`, Apache License 2.0) — TUI `ExecCell`/`BottomPane` 与协作契约设计参考；
     - Orca (`https://github.com/stablyai/orca`, MIT License) — Worktree 多代理集群与编排原语设计参考。

## 3. 验收命令（全部必须退出 0）
```bash
python3 - <<'PY'
import json
from pathlib import Path
data = json.loads(Path("protocol/ide-local-v1.schema.json").read_text(encoding="utf-8"))
assert data.get("$schema", "").startswith("https://json-schema.org/draft/2020-12/")
defs = data.get("$defs", {})
required = [
  "ReadyFrame", "SpaceInfo", "FileReadResponse", "FileWriteRequest", "EtagConflictResponse",
  "GitDiffResponse", "GitHunkActionRequest", "CockpitExecCellEvent", "CockpitDecisionEvent",
  "CockpitFileTouchEvent", "CockpitContextXRayEvent", "SteerWithAnchorsParams",
  "ProviderConfigPatch", "ModelOverridePatch", "AgentDefinitionSpec", "FleetTreeNode",
  "WorkflowDagSpec", "RoleCharter", "ChangeRequest"
]
missing = [k for k in required if k not in defs]
assert not missing, f"missing $defs: {missing}"
print(f"OK: {len(defs)} $defs validated.")
PY
python3 scripts/check_architecture.py --check-docs
```
将完整实施细节与验收结果写入 `docs/plans/slices/U0-S1_result.md`。
