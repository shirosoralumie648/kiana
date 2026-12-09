# Slice `REL-S2-repo`: 补齐专业开源/商业软件仓协作与发布标配文件

## 1. 严格边界与禁令
- **唯一可修改路径**：
  - `CHANGELOG.md`（新建）
  - `CONTRIBUTING.md`（新建）
  - `.github/CODEOWNERS`（新建）
  - `.github/ISSUE_TEMPLATE/bug_report.yml`（新建）
  - `.github/ISSUE_TEMPLATE/feature_request.yml`（新建）
  - `.github/ISSUE_TEMPLATE/config.yml`（新建）
  - `.github/pull_request_template.md`（新建）
  - `SECURITY.md`（增量补充漏洞负责任披露入口与响应 SLA，保留既有安全模型全文）
  - `docs/plans/slices/REL-S2-repo_result.md`（新建）
- **绝对禁止修改**：任何 Rust 代码、`Cargo.toml`、`Cargo.lock`、`.github/workflows/**`、`docs/plans/PROJECT-MASTER-PLAN.md` 或其他文件；禁止任何 `git` 写操作。
- **权威依据**：
  - `docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md` §2、§5、§6
  - `docs/release/release-process.md` §4、§7
  - `SECURITY.md`、`CLAUDE.md`

## 2. 核心交付清单
1. **`CHANGELOG.md`**：遵循 Keep a Changelog 1.1.0 与 SemVer 规范，包含 `[Unreleased]`（清晰列出 `v1.0` 规划中的核心变更分类：Added / Changed / Fixed / Security）与历史 `[0.1.0-alpha]` 条目，供 `release.yml` 与 `check_release_artifacts.py` 打包校验。
2. **`CONTRIBUTING.md`**：面向外部与内部贡献者的简明开发指南——环境要求（Rust 1.97+ / Node 22+ / Python 3.10+）、分支与小 PR 纪律、核心工程红线（37-crate DAG、`kiana-json`、LocalSet、`desktop/` 隔离、7-crate WASM、双语 i18n）、本地必跑检查命令与提交规范。
3. **`.github/CODEOWNERS`**：按架构域（核心 Rust 运行时、安全/沙箱/权限、模型与工作流、Desktop IDE 前端与 Tauri 壳、TUI、SDK、协议、CI/发布脚本与文档）建立清晰清晰的 Owner 路由模板（使用清晰占位团队标识并加注释说明首次启用前替换为实际 GitHub Org 团队名）。
4. **GitHub Issue / PR 模板**：
   - `.github/ISSUE_TEMPLATE/bug_report.yml`：结构化 YAML 表单，强制采集版本、OS/终端/桌面环境、复现步骤、以及是否附带 `kiana doctor --bundle` 脱敏诊断包（显式提醒切勿粘贴 API Key/Token）；
   - `.github/ISSUE_TEMPLATE/feature_request.yml`：结构化需求与场景表单；
   - `.github/ISSUE_TEMPLATE/config.yml`：将安全漏洞直接导向 `SECURITY.md` 私有通道；
   - `.github/pull_request_template.md`：PR 自查表（编译/nextest/clippy/架构 5 项/CPO 红线/桌面隔离/i18n/是否更新 CHANGELOG）。
5. **完善 `SECURITY.md`**：在不删除原有安全模型内容的前提下，新增「负责任漏洞披露（Vulnerability Disclosure）」章节，明确优先使用 GitHub Security Advisories 私有上报、影响范围、建议附带信息与响应时间目标（确认 ≤ 48h，高危修复目标说明）。

## 3. 验收命令（全部必须退出 0）
```bash
python3 - <<'PY'
import yaml
from pathlib import Path
for f in (
  ".github/ISSUE_TEMPLATE/bug_report.yml",
  ".github/ISSUE_TEMPLATE/feature_request.yml",
  ".github/ISSUE_TEMPLATE/config.yml",
):
    data = yaml.safe_load(Path(f).read_text(encoding="utf-8"))
    assert isinstance(data, dict), f"{f} invalid yaml"
for f in ("CHANGELOG.md", "CONTRIBUTING.md", ".github/CODEOWNERS", ".github/pull_request_template.md", "SECURITY.md"):
    assert Path(f).stat().st_size > 200, f"{f} too small"
print("OK: all repo governance & release standard files validated.")
PY
python3 scripts/check_architecture.py --check-docs
```
将完整交付与验收记录写入 `docs/plans/slices/REL-S2-repo_result.md`。
