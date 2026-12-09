# Slice `U0-S2`: 落地内置 `.kiana/` 动态角色模板、工作流模板与 Orca 风格编排技能

## 1. 严格边界与禁令
- **唯一可修改路径**：
  - `.kiana/agents/**`（新建）
  - `.kiana/workflows/**`（新建）
  - `.kiana/skills/fleet-orchestration/SKILL.md`（新建）
  - `docs/plans/slices/U0-S2_result.md`（新建）
- **绝对禁止修改**：任何 Rust 代码、`Cargo.toml`、`Cargo.lock`、`desktop/` 或其他文档；禁止任何 `git` 写操作。
- **权威依据**：
  - `docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md` §3.2、§3.4、§4.3、§5.2

## 2. 核心交付清单
1. **在 `.kiana/agents/` 创建 4 份开箱即用、符合规格的声明式角色模板（Markdown Frontmatter + 精炼指令正文，正文 ≤ 250 tokens）**：
   - `.kiana/agents/scout.md`（只读深搜，`permission_mode: read_only`，`isolation: shared`，输出带 `file:line` 证据的结构化发现与缺口）
   - `.kiana/agents/builder.md`（编码实现，`permission_mode: workspace`，`isolation: worktree`，输出 4 段回执、严守 `write_scope` 与冻结接口）
   - `.kiana/agents/reviewer.md`（只读对抗架构与代码审查，`permission_mode: read_only`，专找缺陷/边界/性能/安全/风格漂移，不改生产代码）
   - `.kiana/agents/verifier.md`（受控独立验收官，`permission_mode: read_only`，严格遵循 `Submitted ≠ Accepted` 与 `SpecTestConflict`，不听信 Builder 自述）
2. **在 `.kiana/workflows/` 创建 2 份可直接被工作流引擎解析的动态 YAML 工作流模板（覆盖规格 §3.4 全部 6 类节点：`agent`、`fleet`、`command`、`router`、`human_gate`、`loop`）**：
   - `.kiana/workflows/feature-delivery.yaml`：`scout` 调研 → `human_gate` 方案确认 → `fleet` 并发 `builder` 扇出实施 → `command` 确定性构建/测试 → `router` 分流 → `loop`（失败回环修复）→ `reviewer` + `verifier` 独立双层验收；
   - `.kiana/workflows/bugfix-loop.yaml`：`scout` 复现定位 → `builder` 最小补丁 → `command` 回归测试 → `router` + `loop`（上限 3 轮）→ `verifier` 终验。
3. **在 `.kiana/skills/fleet-orchestration/SKILL.md` 创建 Orca 风格多代理集群编排技能**：
   - 教会 Agent Lead 与 Work PM 何时单兵、何时 `fleet.spawn`（Worktree 隔离）、何时 `fleet.steer`/`fleet.patch`/`fleet.handoff`、何时用 `tasks.*` 共享任务板、如何签发 6 字段 `RoleCharter` 以及如何避免无限消息循环与过度派工。

## 3. 验收命令（全部必须退出 0）
```bash
python3 - <<'PY'
from pathlib import Path
import re, yaml

agents = ["scout", "builder", "reviewer", "verifier"]
for a in agents:
    p = Path(f".kiana/agents/{a}.md")
    txt = p.read_text(encoding="utf-8")
    m = re.match(r"^---\n(.*?)\n---\n(.*)$", txt, re.S)
    assert m, f"{p} missing frontmatter"
    fm = yaml.safe_load(m.group(1))
    for k in ("id", "display_name", "harness", "model", "thinking", "isolation", "permission_mode", "tools"):
        assert k in fm, f"{p} missing {k}"
    assert len(m.group(2).strip()) > 50, f"{p} body too short"

for wf in ("feature-delivery", "bugfix-loop"):
    p = Path(f".kiana/workflows/{wf}.yaml")
    data = yaml.safe_load(p.read_text(encoding="utf-8"))
    assert data.get("schema_version") == 1
    assert isinstance(data.get("nodes"), list) and len(data["nodes"]) >= 4

skill = Path(".kiana/skills/fleet-orchestration/SKILL.md")
assert skill.exists() and "fleet.spawn" in skill.read_text(encoding="utf-8")
print("OK: all .kiana agents, workflows, and orchestration skill validated.")
PY
```
将完整清单与校验输出写入 `docs/plans/slices/U0-S2_result.md`。
