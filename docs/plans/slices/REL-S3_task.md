# Slice `REL-S3` (`U4`): 断连 Resync、Playwright 5 条真机金链路 E2E、视觉回归、大仓压测、红队安全与 `MAW-01..12` 联合验真

## 上位依据
- [docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) §6.3、§9（`UI-01..12`）
- [docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) §7（`MAW-01..12`）
- [docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md) §4–§7
- 前置已完成：`U2-S2`、`U2-S3`、`U3-S3`、`M0-S2`、`AF-S3`。

## 精确可写路径（严格边界）
- `desktop/ui/tests/e2e/**`
- `desktop/src-tauri/tests/**`
- `scripts/usability/**`
- `docs/plans/slices/REL-S3_result.md`

**严禁修改**：业务生产源码（若发现 P0 缺陷须在报告中精准登记并回派修复，不悄悄改测试绕过）；严禁执行 git 写命令。

## 核心交付要求
1. **断连只读保活与水位 Resync（`UI-08`）**：
   - 在 Playwright 与 Rust 集成测试中真实启动 `kiana-host --protocol http`，编辑并制造未保存缓冲与 Diff 批注后 `SIGKILL` 强杀 `kiana-host`；
   - 断言 Desktop 不崩溃不白屏、未保存草稿与批注 100% 保留、顶部切入温和只读恢复条；重启 `kiana-host` 后自动按 `last_seq` 补齐事件并恢复可写态。
2. **Playwright 5 条真实二进制金链路 E2E + 视觉截图回归**：
   - 链路 1：首屏选目录直聊 + 零退出配置引导（`UI-01`）；
   - 链路 2：透明驾驶舱（Mission Pulse + `ExecCell` 折叠 + 思路/决策卡 + 行内纠偏）（`UI-02/03`）；
   - 链路 3：Monaco + 共享 `kiana-lsp` 跳转/诊断/Problems + `Shift×2` Search Everywhere + ETag 并发保存冲突保护（`UI-04/05`）；
   - 链路 4：Diff 真实 Hunk 留拒 + Undo + 四层验收（验证 `Submitted ≠ Accepted`）+ Context X-Ray（`UI-05/07`）；
   - 链路 5：动态模型发现/Preflight + Agent Fleet 树监控 + Live Workflow DAG 热插节点 + `RoleCharter` 越权拦截（`MAW-01..12`）。
3. **大仓性能压测与安全红队**：
   - 在临时合成大仓（10,000+ 文件 / 500 轮长事件流回放）上实测文件树、搜索、事件水位补洞与冷启耗时/内存占用，如实给出 P50/P95 数据；
   - 红队用例验证：跨站 Origin 拒绝、路径穿越 `../../etc/passwd` 返回 `403 E_PATH_OUTSIDE_WORKSPACE`、假密钥 Commit 返回 `422 E_SECRET_DETECTED`、越权 `RoleCharter` 100% 拒绝、恶意 CSP 注入拦截。
4. **首批 5 任务 Dogfooding 脚本与实测清单（`scripts/usability/`）**：
   - 输出可复现的 5 任务 Dogfooding 检查脚本与实机验收矩阵报告（覆盖 `UI-01..12`、`MAW-01..12`）。

## 验收命令与证据输出
1. `(cd desktop/ui && npm run build && npm test)` 及 Playwright E2E 退出 0；
2. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo test --manifest-path desktop/src-tauri/Cargo.toml` 退出 0；
3. `python3 scripts/check_desktop_isolation.py && python3 scripts/check_i18n_catalog.py && python3 scripts/check_architecture.py` 退出 0；
4. 完整实测数据、截图清单与门禁总表写入 `docs/plans/slices/REL-S3_result.md`。
