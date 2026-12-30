# 开发原则与协作流程

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 改动分工、代码所有权、兼容性判断、页面更新与交付说明 |
| 负责维护者 | 仓库维护者；各模块维护者维护其代码与对应 Wiki 页面 |
| 最后核对 | 2026-12-27 |
| 权威性 | 规定工程协作方式；具体产品行为以对应实现、协议和兼容定义为准 |

## 改动应围绕一个端到端责任

Kiana 按领域 crate 分层。功能改动要从用户入口追到数据和执行后端，再回到可观察结果。跨层改动由提出代码变更的集成负责人说明边界，模块维护者分别核对各自代码。

完整的改动说明应能回答以下问题。

1. 用户从哪个命令、API、协议或设置进入。
2. 哪个模块拥有状态和决策权。
3. 数据如何通过会话、事件、RPC、存储或模型请求传递。
4. 权限拒绝、取消、超时、重试、重启和部分失败如何收敛。
5. 用户、运行维护者或调用方如何观察成功与失败。
6. 哪些协议、配置、文件格式或现有数据需要兼容。

不要在两个 crate 并行维护同一业务状态机。跨层只通过稳定类型和窄接口连线。

## 仓库改动前的检查

- 阅读根 `Cargo.toml` 与目标 crate 的 manifest，确认真实依赖边。
- 阅读 Wiki 对应页和实现入口。文档是导航和契约说明，遇到实现与文字不一致时先确认哪个仍然有效，再同步修正。
- 执行 `git status --short --branch` 并保留已有改动。不要对整个工作树做重置、清理或格式化。
- 确认工作目录、目标、feature、平台和构建目录。大型编译优先使用 `/data/cargo-target`，避免占满根文件系统。

## 依赖更新

`.github/dependabot.yml` 配置 Dependabot 每周检查依赖版本并开普通升级 PR。GitHub 从默认分支 `master` 读取这份配置，所以要先让 `master` 包含它。

### 覆盖范围

- 3 个独立的 Cargo 工作区：根目录 `/`、`/cloud`、`/ide/native`。
- 5 个前端包：`/cloud`、`/desktop`、`/ide`、`/ide/extension`、`/sdks/typescript`。`desktop` 和 `ide/extension` 目前没有依赖，保留条目，等以后加入依赖时自动生效。
- `.github/workflows/` 里固定到 40 位提交号的 GitHub Actions（`github-actions`，目录 `/`）。
- `third_party/codex` 跟着上游走，不由 Dependabot 升级（R06）。Cargo 条目用 `exclude-paths` 排除 `third_party/codex/**`，也不为它单开更新条目。

### 谁看、多久看一次

