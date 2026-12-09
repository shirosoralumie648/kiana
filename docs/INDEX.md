# Kiana 文档总索引

## 快速上手

- 想在终端完成第一次认证并开始会话，读[快速开始](guide/getting-started.md)。
- 想了解 Kiana 的工作方式、仓库布局和开发阅读路线，读[从这里开始](START_HERE.md)。
- 云端服务、移动端 PWA、多设备 Mesh 与应用市场已拆分为独立同级项目 `../kiana-cloud`（见 `../kiana-cloud/README.md` 与 `../kiana-cloud/docs/ARCHITECTURE_AND_PRD.md`）。
- 想构建并启动桌面客户端，读[桌面构建与发布](implementation/kiana-desktop/BUILD.md)。桌面项目位于 `desktop/`，项目说明位于 [Kiana Desktop](implementation/kiana-desktop/README.md)。

## 使用指南

- 浏览安装、配置、运行和排障的完整主题导航，见[用户指南目录](guide/README.md)。
- 查询命令、设置或模型配置，见 [CLI 参考](guide/cli.md)、[设置](guide/settings.md)和[模型与 provider](guide/models-and-providers.md)。
- 在终端交互、恢复会话或自动化调用，见[交互模式](guide/interactive-mode.md)、[会话、分支与恢复](guide/sessions.md)和[无头模式](guide/headless.md)。
- 管理权限、审批和执行隔离，见[权限与审批](guide/permissions.md)、[沙箱与执行隔离](guide/sandbox.md)和[安全实践](guide/security.md)。
- 云端对话、上游网关、临时登录、记忆与配置同步、遥测和设备远控已迁至独立项目 `../kiana-cloud/docs/cloud-mobile-and-mesh.md`。本地离线设置见[遥测、离线与外部服务](guide/telemetry-and-offline.md)。
- 查找工具接入或诊断步骤，见 [MCP 服务器](guide/mcp.md)、[Skills 与扩展](guide/skills-and-extensions.md)和[故障排查](guide/troubleshooting.md)。

## 架构与协议规范

- 查看组件分层、依赖方向和运行时，见[架构导览](ARCHITECTURE_OVERVIEW.md)和[请求执行流程](EXECUTION_FLOW.md)。
- 查阅 [Kiana v1 实现文档目录](implementation/kiana-v1/)，从[架构决策](implementation/kiana-v1/ARCHITECTURE-ADR.md)、[V1.1 规范增量](implementation/kiana-v1/SPEC-V1.1-DELTA.md)和 [Work 领域模型](implementation/kiana-v1/WORK-DOMAIN-MODEL.md)入手。
- 实现控制面客户端时，读[控制面协议 v3](protocol.md)并查询[协议 manifest](../protocol/manifest.json)。桌面客户端的宿主交互和事件模型见[桌面协议消费规范](implementation/kiana-desktop/PROTOCOL-WP22.md)。
- 核对信任边界、审批和验收语义，见[威胁模型](implementation/kiana-v1/THREAT-MODEL.md)和[审批与验证](implementation/kiana-v1/APPROVAL-AND-VERIFICATION.md)。

## 演进计划与评测

- 查全历史、当前证据与今后执行顺序，先读[项目总计划与进度总账](plans/PROJECT-MASTER-PLAN.md)，配套[完整切片证据台账](plans/PROJECT-EXECUTION-LEDGER.md)与[731项审计需求台账](plans/PROJECT-REQUIREMENTS-LEDGER.md)。
- 当前产品目标见 [Master PRD v2.2](specs/KIANA_MASTER_PRD_v2.md)、[UI/UX、全功能 IDE 与 TUI 同构规格](specs/KIANA_UIUX_IDE_TUI_SPEC.md) 与 [动态模型、真 Ultra、Agent 集群工作流与分层提示词规格](specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md)，对外版本切分与发布治理见 [v1.0/v1.1/v2.0 发布路线与工程治理](release/RELEASE_ROADMAP_AND_GOVERNANCE.md)，施工切片见 [v1.0 全量施工切片总表](plans/plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md) 与 [Phase IV / Wave 20–27](plans/plan/2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md)。
- 查历史阶段成果，见 [Phase I–II / Wave 1–13 总账](plans/plan/2026-12-02-EXECUTION-PLAN.md)和[Phase III / Wave 14–19 整改总账](plans/plan/2026-12-02-AUDIT-REMEDIATION-PLAN.md)；[旧路线图](plans/ROADMAP.md)保留2026-11-28快照，不代表当前进度。设计与规格索引见[计划目录](plans/README.md)。
- 核对历史产品基线、验证要求和当时结果，见[基线评测](implementation/kiana-v1/BASELINE-EVALUATION.md)、[验收门契约](implementation/kiana-v1/GATE-CONTRACT.md)和[历史验收门状态](implementation/kiana-v1/GATE-STATUS.md)。旧记录不能直接充抵当前PRD的G0–G5认证。
- 阅读仓库级编程、Work 多任务切换和大型工程的比较方法与运行记录，见 [Kiana、Codex CLI 与 Claude Code 三方评测](plans/plan/KIANA-CODEX-CLAUDE-CODE-EVAL.md)。
