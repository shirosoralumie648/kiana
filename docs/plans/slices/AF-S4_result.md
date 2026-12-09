# Slice `AF-S4` 汇总验收报告

> **完成日期**：2026-12-06  
> **任务书**：[AF-S4_task.md](AF-S4_task.md) · **子切片明细**：[AF-S4a（压缩/7 层提示词/主会话与缓存归因）](AF-S4a_result.md) · [AF-S4b-rpc-ui（Daemon 透传与 Desktop X-Ray i18n）](AF-S4b-rpc-ui_result.md) · [AF-S4b-tui（TUI Inspector 与 `/context inspect` i18n）](AF-S4b-tui_result.md)

## 核心交付汇总

1. **主会话 7 层 Prompt 正式切换与 `<output_language>` 全角色透传（`kiana-resources` + `kiana-session`）**
   - 静态系统提示词正文（`mode_contract`、`truth_and_cockpit`、`tools`、`rules`、内置角色模板）严格保持英文单一真源；
   - `language.rs` 补齐默认 `auto`（跟随用户输入语言并保留代码、路径、命令与协议状态字 `Submitted`/`Accepted`/`Passed`/`SpecTestConflict`/`GoalContract` 原样）及显式锁定语言（`zh`/`en`/`ja` 等）；`layered.rs` 将 `<output_language>` 固定在 `DYNAMIC_BOUNDARY` 之下 `4e` 槽位并输出分段 Token 估算；
   - 默认单 Agent 主会话切换至 `build_layered_system_prompt(PromptMode::AgentPrecision, ...)`（保留旧入口兼容），并将 `output_language` 透传至主会话、Work Master PM / Sub-PM 与 Fleet 子代理；
   - `af_s4_language_wire` 经真实回环 HTTP 捕获 20 次请求（主会话 / Master PM / Sub-PM / Fleet 各 5 轮切换 `auto`/`zh`/`en`/`ja`），证实各角色在 `DYNAMIC_BOUNDARY` 之上的静态前缀 SHA-256 **100% 稳定不变**。

2. **独立洁净室 Rust 实现 `billion-context` 摘要工艺快赢（`kiana-compaction`，保 7/7 严格 WASM）**
   - 结构化摘要模板与确定性回退统一标出历史任务快照（`TASK AS OF THIS BLOCK`），用户原话引用要求附带锚点否则转述（防旧指令复燃）；
   - 未完成用户诉求通过 `Open objectives` 跨代强制透传；
   - 丢弃大块输出保留功能内容摘要并保留 `artifact://` 与媒体句柄；
   - 落地源语言保持规则，专用中文压缩回归验证中文对话摘要保持中文而不被静默译为英文。

3. **Context X-Ray 展示层 i18n 与 4 类轻量 Cache Miss 归因（`kiana-session` + `kiana-rpc-print` + Desktop + TUI）**
   - 在会话投影层落地 `cache_ledger` 4 类归因：`normal_suffix_growth`（正常新增后缀）、`compaction_repay`（压缩重付）、`upstream_ttl_expired`（上游 TTL 过期）、`model_or_prefix_changed`（模型或前缀变更），记录请求次数、未命中输入 Token 数与最新归因；
   - Local Daemon 在请求前及轮次结束时（含 0% 命中轮次）实时在 `cockpit.context_xray` 透传 7 层元数据、`raw_prompt` 原文、`<output_language>` 估算与 `cache_ledger`；
   - Desktop `ContextXRayPanel.tsx`（895 对 `en`/`zh-CN` key 完全同步）与 TUI Inspector / `/context inspect` 完整实现 7 层标题/说明、缓存区域徽标与 4 类缓存归因的双语展示层 i18n，展开正文时忠实保真实际发往模型的英文原文。

## 最终全链路验收结果

| 验收项目 | 退出码 | 实测结果 |
| --- | ---: | --- |
| `kiana-compaction` + `kiana-resources` + `kiana-session` 全量 nextest & Clippy | `0` | **2,478 passed / 0 failed / 9 skipped**；20 次回环抓包静态前缀 SHA-256 稳定 |
| `kiana-rpc-print` 全量 nextest & Clippy | `0` | **346 passed / 0 failed / 26 skipped** |
| `kiana-interactive` 全量 nextest & Clippy | `0` | **1,208 passed / 0 failed / 0 skipped** |
| `kiana-host` 全量 nextest & Clippy + 终版 `kiana`/`kiana-host` 二进制重编 | `0` | 全部通过，新编二进制就绪 |
| `desktop/ui` 构建、单测与品牌扫描 | `0` | **172 / 172 PASS**（86 Node + 86 Vitest），0 上游品牌/遥测残留 |
| **全套真机二进制 Playwright E2E**（直连新编 `kiana-host`） | `0` | **23 / 23 PASS（1.7m，0 失败 0 跳过）** |
| **`desktop/src-tauri` 无头 + 真 Sidecar 套件** | `0` | **23 / 23 PASS（0 失败）** |
| `python3 scripts/check_architecture.py` | `0` | **5 / 5 PASS**（扫描 2,443 个 Rust 文件） |
| `python3 scripts/check_cpo_redlines.py --check --strict` | `0` | **0 / 0 违规**（全仓 2,443 个 Rust 文件） |
| `python3 scripts/check_wasm_portability.py --strict-all` | `0` | **7 / 7 PASS（0 blockers）** |
| `check_desktop_isolation.py` / `check_i18n_catalog.py` / `check_release_artifacts.py` | `0` | 全部通过（12/12 自测 + `desktop/ui/dist` 445 文件 0 残留） |
