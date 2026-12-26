# 发布、版本与兼容性

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 版本来源、发布门禁、发行工件、协议兼容和升级责任 |
| 负责维护者 | 发布负责人协调流程。CLI、Host、兼容客户端、VS Code 扩展、Kiana IDE、Cloud 和 SDK 维护者负责各自的交付物 |
| 最后核对 | 2026-12-23，核对模型目录、IDE 和 Cloud 工作流 |
| 权威性 | 当前发布行为以 `.github/workflows/release.yml`、门禁工作流、安装脚本和版本检查器为准；本页说明责任与兼容边界 |

## 本版交付范围

[下载 v0.1.0](https://github.com/shirosoralumie648/kiana/releases/tag/v0.1.0) · [安装与核验](user/getting-started.md#1-安装) · [变更记录](../../CHANGELOG.md)

这次发行包括四个平台的 CLI、跨平台 VS Code 扩展、两份安装脚本、许可文件、版本摘要和三份 CycloneDX SBOM。Rust、Python 与 TypeScript SDK 以标签中的源码为准。此流程不会向 crates.io、PyPI、npm 或 VS Code Marketplace 推送包。

| 系统与架构 | 文件 |
| --- | --- |
| Linux x86_64 | `kiana-v0.1.0-linux-x86_64.tar.gz` |
| macOS Apple 芯片 | `kiana-v0.1.0-macos-aarch64.tar.gz` |
| macOS Intel | `kiana-v0.1.0-macos-x86_64.tar.gz` |
| Windows x86_64 | `kiana-v0.1.0-windows-x86_64.zip` |
| VS Code | `kiana-vscode-0.1.0.vsix`，需要另装 CLI |

平台归档中的 `kiana` 自带 Agent 和 Work。另有 `kiana-rpc`、`kiana-host`、显式兼容模式使用的 `kiana-codex`、两套许可说明、固定的兼容客户端源码版本与本版更新摘要。原生桌面原型不在本次发行范围。

**v0.1.0 使用 GitHub 构建证明和 SHA256。** 本版没有长期 Ed25519 更新密钥、Apple Developer ID 公证或 Windows Authenticode 签名。私有镜像、源码构建或手动复制的程序有各自的信任来源。本次运行的提交、验证记录和已知限制见下节。

## 首版发布记录

Kiana 于北京时间 2026-12-19 09:24 [正式发布 v0.1.0](https://github.com/shirosoralumie648/kiana/releases/tag/v0.1.0)。标签指向[提交 `5adb8eb7eaa6`](https://github.com/shirosoralumie648/kiana/commit/5adb8eb7eaa6a0b56cedac4dda58d2186be53c38)。本次按 v0.1.0 流程核验 G0，[门禁依赖图](../../artifacts/gates/kiana-v1/gate-graph.json)中的 G1 至 G4 没有本次认证记录。各平台的运行库要求见[运行环境](user/getting-started.md#运行环境)。

| 阶段 | 核对结果 |
| --- | --- |
| [源码验证](https://github.com/shirosoralumie648/kiana/actions/runs/50382841534) | G0 记录与运行编号、提交和源码树一致。Rust 主测试组通过 16,396 项，另有 400 项跳过。产品端到端测试另跑 24 项，全部通过。各组有重合，不能合计 |
| [终端与 SDK](https://github.com/shirosoralumie648/kiana/actions/runs/50382841534/job/155439961500) | 292 项脚本测试全部通过。TypeScript SDK 通过 22 项、Python SDK 通过 18 项、Rust SDK 的真实程序测试通过 2 项。另在新项目验证了 TypeScript 安装包 |
| [候选构建](https://github.com/shirosoralumie648/kiana/actions/runs/50382841707) | 四个平台分别启动三个 Kiana 程序和兼容客户端。Linux 还验证了安装、卸载和用户文件保留 |
| [标签发布](https://github.com/shirosoralumie648/kiana/actions/runs/50424313984) | 复用同一提交通过验证的候选文件，为 15 个附件生成 GitHub 构建证明，核对草稿中的文件后公开 |
| 下载复核 | 从公开地址下载 15 个附件，逐一核对文件内容、GitHub 摘要和构建证明。Linux 安装后的程序通过 136 项终端、模型目录与工作台相关检查，三个 SDK 的 Wiki 示例都通过已安装的 CLI 访问了本机模拟服务。解包后的 VSIX 通过 9 项测试，未覆盖图形界面内的安装 |

[第一次发布](https://github.com/shirosoralumie648/kiana/actions/runs/50424313984/attempts/1)创建草稿后，紧接着的列表查询还没读到它，任务在上传前中止。确认只有一份与提交和版本说明相符的空草稿后，[重跑失败的发布任务](https://github.com/shirosoralumie648/kiana/actions/runs/50424313984/attempts/2)，沿用原草稿和已经生成构建证明的文件。标签、提交和附件内容均未更改。

在 Linux x86_64 上从 [Latest](https://github.com/shirosoralumie648/kiana/releases/latest) 下载默认安装脚本，在临时主目录完成安装、离线诊断和卸载。`kiana doctor --json --offline` 返回成功，11 项正常，另有 3 项提示，分别为未配置账号、沿用内置沙箱设置和离线停用遥测。未配置账号且未添加本地模型时，`kiana --list-models` 会提示 `No models available.`，可按[模型配置](user/models-and-providers.md)接入自己的渠道。GitHub 自动提供的 ZIP 和 tar.gz 源码包各含 12,642 个文件，内容与标签对应的 Git 对象一致，这两个源码包另计。

[依赖审计](https://github.com/shirosoralumie648/kiana/actions/runs/50382841534/job/155439961367)通过，`cargo audit` 仍报告 9 条停止维护警告和 1 条关于 `rand 0.7.3` 的警告。按四个发行目标分别检查 `kiana-coding-agent` 与 `kiana-host` 的依赖树，均未开启该版本的 `log` 功能。[RUSTSEC-2026-0097](https://rustsec.org/advisories/RUSTSEC-2026-0097.html) 列出了触发条件。此核对仅覆盖上述 Kiana 目标，不覆盖单独构建的兼容客户端。后续跟踪见[依赖维护](#依赖维护)。

[SHA256SUMS](https://github.com/shirosoralumie648/kiana/releases/download/v0.1.0/SHA256SUMS) 包含 13 项。清单自身的 SHA-256 为 `5c99e90b4961327b34547a277cb5ad7e198210c3bdf7063bb2221a6aafe5943e`。清单自身和 [manifest.json](https://github.com/shirosoralumie648/kiana/releases/download/v0.1.0/manifest.json) 也有构建证明。按[核对发布来源](user/getting-started.md#核对发布来源)操作时，在 `gh attestation verify` 上增加 `--source-digest 5adb8eb7eaa6a0b56cedac4dda58d2186be53c38` 和 `--deny-self-hosted-runners`，即可进一步限定源提交和托管运行环境。

### 复核首版 G0

首版的 G0 记录绑定了测试日志的摘要。该版工作流没有填入通过数、跳过数和耗时，所以 JSON 中的这些字段保留了默认值 0。上表数字取自[原始测试日志](https://github.com/shirosoralumie648/kiana/actions/runs/50382841534/job/155439961237)中工作区主测试组的结尾摘要，耗时 600.056 秒。

若要自行复核，在干净的 [v0.1.0 标签](https://github.com/shirosoralumie648/kiana/tree/v0.1.0)检出目录运行以下命令。需要登录 GitHub CLI 并有权下载尚在保留期内的 `verify-evidence`。使用新目录接收证据，避免混入别的记录。

```bash
gh run download 50382841534 -R shirosoralumie648/kiana -n verify-evidence -D target/evidence-v010
GITHUB_REPOSITORY=shirosoralumie648/kiana python3 -B scripts/release_ci.py evidence target/evidence-v010 50382841534
tail -n 1 target/evidence-v010/evidence/CI/nextest.log
```

[Agent 权限与模型面板](user/interactive-mode.md#界面组成)和[Work 单张派工与交付汇报](user/personal-desk-web.md#核对派工卡和跟进交付)已在开发分支实现。v0.1.0 的已发布安装包不包含这些功能。

开发分支在首版发布后增加了[主测试组统计复核](12-validation.md#gate-记录当前快照)和[草稿读取重试](#版本故障的排查顺序)。这些更改用于后续版本。复核首版时使用标签内的脚本，因为首版证据中没有 `nextest.xml`。

## Personal PM 本地数据兼容

项目组合按使用的功能保存。基础清单使用 v5，团队工单至少使用 v6，新增派工活动和汇报使用 v7。v0.1.0 不能打开 v7 文件。升级前备份，避免多个版本交替写入。旧登记不会自动获得目录提示，在原项目重新运行 `work link <别名>` 即可启用终端单张派工卡。网页授权方式不变。

[团队文件](16-work-teams.md)单独维护 v1 和 v2。首次排入 `staff` 请求时写入限定范围的 `planning`，团队文件升到 v2。打开技能列表、手动建组和只读查看本地交接不触发迁移。旧程序不能处理 v2 团队请求，删除最后一轮也不会自动降级。只创建团队或运行纯文字流程不需要升级项目组合。升级前要备份用户的 `personal-pm` 和会话目录，同时停用旧客户端写入。新程序可读取项目组合 v1 到 v7，第一次成功修改才会迁移旧数据。已移出旧清单的远端提议编号无法补回。回退需使用升级前的副本，新增章程和变更后的派工不能直接降版。原始 Work 账本仍由项目管理。参见[数据边界与版本表](08-data-and-memory.md)。

新版接单可以在项目会话中留下[本地答复记录](08-data-and-memory.md#work-数据)，该答复机制本身不改变项目组合版本。旧记录缺少答复时，`work result` 会拒绝读取。备份原项目会话时按含敏感数据的文件处理。网页启动选项 `--project-dir` 也会授权本次链接按需读取相应项目的已验收答复。

`work report <别名>` 与网页的“核对项目版本”会写入本机项目组合。`siteCheck` 是带时间的版本对照，不能替代已有的验收或用于自动放行。命令行的模型登录引导使用 `kiana auth login`。旧客户端依赖的 SDK 错误文本和 RPC 响应格式继续保留。

跨项目的 `--after` 接单要求能核对直接前置的确切 Git 版本。此前只依赖验收顺序的流程，应把缺席上游的路径作为本次命令的 `--source-dir`。旧回执缺少确切版本时，需要重新验收上游。目录不会写入项目组合。派工与批次的 JSON 输出新增 `sourceProjects` 别名列表，批次可能报告 `check_upstream`。用法见[跨项目复核](user/agent-and-work.md#让集成检查等待上游交付)。

网关模型发现缓存使用 `gateway:v2` 身份。旧缓存不会按相同地址直接复用。可在联网时按当前身份重新发现。安装包无需单独部署浏览器资源，个人工作台网页随 CLI 编译。该界面不增加公网监听、远端控制能力或通用主机协议路由。

## 版本一致性

以根 `Cargo.toml` 的 `workspace.package.version` 为程序版本。`release.py bump` 同步工作区、独立 IDE、IDE 内置扩展与原生桥、VS Code 扩展、Python 和 TypeScript SDK 的版本，并更新相应锁文件。`cloud/Cargo.lock` 中使用的 Kiana 库版本一起更新，Cloud Worker 自身使用独立的包版本。包版本和协议协商版本分别演进。

VS Code 与 Python、TypeScript SDK 的 README 会随包分发。更新 `desktop/README.md`、`sdks/python/README.md` 和 `sdks/typescript/README.md` 时，把 Wiki 链接固定到将要发布的完整标签，包括预发行后缀。版本检查会在本地核对标签、目标页面和小节标题，并确认上述三个包内的 `LICENSE` 与根目录一致。

[`release.py`](../../scripts/release.py) 以 `v主版本.次版本.补丁` 为标签，允许 `-rc.1` 等预发行后缀。后缀用于标签、归档名、文档链接和版本摘要。扩展与 CLI 继续报告三段式包版本。根 `CHANGELOG.md` 需要唯一、非空、与完整标签对应的二级标题。发布只提取这一节，避免把开发记录或旧版本说明带进压缩包。

## 开发分支的分包格式

[构建工作流](../../.github/workflows/release.yml)对每个平台只编译、签名并压缩一份 Kiana 主程序。它按启动文件名分派 RPC 与 Host，也支持 `kiana rpc` 和 `kiana host`。Host 调用独立库的同一个入口，保留其协议与退出语义。开发用的 Cargo 目标和旧版整包安装逻辑仍可测试。工作流沿用去符号的 Release 配置，打包前仅从允许列表读取程序和文本。这样可以剔除两份重复链接的运行时以及构建目录里的调试文件。

| 归档 | 验证条件 |
| --- | --- |
| `kiana-<tag>-<平台>` | 单个主程序，`KIANA-MULTICALL` 精确列出 RPC 与 Host，包含发布摘要和许可文件。Linux 压缩后须小于 120,000,000 字节，其他平台小于 160,000,000 字节 |
| `kiana-codex-<tag>-<平台>` | 固定版本的兼容客户端及 `CODEX-LICENSE`、`CODEX-NOTICE`、`CODEX-REVISION`，包含发布摘要和许可文件。压缩后须小于 380,000,000 字节 |

[工件检查器](../../scripts/check_release_artifacts.py)要求两个归档使用相同的版本与平台，两者都进入 `SHA256SUMS`、清单的 `artifacts` 和 `distribution`。安装器只在明确请求时下载第二个归档，单独验证、解压，仅复制四个允许的兼容文件。Unix 的 `bin` 软链接与 Windows 的 `.cmd` 指向激活版本的三个硬链接，切换时只改变版本指针。显式安装兼容客户端会写入 `.codex-sha256`，启用了签名更新的客户端后续会一并校验并更新它。直接从首版升级请运行[新版安装脚本](user/getting-started.md#使用安装脚本)，旧自更新程序不认识分包。

在 Linux x86_64 上按发布工作流的参数重新打包，原 v0.1.0 归档为 332,930,060 字节。分包改动的本地验证中，默认归档为 69,106,846 字节，兼容归档为 145,855,672 字节。主程序已剥离符号，解压后为 177,085,000 字节。主要节省来自移出可选客户端，且 RPC、Host 与 CLI 共享同一份依赖和程序文件。安装时创建的入口指向同一份文件。后续版本以实际归档和上表的检查上限为准。

## Kiana IDE 的构建与发布

独立 IDE 的 [ide.yml](../../.github/workflows/ide.yml) 运行在 Linux x86_64、Apple Silicon、Intel Mac 和 Windows x86_64，PR 上[没改到 IDE 或打包时只跑 Linux](10-engineering-operations.md#只改文档时跑什么)，产物为 `.deb`、两种架构的 `.dmg` 和 `.exe`，每份配套 `.sha256`。先构建 CLI、`kiana-env` 和 Node-API 桥接，再通过 `ide/` 的锁定输入组装 Code - OSS 安装包，运行包格式检查和已安装窗口的多项目 Host 回归。Linux 还核对 Debian 依赖和跨终端审批。分支构建产物在 `kiana-ide-package-<平台>` 中。

构建新候选时，[release.yml](../../.github/workflows/release.yml) 用 `workflow_call` 把候选提交的 SHA 传给 `ide.yml`。候选核验任务收集四份安装包和摘要文件，检查格式和逐包 SHA-256，并写入综合发布清单。复用同一提交的有效候选时，也复用其中的 IDE 文件。正式发布随 CLI 和 VSIX 一起生成构建证明。[已有的 v0.1.0](#首版发布记录) 仍只有当时的附件。各平台依赖和签名现状见[维护说明](../../ide/README.md)，下载与安装见[用户指南](user/kiana-ide.md)。

## 公共模型目录的更新与发布

1. [catalog-update.yml](../../.github/workflows/catalog-update.yml) 在默认分支上每周运行或由维护者手动启动，从 `dev` 检出目录，收集公开资料并更新对照夹具。有变化且没有待审的每周目录 PR 时，先跑目录契约测试，再向 `dev` 提交 PR。审阅渠道、参考费用、模型上限和来源记录。
2. [catalog-publish.yml](../../.github/workflows/catalog-publish.yml) 只在默认分支发布。`crates/kiana-ai/data/` 或 `crates/kiana-ai/catalog-sources.json` 变更可触发它，也可手动启动。自动发布程序推进 `master` 且目录变更时会显式触发这个工作流。工作流先检查目录、对照结果和 Rust 读取，再由 `model-catalog` 环境签名并上传到 R2。发布配置全部缺失时，仍执行目录验证，上传步骤记录未发布。配置只有一部分时，发布任务报错。[R2 与签名配置](../../cloud/README.md#发布模型目录)
3. `release.yml` 核对随包目录。设置 `KIANA_CATALOG_PUBLIC_KEY` 后，它还从 `KIANA_DEFAULT_CLOUD_ORIGIN` 的公开入口验证目录签名，并比较目录版本、大小和 SHA-256。公开目录与随包目录不一致时，候选核验会停止。未配置公钥时随包使用仓库内审阅通过的目录。客户端更新行为见[签名公共模型目录](05-agent-model-and-tools.md)。

模型目录的上传由上述环境单独执行。目录资料更新也独立于账号服务中的托管模型、实际配额与上游配置。

## Cloud 的检查、预览与部署

[cloud.yml](../../.github/workflows/cloud.yml) 对 `dev`、`release/**` 的推送和 PR 运行。完整检查构建账号 Worker 和 CLI，在本机运行账号与设备、托管接口、已编译公钥的目录读取及控制台浏览器测试。PR 使用[文档改动范围判断](10-engineering-operations.md#只改文档时跑什么)。

[cloud-preview.yml](../../.github/workflows/cloud-preview.yml) 在独立 Pages 项目配置好后，从可信 PR 基线运行部署脚本，只为同仓库的非 Dependabot PR 提取 `cloud/web/` 的静态文件并加上模拟服务。创建或更新 PR 时部署 `pr-N`，关闭后清理。预览使用合成账号和固定响应，验证真实 Worker 和绑定时使用前述本地测试。配置和回滚见 [Cloud 运维](maintainer/cloud-operations.md)。

生产账号服务通过 `cloud/` 的 `npm run deploy:setup` 或运维部署步骤更新。先核对目标账号、D1 迁移和绑定，部署后运行 `npm run doctor`。Worker 部署独立于 CLI 与 IDE 安装包发布。见[部署指南](../../cloud/README.md#从零部署)。

## 自动发布功能版

大功能使用 minor 版本，例如 v0.2.0。只修问题的使用 patch 版本，例如 v0.2.1。当前 `auto_release.py` 的 `PUBLISH` 为 `False`，自动流程会构建并验证候选包。推进 `master`、打标签和公开附件需要启用自动公开。

在交付该功能的最后一个 PR 中提升版本号，触发候选流程。

```bash
python3 scripts/release.py bump minor   # 只修问题用 patch
```

它会一起改好所有包的版本、三份锁文件、随包说明里的链接，并把 `CHANGELOG.md` 的 `[Unreleased]` 变成这个版本的说明。没写说明时会停下，什么都不改。普通小改动不改版本号，也就不会发布。

合进 `dev` 以后，[release-auto.yml](../../.github/workflows/release-auto.yml) 和 [`auto_release.py`](../../scripts/auto_release.py) 接着做：

| 步骤 | 做什么 | 停在这里会怎样 |
| --- | --- | --- |
| 1. 等变绿 | `gate-check`、`cloud` 和 `Kiana IDE` 在同一个提交上都通过，而且[跑过完整测试](10-engineering-operations.md#只改文档时跑什么) | 不开始。修好后的新提交会接上 |
| 2. 构建 | 建 `release/v版本号` 分支，构建全部平台，真实安装一遍 | 不公开。同一个提交不会反复重试 |
| 3. 更新 `master`（启用自动公开后） | 再核对一次检查结果，只前进，不强推。目录数据有变化时另行触发模型目录工作流 | 不打标签 |
| 4. 发布（启用自动公开后） | 打标签，复用刚验证过的文件，生成构建证明后公开 | 保留草稿，可以重跑失败的任务 |

任何一步失败，会开一条带 `release-failed` 标签的 issue，写明停在哪里，发布成功后自动关闭。

- **没排到机器**：GitHub 的 macOS 机器常常不够，任务一步没跑就被取消。这种会自动重跑，最多跑 4 次，PR 和 `dev` 上也一样。真正失败的任务不会自动重跑。
- **排队**：一次只发一个，旧版本先发。上次最慢的 Intel Mac 用了 3 小时 47 分。
- **大版本不会自动发**：第一位数字变了就停下，等用户确认后走下面的步骤。
- **先看会发什么**：`python3 scripts/auto_release.py next --plan`，只查看，不改任何东西。
- **自动公开开关**：修改 `auto_release.py` 的 `PUBLISH` 并合进 `dev`。只有 `True` 才执行候选验证后的公开步骤。
- **工作流文件以 `master` 为准**：GitHub 只用 `master` 上的 `release-auto.yml`，改了它要等下次发布才生效。脚本用 `dev` 上的。
- **分支保护**：给 `master` 只开“禁止删除”和“禁止强推”。如果还要求必须经过 PR，自动更新会被拦下。

## 发布大版本

用户决定发大版本后才开始。先从 `master` 拉出 `release/v1.0.0`，只修问题，用 `python3 scripts/release.py bump major` 改版本号。要先给人试用时，在更新日志里加一节 `[1.0.0-rc.1]`，对验证通过的提交打 `v1.0.0-rc.1` 标签。试用版不会成为默认下载。

正式发布前，先把发布分支合回 `dev`，再把 `master` 前进到这个提交，见[分支](10-engineering-operations.md#分支)。自动发布停用或出问题时，功能版也可以按这些步骤手动发。

维护者在仓库根目录操作。下面使用 `v0.1.0` 演示命名，发布新版本时改用尚未占用的版本号。不要移动或重建已公开的标签。

1. **检查提交。** 先合入要发行的功能，用 `release.py bump` 更新版本和变更记录，再更新当前安装示例和本页平台表。用 Python 3.11 以上版本检查。修正锁文件差异并提交，确保没有未跟踪的构建输入或未提交的修复。

   ```bash
   tag=v0.1.0
   python3 -B scripts/release.py check --tag "$tag"
   python3 -B -m unittest discover -s scripts -p 'test_release*.py' -v
   python3 -B scripts/check_release_artifacts.py --self-test
   cargo check --locked --workspace --all-targets
   git status --short
   git ls-remote origin "refs/tags/$tag"
   ```

2. **构建候选版。** 把选定提交推到同名候选分支。候选分支触发源码测试和构建两个工作流，没有发布权限。向同一候选分支再推送提交会取消旧的打包任务。不同版本使用各自的队列，正在发布的标签不受影响。

   ```bash
   sha=$(git rev-parse HEAD)
   git push origin "$sha:refs/heads/release/$tag"
   gh run list --commit "$sha"
   ```

   [gate-check.yml](../../.github/workflows/gate-check.yml) 负责静态检查、Rust 测试、平台沙箱、安装器、SDK、真实终端和依赖审计。Linux 验证任务在干净的检出中生成 G0 记录和证据。仓库只跟踪门禁依赖图与声明，程序输出的历史日志不能证明当前版本已通过。

   [release.yml](../../.github/workflows/release.yml) 核对版本和上游源码，逐平台检查三个入口的版本、Host schema、兼容客户端参数和两个归档。扩展独立运行测试并生成 VSIX。收齐文件后，脚本生成 `SHA256SUMS` 和 `manifest.json`。工作流再用发布的 `install.sh` 和校验清单安装 Linux 默认归档，验证三个入口共享程序，新开 Bash 能使用该命令，再补装与启动兼容客户端，卸载并检查用户文件仍在。Windows 候选构建也通过 PowerShell 验证安装与补装。通过后保存 `release-candidate`。候选文件不会自动出现在下载页。

3. **核对两个工作流的结果。** 查看同一 SHA 的两条运行记录。修复问题时在原候选分支增加提交，重新选定 `sha`。本机检查、其他提交的绿灯或 PR 产生的工件都不能替代该提交的 push 验证。

   ```bash
   gh run watch "$ci_run" --exit-status || exit 1
   gh run watch "$candidate_run" --exit-status || exit 1
   gh run download "$candidate_run" -n release-candidate -D dist
   python3 scripts/check_release_artifacts.py --dir dist --candidate
   ```

   上述两个运行编号取自上一步的列表。失败时用 `gh run view "$ci_run" --log-failed` 查询问题，候选构建失败时换成对应编号。`dist` 应为新目录，避免混入旧包。若两项都成功，再标记刚才核对过的提交。

4. **推送标签。** 确认提交已经合回 `dev`，`master` 也前进到了这里，再把标签精确地指向已验证的 SHA。标签任务重新核对远端引用、仓库、工作流、G0 运行编号、提交与文件树。只复用同仓库、同 SHA、同名候选分支成功 push 产生的有效候选。自动发布时，候选来自 `release-auto` 启动的运行。缺少候选时重新构建，缺少通过的 G0 时停止。

   ```bash
   git tag -a "$tag" "$sha" -m "Kiana $tag"
   git push origin "refs/tags/$tag"
   gh run list --commit "$sha"
   ```

5. **确认发布结果。** 通过 `release` 环境后，工作流验证清单与全部摘要、按配置签名并为每个文件生成 GitHub 构建证明。只有最后的任务持有写入 Release 的权限。它先创建草稿，上传后读取 GitHub 返回的文件名和 SHA256，最后重新核对标签才公开。预发行不会标为 Latest。可用 `gh release view "$tag"` 查看公开状态，按[安装指南](user/getting-started.md)实际下载并检查版本。

在 GitHub 上手动运行时选择 `release/v*` 分支或现有 `v*` 标签。默认只构建候选，勾选 `publish` 时必须从确切标签运行。若默认分支尚未包含工作流，直接使用分支和标签的 push 触发路径。

## 构建证明、签名和自更新

| 校验方式 | 能确认的内容 | 前提 |
| --- | --- | --- |
| `SHA256SUMS` | 压缩包、VSIX、脚本、摘要、许可证和 SBOM 的字节是否与清单一致 | 先核实清单来源。该文件不包含自身和 manifest 文件 |
| GitHub 构建证明 | 指定仓库、标签、工作流为哪些文件的摘要生成了证明 | 逐文件运行 [gh attestation verify](https://cli.github.com/manual/gh_attestation_verify)，限制仓库、工作流与源引用 |
| Ed25519 | 独立公钥是否能验证原始 `manifest.json` 和其中的版本及文件摘要 | 仅在配置了独立签名密钥的版本上可用 |
| 系统平台签名 | 对应平台的代码签名与公证状态 | 需要真实的平台证书与独立验证 |

仓库变量 `KIANA_RELEASE_SIGNING_POLICY` 缺省为 `github`。启用签名更新时设为 `ed25519`，同时配置仓库变量 `KIANA_RELEASE_ED25519_KEY_ID` 和 `KIANA_RELEASE_ED25519_PUBLIC_KEY`（32 字节十六进制公钥）。只把 PEM 私钥放入受保护的 `release` 环境 secret `KIANA_RELEASE_ED25519_PRIVATE_KEY`，限制至受信任的版本标签。公私钥不配对或配置不完整都会停止发布。平台证书通过独立变量 `KIANA_PLATFORM_SIGNING=true` 启用，此时标签运行重新构建、签名，无法复用未签名的分支归档。启用前核对工作流内 Apple 和 Windows 所需 secret 的作用域。

`kiana update --self` 会先读取受信任的公钥，再校验清单原始字节和 64 字节签名。没有可信公钥或签名时会拒绝更新。**v0.1.0 请通过发布页或指定版本的安装脚本更新。** 不要为绕过错误把下载包自带的任意密钥写入 `KIANA_RELEASE_UPDATE_KEYS`。旧开发构建可能报告更大的版本号，首次切换前备份个人档案与项目会话。

## 版本故障的排查顺序

| 现象 | 如何处理 |
| --- | --- |
| 找不到 G0 或记录已过期 | 核对 SHA、push 事件和 `verify-evidence`。在同一提交重跑 CI，确认整条 gate-check 成功后再重跑标签任务。只改了文档的提交[不跑测试](10-engineering-operations.md#只改文档时跑什么)，没有这份记录，改用它前面最近一个跑过完整测试的提交 |
| 编译前获取 `rusty_v8` 失败 | 兼容客户端解析 Cargo 依赖时需要这份源码。遇到连接被拒绝时，下载器会间隔 5 秒重试，最多 3 次。网络恢复后可重跑失败的构建。若报 `source checksum mismatch`，核查上游固定提交的 `Cargo.lock` 和 `MODULE.bazel`，保留原校验值 |
| 兼容客户端报 `Pinned Codex file differs` | 先比对 `third_party/codex/REVISION`、两边的 Git 对象和工作区字节。Windows 检出时保留该目录的 `-text` 规则。即使 `core.autocrlf=false`，其他 `text=auto` 文件仍受 `core.eol` 影响。不要绕过字节校验 |
| 版本或清单不匹配 | 检查锁文件、更新日志标题、扩展版本和签名策略。不要在下载目录手改清单 |
| 草稿或附件列表尚未更新 | 创建草稿或上传完成后，[发布脚本](../../scripts/release_ci.py)先读一次，再按需间隔 1、2、4、8、16 秒重新读取。等待期间只查列表。仍未读到时，核对唯一草稿的标签、目标提交、标题、版本说明和已上传附件，再重跑失败的任务 |
| GitHub 上传中断 | 已有附件的状态和摘要全部相符时，只补传缺项。出现重复草稿、额外文件、未完成的上传、草稿被编辑或标签移动时，先查明原因。工作流不会覆盖已发布的版本 |
| G0 与测试报告不符 | 核对 `verify-evidence` 的运行编号以及 `evidence/CI/nextest.xml`。从同一提交重跑验证，保留失败时的原始证据。复核 v0.1.0 请用[首版命令](#复核首版-g0) |
| 下载后版本仍旧 | 检查 `command -v kiana` 或 `Get-Command kiana`，核对 PATH 与安装根目录。同一版本内容不同会拒绝覆盖，先保留副本再排查 |
| 公开后发现缺陷 | 保留旧标签和原始文件，发补丁版本，明确迁移或回退条件。数据格式已升级时从备份恢复 |

## 依赖维护

`cargo audit` 独立检查全部锁定依赖。当前 [chrono](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) 与 [chrono-tz](https://rustsec.org/advisories/RUSTSEC-2026-0555.html) 的停维护通知没有可直接升级的修复版本。[`deny.toml`](../../deny.toml) 仅对这两条通知设置到 2027-03-01 的例外。迁移前核对持久时间戳、定时任务与夏令时切换。漏洞公告和撤回版本照常阻止发布。审计仍可报告间接依赖的停维护或不健全性警告，随版本逐项评估。

## 兼容性责任矩阵

| 数据或接口 | 兼容性所有者 | 升级要求 |
| --- | --- | --- |
| Headless `stream-json` | `kiana-protocol`、`kiana-server` 与三个 SDK | 协商协议版本；同步 schema、生成类型、客户端解码和兼容测试 |
| 本机 IDE/Work 协议 | `kiana-session`、`kiana-server`、`kiana-host` 与 IDE 客户端 | 核对 `protocol/manifest.json`、操作映射、schema 版本和能力协商 |
| 用户设置 | `kiana-config` | 新字段要有默认、验证、迁移和诊断行为；检查 `schemas/settings.schema.json` |
| 会话与 Work 持久化 | `kiana-session-core`、`kiana-session` | 识别读写两端、旧数据版本、迁移失败及崩溃恢复语义 |
| 独立工作台数据 | `kiana-session` | 本机派工 v1 到 v4 在普通写入时迁至 v5，团队工单至少需要 v6，派工活动需要 v7。团队 v1 和 v2 独立存储，PMP 规划及模型简报使用 v2。降级前保留备份。会话的问答索引缺失只影响自动选取历史 |
| 本机工作台网页 | `kiana-server`、`kiana-coding-agent` | 页面和 Host 随同一可执行文件更新。独立回环监听，临时链接，项目接单、个人设置分别在启动时授权。没有并入通用 daemon 或远程协议 |
| SDK 公共 API | `crates/kiana-sdk/`、`sdks/python/`、`sdks/typescript/` | 三语言语义与错误类型保持可比，分别更新版本与发布说明 |
| Codex TUI 上游 | `scripts/build_codex_ui.py` 与固定 `third_party/codex/REVISION` | 更新 pin 后重新核对构建补丁、协议边界、许可证和各平台产物 |
| Kiana IDE | `ide/`、`kiana-desktop-core` | [四平台 IDE 工作流](#kiana-ide-的构建与发布) 生成安装包与校验文件。核对原生模块、平台依赖和已安装窗口，见[安装说明](user/kiana-ide.md) |
| VS Code 扩展 | `desktop/` | 校验命令入口、受信工作区要求、配置项和 VSIX 内容 |

Manifest 的当前兼容声明包括 IDE daemon API `v1`、headless `1.x` 和协议 schema `3`。代码支持的实际协议范围应以 schema、manifest 和版本协商逻辑为准；不要仅修改发布 manifest 来宣称兼容。
