# Kiana 版本发布切分与专业工程治理规范（v1.0 / v1.1 / v2.0）

> **编制日期**：2026-12-04（2026-12-06 增量修订：同步 `AF-S4` 主会话 7 层 Prompt/输出语言/摘要工艺快赢与 v1.1 原生增量折叠引擎及 `billion-context` 许可边界）  
> **定位**：面向正式发货的**版本边界切分、研发流程治理、CI/QA 升级、安全合规与发布放行（Go/No-Go）规范**。  
> **配套文档**：[项目总计划与进度总账](../plans/PROJECT-MASTER-PLAN.md) · [v1.0 施工切片总表](../plans/plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md) · [UI/UX 与全功能 IDE/TUI 规格](../specs/KIANA_UIUX_IDE_TUI_SPEC.md) · [动态模型、集群工作流与提示词规格](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) · [发布操作手册](release-process.md) · [安全模型](../../SECURITY.md)。

---

## 目录

1. [为什么必须切版本：三大对外发布里程碑（v1.0 / v1.1 / v2.0）](#1-为什么必须切版本三大对外发布里程碑v10--v11--v20)
2. [源码管理、分支保护与多仓协同版本策略](#2-源码管理分支保护与多仓协同版本策略)
3. [设计工程与 Dogfooding 闭环（防止 UI 再次烂尾）](#3-设计工程与-dogfooding-闭环防止-ui-再次烂尾)
4. [CI 与 QA 质量保障体系升级清单](#4-ci-与-qa-质量保障体系升级清单)
5. [供应链安全、代码签名、CSP 与许可合规](#5-供应链安全代码签名csp-与许可合规)
6. [上线运维、诊断排障与对外发布配套](#6-上线运维诊断排障与对外发布配套)
7. [Go / No-Go 发版放行总检查表](#7-go--no-go-发版放行总检查表)

---

<a id="1-为什么必须切版本三大对外发布里程碑v10--v11--v20"></a>
## 1. 为什么必须切版本：三大对外发布里程碑（v1.0 / v1.1 / v2.0）

当前总计划同时覆盖单机编码底座、Work/PM-v2 编排、JetBrains 级全功能 Desktop IDE、重构 TUI、双向 ACP、SSH/Docker 远端、多语言 SDK、云主 PM、计费、EasyTier P2P、移动 PWA/IM 与 Kiana Hub。若全线齐头并进、等待所有模块齐全才发布，极易陷入“每条线 70%、合起来没有一个版本能给用户日常当主力用”的工程泥潭。

按专业软件公司节奏，正式切分为 **3 个可独立发货、可独立闭环验证的大版本**：

| 版本 | 核心定位 | 包含队列 | 明确不阻塞本版的延期项 | 交付产物 |
|---|---|---|---|---|
| **v1.0**<br>（单机主力版） | **开发者每天愿意拿来当主力用的 Agent 原生 IDE + 同构透明 TUI** | `R0` + `R1` + **`M0`**（动态模型+真 Ultra）+ `R2` + **`AF`**（Agent 动态集群/工作流 + Work 调用统一 + 7 层提示词/输出语言/摘要与缓存归因快赢 `AF-S1..S4`）+ **`U1` + `U2` + `U3`** + **`R4a`** + `U4`/`REL` | 双向 ACP、Desktop 可视化工作流拖拽画布、模型驱动分层增量折叠内核（`R3a-Fold`）、SSH/Docker 随包交付、三语言 SDK 公开发包、PTC 盘缓存、云主 PM、计费、P2P、移动 PWA/IM、Kiana Hub | 含 `kiana` / `kiana-rpc` / `kiana-host` 的平台归档 + Desktop 三平台安装包（`.dmg` / `.msi` / `.AppImage`·`.deb`）+ 签名清单 + `SHA256SUMS` + `CHANGELOG.md` |
| **v1.1**<br>（开放生态与远端版） | **打通 IDE/CI/远端服务器/企业自动化生态** | `R3a`（PTC 盘缓存、四层本地记忆、原生 WASM 插件、Hooks 2.0、MCP 现代原语 & Toolbox、扩展生态 + **`R3a-Fold` 原生 Rust 模型驱动分层增量折叠内核**，参考 `billion-context` 并经 `kiana-evals` 消融晋升）+ `R3b`（双向 ACP v1/v2、外部代理纳管）+ `R4b`（SSH/Docker 断线保活、`kiana-env` 独立打包发布、Rust/TS/Python SDK 公开发包、OTLP 观测） | 云主 PM、独立 `new-api` 计费、EasyTier P2P、移动 PWA/IM、Kiana Hub | v1.0 全套 + `kiana-env` + `@kiana/sdk`（npm）+ `kiana-sdk`（PyPI）+ `kiana-sdk`（crates.io）+ ACP 集成包 |
| **v2.0**<br>（云主 PM 与多端平台版） | **跨设备、离座监工、团队与插件生态完整体** | `R5a`（唯一常驻云主 PM 双模部署、独立 `new-api` 计费、四层记忆云同步）+ `R5b`（EasyTier 无 TUN P2P 侧车、4 大多设备边缘兜底、基于同套 OpenCode 响应式壳的 `../kiana-cloud/web` PWA、企微/飞书/钉钉 IM、Kiana Hub 六类资源与应用市场）+ `R6`（Grand Gate IV 全量终验 + 389 PM 复评 + PRD §12.3 三臂证伪报告） | D5 条件收益扩展与 D7 四个企业平台模块（仍按原条件门禁单列决策） | v1.1 全套 + Cloudflare Worker / Docker 自托管云包 + EasyTier 托管侧车 + 移动端 PWA + Kiana Hub |

v1.0.0 平台归档包含 `kiana`、`kiana-rpc` 和 `kiana-host`。SSH 守护进程 `kiana-env` 可从源码构建以预览 `kiana --remote`，独立发行包计划在 v1.1 提供。Cloud Mesh 可通过 `kiana connect` 和 `kiana sync` 预览。

四层记忆架构在 v1.0.0 启用 `User` 和 `Project` 两个持久层。`DeviceLocal`、`EphemeralMemory`、`MemorySyncEngine` 和 `wasm_host` 原生 `.wasm` 插件发现是面向 v1.1 的库预览 API。`kiana-ai` Rust 库的 `UpstreamGatewayPool` 支持四个模型适配器，其余六个在使用网关时立即报错。

仓库内的 Rust（`crates/kiana-sdk`）、TypeScript（`sdks/typescript`）和 Python（`sdks/python`）SDK 由 CI 使用真实 `kiana` 二进制进行端到端验证。v1.1 计划分别发布到 crates.io、npm 和 PyPI。

### 1.1 各版本不可妥协的核心放行线

- **v1.0 放行线**：`G0`（`SEC-01..03`, `DUR-01..03`）+ `G1`（`UX-01..03`, `CJK-01`）+ `G2`（`SDK-01`, `ORCH-01`, `CTX-01..03`）+ `WORK-01`/`VER-01` + `DESK-01` + **`UI-01..12`** + **`MAW-01..12`** + 三平台真机冒烟 + 三语言 SDK 真实二进制测试 + 代码签名/脱敏诊断包。
- **v1.1 放行线**：v1.0 全回归 + `PTC-01` + `ACP-01` + `REM-01` + `COMP-01` + 三语言 SDK 注册表发布包互通。
- **v2.0 放行线**：v1.1 全回归 + **Gate 26**（云/P2P/PWA/IM/Hub 实测场景表）+ **Grand Gate IV**（工作区 crate 复评均分 ≥ 8.2 且无 crate < 7.0 + §12.3 科学证伪报告）。

> **优先级铁律**：在 `v1.0` 达到可日常 Dogfooding 之前，**禁止为 `v1.1` / `v2.0` 抢占 `v1.0` 关键路径资源**；`../kiana-cloud` 已有成果保留封存，不回退也不提前阻塞主仓 v1.0。

---

<a id="2-源码管理分支保护与多仓协同版本策略"></a>
## 2. 源码管理、分支保护与多仓协同版本策略

### 2.1 清理 2,120 条未提交脏工作树的标准收口流程

当前仓库 `HEAD` 停在 2026-11-30（`f2831ea`），Phase I–IV 合计 2,120 条状态条目堆在未提交工作树中，无法做单切片 `git diff`、无法安全回滚、也无法产出可认证 CI 记录。收口步骤固定如下：

1. **R0 盘点**：核对 3 个在途脏 crate（`W20-S15` `kiana-durable`、`W20-S16a` `kiana-core`、`W23-S3` `kiana-mcp` 及其 10 处 ratchet 违规）与其他 24 项缺结果任务。
2. **R1a 恢复编译**：解 `W24-S1` `ResultObject` 引起的宿主 `E0063` 编译断裂，验证全目标可编译与核心守卫状态。
3. **经用户显式授权切基线**：将 Phase I–III + 已核对 Phase IV 产物按逻辑分组（或单一清晰里程碑 commit）固化到集成分支并打内部快照 tag（同时记录 `../kiana-cloud` 对应 commit SHA）。
4. **切点之后实行严格 PR 纪律**：
   - `main` 开启分支保护：**禁止直接 push**、必须通过 `gate-check` 全绿、至少 1 份独立审阅（人审或独立代理审查记录）；
   - 每个切片（`W*` / `U*`）在独立短生命周期分支开发，提交原子清晰，合并后即清理；
   - 任何 PR 破坏 `main` 编译或核心测试，15 分钟内优先 `git revert`，不在红灯主干上叠补丁。

### 2.2 语义化版本、发版通道与多组件兼容矩阵

- **SemVer 规则**：遵循 `MAJOR.MINOR.PATCH[-prerelease]`（`v1.0.0-alpha.N` → `v1.0.0-beta.N` → `v1.0.0-rc.N` → `v1.0.0`），与根 `Cargo.toml`、`desktop/src-tauri/tauri.conf.json`、`desktop/ui/package.json` 版本同步。
- **三发版通道**：
  - `Nightly`（每日自动构建，供内部 Dogfooding，不承诺数据向后兼容免迁移）；
  - `Beta`（每周/每里程碑切一次，供种子用户实测，开启真实升级与回滚演练）；
  - `Stable`（通过全套 Go/No-Go 门禁后正式签名发布，支持 10 秒安全回退至上一 Stable）。
- **多工件兼容矩阵（每次发版在 `CHANGELOG.md` 与 `manifest.json` 显式声明）**：
  - `kiana` / `kiana-host` ↔ `desktop`：绑定 `protocol_schema = 3` 与 IDE Daemon API `v1`，握手不兼容时明确提示升级哪一端，绝不静默降级或误报 `TokenInvalid`；
  - `kiana` ↔ `sdks/{rust,ts,python}`：绑定 `kiana-headless-protocol` 版本 `1.x`；
  - `kiana` ↔ `../kiana-cloud`：双仓发布单同时记录双方 Git SHA、WASM 内核协议版本与四层记忆同步 Schema 版本。
- **`CHANGELOG.md`**：在仓库根新建并维护（遵循 Keep a Changelog，中英双语或清晰用户可读中文），按 [发布操作手册 §7](release-process.md#7-自更新闭环) 随所有平台归档打包。

---

<a id="3-设计工程与-dogfooding-闭环防止-ui-再次烂尾"></a>
## 3. 设计工程与 Dogfooding 闭环（防止 UI 再次烂尾）

仅有文字规格不足以保证最终视觉和手感达到 JetBrains / OpenCode 水准，UI 轨道（`U1–U4`）强制引入三道设计工程护栏：

1. **Design Token 单一真源 + Component Lab 隔离验收**：
   - `kiana-islands-dark.json` / `kiana-islands-light.json` 作为桌面与终端共同的语义色阶真源，组件内禁止散落硬编码色值。
   - 沿用 OpenCode `packages/ui` 的 `.lab.tsx` 隔离画布模式，在组装主界面之前，必须为 7 个核心高复杂组件（**Mission Pulse Bar、Plan/DAG 抽屉、ExecCell、思路/决策卡、内联审批卡、Multi-file Diff 审查台、Context X-Ray**）建立隔离状态矩阵，逐一验证 **6 种状态**：`Dark` / `Light` / `长中文与 CJK 混排` / `60 列或 960px 窄屏` / `加载与空态` / `报错与断连态`。
2. **视觉截图与终端渲染自动回归**：
   - Desktop：使用 Playwright 对欢迎页、双焦点 IDE、Multi-file Diff、审批弹窗、Context X-Ray、断连只读态建立基线截图回归，防止无意改崩布局或对比度。
   - TUI：保持 `COLORTERM=truecolor` 下的真实 PTY 渲染快照回归（覆盖 60 列、120 列、NO_COLOR、CJK 宽字符与审批卡片）。
3. **强制内部 Dogfooding 制度**：
   - 从 `U1` 跑通“选目录 → 直接对话 → 看 Diff”起，即把 Kiana Desktop / TUI 纳入本仓库日常自举开发工具；
   - 将已有 `scripts/usability/` 制度化为每两周一次的 **5 任务可用性脚本实测**（冷启、定位改 Bug、多步 Work 审阅与纠偏、处理审批与测试失败、大 Diff 留拒），暴露出的卡顿、误解和视觉缺陷直接定级为 `v1.0` P0/P1 缺陷清零。

---

<a id="4-ci-与-qa-质量保障体系升级清单"></a>
## 4. CI 与 QA 质量保障体系升级清单

### 4.1 CI 与发布流水线

质量门禁见 [gate-check.yml](../../.github/workflows/gate-check.yml) 和 [release.yml](../../.github/workflows/release.yml)。

| 任务 | 验证内容 | 触发 |
|---|---|---|
| `gate-contract` | Python 守卫测试、架构、CPO、WASM、桌面隔离、i18n、Work 合同与 shell 审批边界 | PR / push |
| `verify` | 工作区格式、库和二进制 Clippy、全目标编译和测试、真实二进制冒烟和认证 G0 记录。TUI 快照显式使用 `COLORTERM=truecolor` | PR / push |
| `desktop`、`sdk-real-binary` | Desktop UI 构建、测试和品牌扫描，生成类型漂移检查，Tauri 壳测试，以及 Rust、TypeScript、Python SDK 真实二进制端到端测试 | PR / push |
| `supply-chain-audit` | `cargo-audit`、`cargo-deny` 的漏洞、许可证和依赖来源规则，以及 Desktop 和 TypeScript SDK 的 npm 审计 | PR / push |
| `gates`、`build`、`verify` | 构建前门禁，发布时绑定 tag 提交的 G0 认证，打包并验证三个 CLI 及 Desktop 安装器、签名元数据与四份 SBOM。Stable 前使用真实 GitHub Actions 完成预演 | Release |

### 4.2 四层公司级 QA 验证矩阵

| QA 层级 | 触发时机 | 必须验证的真实内容 |
|---|---|---|
| **L1 静态与单元门** | 每次 PR | 架构 5/5、WASM 7/7、CPO 红线、桌面隔离、i18n、全仓 fmt/clippy、`cargo-deny`/audit、单 crate/前端/SDK 单测 |
| **L2 真实二进制金链路 E2E** | 每次 PR 合并主干 / Nightly | 启动真实 `kiana` 与 `kiana-host`，由 Playwright + CLI 驱动跑通 5 条核心旅程：① 零摩擦首跑向导 → ② 开目录编码 + `kiana-lsp` 真实跳转/诊断 → ③ 多步 Work + 透明脉搏/思路卡/行内纠偏 + 审批 CAS → ④ `@pierre/diffs` 真实留拒与 Undo + 独立验收反例 → ⑤ 强杀 `kiana-host` 只读保活与水位 Resync |
| **L3 三平台真机矩阵** | 每周 Beta / 每次 Release | **macOS arm64 + x64**（Apple Terminal、Seatbelt、DMG 安装/公证）、**Windows x64**（PowerShell/ConPTY、文件锁/杀软场景、MSI 安装/卸载）、**Linux x64**（Ubuntu/Wayland/tmux+SSH/Docker root/bwrap/Landlock） |
| **L4 性能压测与安全红队** | 每里程碑 / Release 前 | ① **性能预算**：10 万文件仓库文件树/搜索响应 < 300ms、500 轮长会话流式渲染 ≥ 55fps、闲置 10 分钟 CPU < 1% 且无内存泄漏、`--help` < 15ms（目标 P95 < 10ms）、TUI 首屏 < 100ms；② **混沌与红队**：恶意 `.kiana/hooks.json`、Prompt Injection 读 `~/.ssh`、跨站 Origin/CSRF、断网抖动、429 限流、畸形 JSON/超大输出 |

---

<a id="5-供应链安全代码签名csp-与许可合规"></a>
## 5. 供应链安全、代码签名、CSP 与许可合规

1. **三平台代码签名与公证（v1.0 Stable 硬前置）**：
   - **macOS**：Apple Developer ID Application 签名 + `notarytool` 公证 + `stapler` 装订（覆盖 CLI 二进制与 `.app`/`.dmg`）；
   - **Windows**：Authenticode 代码签名覆盖 `kiana.exe`、`kiana-rpc.exe`、`kiana-host.exe` 与 `.msi` 安装器；
   - **自更新验签**：发布清单附 Ed25519 签名与 `SHA256SUMS`，任何验签或哈希失败严格 fail-closed 拒绝安装。
2. **Tauri CSP 与本地 Daemon 安全评审（U1 必审）**：
   - 当前 [tauri.conf.json](../../desktop/src-tauri/tauri.conf.json) 的 CSP 为 `connect-src ipc: http://ipc.localhost https://ipc.localhost`。切换为直连本地 `kiana-host` HTTP+WS 时：
     - `kiana-host` **严格仅绑定 `127.0.0.1:<随机空闲端口>`**，禁用通配地址；
     - Tauri 启动 sidecar 时生成每会话随机高熵 Token，仅注入受控 WebView 上下文，并校验 `Origin` + `Authorization`/单次 `/events/ticket`；
     - CSP 仅增量放行本地回环 `http://127.0.0.1:* ws://127.0.0.1:*`，继续禁止任意外网 `connect-src`、`eval` 与内联不受控脚本；
     - 所有 IDE 端点（`workspace.*` / `lsp.*` / `git.*` / `terminal.*`）强制规范化路径、禁止越出已授权 Space 根目录与 `.git/hooks` 篡改。
3. **SBOM、依赖与许可合规**：
   - 每次 Release 附带 CycloneDX JSON SBOM，覆盖根工作区与 Desktop Rust 锁文件、Desktop UI 与 TypeScript SDK 的 npm 锁文件；
   - 仓库根 [NOTICE](../../NOTICE) 在 `U1` 搬运启动时同步补齐 **OpenCode（MIT）**、**Monaco Editor（MIT）**、`@pierre/diffs`、`ghostty-web` 与 **Codex TUI（Apache-2.0，如移植）** 归属声明；v1.1 若直接移植/复用 **`billion-context` / `acp-kernel`（MIT + 附加产品出处标注条款）**代码，须在 `NOTICE` 及用户可见的首页/文档/关于页显著标明出处与 GitHub 链接（独立 Rust 借鉴实现亦在 `NOTICE` 规范致谢）；
   - 自动化校验确认 `desktop/ui/` 与发布二进制 **0 处 OpenCode 品牌/遥测/外链残留**，且 `reference_project/` 绝不打入任何发布压缩包或源码发行包。
4. **隐私与安全披露**：
   - 明确发布版隐私声明：本地模式默认零遥测、零代码上传；云端模式明确数据边界与删除权；
   - 在 [SECURITY.md](../../SECURITY.md) 补齐正式漏洞上报邮箱/GitHub Private Vulnerability Reporting 入口与响应 SLA。

---

<a id="6-上线运维诊断排障与对外发布配套"></a>
## 6. 上线运维、诊断排障与对外发布配套

1. **一键脱敏诊断包（v1.0 必带）**：
   - CLI 提供 `kiana doctor --bundle <path.zip>`，Desktop 菜单提供「导出诊断包」；
   - 自动打包：版本号/Git SHA、OS/终端/显卡环境、LSP 与沙箱探测状态、脱敏后的有效配置层溯源、近 200 条脱敏事件与崩溃栈；**内置强制脱敏扫描（拦截 Key/Token/`ksh:`/代理账密/绝对隐私路径）**，用户导出前可预览内容清单。
2. **稳定错误码与自救链接**：
   - 所有面向用户的高频报错统一三段式（发生了什么 / 为什么 / 怎么修），附稳定错误码（如 `E_LSP_NOT_FOUND`、`E_HOST_DISCONNECTED`、`E_SANDBOX_DENIED`）并映射到 [故障排查指南](../guide/troubleshooting.md)。
3. **安装、升级与干净卸载闭环**：
   - v1.0 覆盖：`install.sh`（macOS/Linux）、`install.ps1`（Windows）、GitHub Releases（`.dmg` / `.msi` / `.AppImage` / `.deb` / `.tar.gz` / `.zip`），后续补 Homebrew Tap 与 Winget 清单；
   - 自动化验证：全新环境安装 → 首次运行 → 升级到新版本 → 故障回滚至旧版本 → 彻底卸载（提供保留/清理 `~/.kiana` 明确选项）。
4. **公开协作与内外文档分流**：
   - 仓库根补齐：`CHANGELOG.md`、`CONTRIBUTING.md`、`.github/CODEOWNERS`、`.github/ISSUE_TEMPLATE/`（Bug 模板强制引导附 `doctor --bundle`）、`.github/pull_request_template.md`；
   - 清晰区分**外部用户文档**（`README.md` + `docs/guide/`）与**内部研发档案**（`docs/plans/`、`reports/`），面向外部发版站点仅构建用户文档与 API/SDK 参考。

---

<a id="7-go--no-go-发版放行总检查表"></a>
## 7. Go / No-Go 发版放行总检查表

发版评审会逐项核对下表；对应版本列标 **必过** 的任一项未 PASS，一律 **No-Go**，禁止带病发版或口头豁免：

| 检查项 | 归属 | v1.0 | v1.1 | v2.0 | 证据要求 |
|---|---|:---:|:---:|:---:|---|
| 干净 Git 基线、主干受保护、无未核对脏改动 | SCM | **必过** | **必过** | **必过** | Tag SHA + 完整 `CHANGELOG.md` |
| `gate-check` 全绿（含工作区 Clippy、架构 5/5、WASM 7/7、CPO strict、桌面隔离、i18n） | CI | **必过** | **必过** | **必过** | 与发布 tag 提交匹配的 GitHub Actions 认证 G0 记录 |
| `cargo-audit` / `cargo-deny` / `npm audit` 零高危漏洞、零违规许可证 | 安全 | **必过** | **必过** | **必过** | CI 报告 + SBOM 工件 |
| `NOTICE` 归属齐全、0 上游品牌/遥测残留、`reference_project/` 零混入 | 合规 | **必过** | **必过** | **必过** | 自动扫描日志 + 工件检查报告 |
| G0（安全/耐久）+ G1（冷启/审批/CJK）+ G2（Work/Context）真实二进制 PASS | 产品 | **必过** | **必过** | **必过** | 对应 Gate Evidence 包 |
| `WORK-01` / `VER-01` / `DESK-01` + **`UI-01..12`** + **`MAW-01..12`**（全功能 IDE + 透明驾驶舱 + 动态模型/真 Ultra + Agent 集群工作流 + TUI）PASS | 产品 | **必过** | **必过** | **必过** | 真机截图/录屏 + 线缆抓包 + E2E 日志 |
| 内部 Dogfooding 连续 ≥ 1 周零 P0 阻塞、5 任务可用性脚本通过 | UX | **必过** | **必过** | **必过** | `scripts/usability/` 报告 |
| 大仓性能压测（10 万文件 / 500 轮长会话 / 冷启 / 内存）达标 | QA | **必过** | **必过** | **必过** | 基准对比报告 |
| macOS 签名+公证、Windows 签名、Ed25519 自更新验签与回滚实测 | 发布 | **必过** | **必过** | **必过** | 真机安装/升级/回滚录证 |
| 一键脱敏诊断包（`doctor --bundle` & Desktop 导出）验证无秘钥泄漏 | 运维 | **必过** | **必过** | **必过** | 脱敏校验测试报告 |
| 仓库内三语言 SDK 真实二进制互通 | SDK | **必过** | **必过** | **必过** | `sdk-real-binary` CI 报告 |
| `PTC-01`、`ACP-01`、`REM-01`、`COMP-01` 与三语言 SDK 注册表发布包互通 | 生态 | 延后 | **必过** | **必过** | 发布包 E2E 与真机报告 |
| Gate 26（云主 PM / 计费 / EasyTier P2P / PWA / IM / Hub）与 Grand Gate IV + 389 复评 ≥ 8.2 + §12.3 证伪报告 | 平台 | 延后 | 延后 | **必过** | 双仓版本绑定证据包 |