工程效率与发布负责人（[工程开发与运维](10-engineering-operations.md#职责分区) 中负责 `scripts/`、`.github/workflows/`、`sdks/` 的角色）牵头处理升级 PR，每周至少查看一次；安全更新通知收到后尽快查看，建议当天处理。各目录的负责人评审自己范围的升级：根 Cargo、`cloud/`、`ide/`、`desktop/`、`sdks/typescript/` 分别由对应模块维护者确认。实际审查人以 `.github/CODEOWNERS` 和仓库权限为准。

### 普通更新

- 每个生态每周检查一次；新版本发布满 7 天后才会进入升级 PR（`cooldown.default-days: 7`），避开刚发布就被发现问题或撤下的版本。
- 每个生态用一个 `groups` 分组（`patterns: ["*"]`），把同类升级合成一个 PR。PR 提到 `dev`，不直接提到 `master`。
- 每个生态最多同时开 2 个普通升级 PR（`open-pull-requests-limit: 2`），三类合计最多 6 个；达到上限后先合并或关闭已有 PR，再等下一次检查。
- 不自动合并。升级 PR 和普通 PR 一样走评审和检查；改存盘、协议或 JSON 格式的依赖（如 `serde`、`serde_json`、`indexmap`）单独评审兼容性、迁移和测试，按规则 R02、R19、R28 处理，不与普通升级混在一起。

### 安全更新

安全更新不在 `dependabot.yml` 里配置。仓库管理员要在 GitHub 的 Settings → Code security and analysis 开启 Dependency graph、Dependabot alerts 和 Dependabot security updates。

- 安全更新不等 7 天，也不受 `schedule`、`cooldown`、`open-pull-requests-limit` 和 `target-branch` 限制。
- 安全更新 PR 只开向默认分支 `master`，同时最多 10 个（GitHub 固定上限）。**不要直接合进 `master`**（R17：`master` 只前进到 `dev` 上检查全绿的提交）。
- 处理流程：从 `dev` 或 `next` 切出分支，用 `cherry-pick` 或手工搬运 Dependabot 的改动，按正常流程提 PR 到 `next`；紧急安全修复按[发布流程](13-release-and-compatibility.md)处理。检查全绿后随 `dev` 进入 `master`，再关闭原来指向 `master` 的 Dependabot PR。涉及 `third_party/codex` 的更新仍按 R06 跟随上游，不在这里搬运。

### Dependabot PR 的检查

Dependabot 的 PR 由 `dependabot[bot]` 触发，GitHub 按来自 fork 处理，拿不到仓库 secrets。现有 PR 检查不依赖密钥：

- `gate-check.yml`、`cloud.yml`、`ide.yml` 的 `pull_request` 触发接受 `dev`（`branches-ignore: [next]`），文件里没有 `secrets.` 引用；Dependabot 的版本更新 PR 提到 `dev` 后会正常跑检查。`gate-check.yml` 的 `gate-contract` 会运行 `scripts/test_check_dependabot.py`；`gate-red` 只在 push 到 `dev` 时运行。
- `cloud-preview.yml` 的 `guard` 不需要密钥，已经排除 `dependabot[bot]`；`deploy` 也排除了 `dependabot[bot]`，对 Dependabot PR 显示跳过而不是失败，只有 `deploy` 使用 `KIANA_PREVIEW_TOKEN`。说明见 [Cloud 发布与运维](maintainer/cloud-operations.md#预览环境)。
- 不要把需要 secrets 的任务放进普通 PR 检查，也不要为 Dependabot 在 `gate-check.yml` 里加跳过条件。

### 已知限制

- `dtolnay/rust-toolchain` 的注释是 `# stable`，`cloud-preview.yml` 里两处 action 固定到提交号但没有 `# vX` 版本注释；Dependabot 对这类固定提交号的更新和注释维护可能不完整，仍需每周人工核对。
- `scripts/test_release.py` 继续检查主要工作流的外部 action 是否固定到 40 位提交号。

## 验证与证据

根据实际改动选择验证范围。基础命令见[验证矩阵](12-validation.md)。记录所用命令、返回值、提交/工作树状态、平台、关键配置，以及真实服务还是模拟服务。静态检查、单元测试、模拟协议验收和真实模型请求提供不同的证据，不能互相代替。

失败的运行也要说明失败阶段、错误文本和是否验证过恢复路径。取消、审批拒绝、预算耗尽、网络超时和持久化错误属于不同结果。

## 协议和持久化演进

修改 public JSON、`stream-json`、ACP、MCP、app-server 桥接或持久化记录时，先识别生产者、消费者和兼容版本。若变更影响旧数据，新增迁移路径并记录失败策略。恢复不能把状态推断为成功，也不能无提示地重复有副作用的工作。

公开接口变更需检查 `crates/kiana-protocol`、`protocol/`、`schemas/` 和对应 SDK。持久化改动需检查读取、写入、旧版本载入、部分写失败和并发更新。

## 文档分工

此 Wiki 是维护型开发文档的单一入口。不要新建散落的架构说明、实现手册或长期 TODO 文档。若一页确实需要拆分，由现有页面维护者更新目录并定义范围、维护模块、事实级别和更新条件。

根 `README.md` 只作为项目介绍、快速上手和 Wiki 入口。代码注释解释局部不变量、边界条件与不直观的实现原因，避免复述整个模块或引用已经退役的阶段计划。

发行变更记录、安全披露入口、许可证和 GitHub 平台要求属于产品交付元数据。它们与工程 Wiki 职责不同，只有在发行、安装或安全处理实际依赖其固定位置时保留简短入口；详细工程知识放入本 Wiki。

Agent 配置、Agent 产出的审查报告与对话记录属于不同来源。`.kiana/agents`、`.kiana/skills` 和 `.kiana/workflows` 中被运行时加载的内容，应在对应用户页说明格式、加载路径和实际能力。隐藏目录中的聊天记录、scratch 文件和生成报告只用于追溯线索。Wiki 只记录用户确认的产品决定，以及经当前源码、协议和验证证据核对的实现事实。模型建议、旧审查结论和历史讨论不能直接写成当前功能状态。

迁移 Agent 生成材料时，删除个人路径、设备信息、私人对话链接和凭据。对话原文通常不进入仓库；保留的历史设计应标明日期、来源类型和时效，并链接到当前权威主题页。

## 代码评审的完成条件

- 变更所在线路从入口到结果闭合。
- 状态和授权由唯一责任模块拥有。
- 错误、拒绝和取消可观察且不越权。
- 新旧设置、协议和持久化格式有明确兼容策略。
- 对应验证真实覆盖本次边界，限制被如实披露。
- 被影响的 Wiki 页面与代码处于同一版本，旧断链和相反描述已经清理。
