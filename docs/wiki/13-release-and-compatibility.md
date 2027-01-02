# 发布、版本与兼容性

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 版本来源、发布门禁、发行工件、协议兼容和升级责任 |
| 负责维护者 | 发布负责人协调流程。CLI、Host、兼容客户端、VS Code 扩展、Kiana IDE、Cloud 和 SDK 维护者负责各自的交付物 |
| 最后核对 | 2027-01-01，核对 v0.2.0 的分包、自动发布与升级步骤 |
| 权威性 | 当前发布行为以 `.github/workflows/release.yml`、门禁工作流、安装脚本和版本检查器为准；本页说明责任与兼容边界 |

## 本版交付范围

[最新 Release](https://github.com/shirosoralumie648/kiana/releases/latest) · [安装与核验](user/getting-started.md#1-安装) · [变更记录](../../CHANGELOG.md)

v0.2.0 的发布流程为四个平台构建 CLI 和 Kiana IDE，另提供 VS Code 扩展、自托管账号服务、两份安装脚本、许可文件、版本摘要和三份 CycloneDX SBOM。Rust、Python 与 TypeScript SDK 以标签中的源码为准。此流程不向 crates.io 或 VS Code Marketplace 推送包。Python 和 TypeScript SDK 在配置凭证后随 GitHub Release 发布到 PyPI 和 npm（配置见 [SDK 包发布](11-extensions-and-sdk.md#sdk-包发布)）。

下表 `{tag}` 是带 `v` 的完整发布标签（如 `v0.1.0`），`{版本}` 是不带 `v` 的三段式版本号。仓库内轻量下载引导页 `docs/download.html` 与终端 / IDE 的区分说明会随发布文档一起更新。

| 系统与架构 | 文件 |
| --- | --- |
| Linux x86_64 | `kiana-{tag}-linux-x86_64.tar.gz` |
| macOS Apple 芯片 | `kiana-{tag}-macos-aarch64.tar.gz` |
| macOS Intel | `kiana-{tag}-macos-x86_64.tar.gz` |
| Windows x86_64 | `kiana-{tag}-windows-x86_64.zip` |
| VS Code | `kiana-vscode-{版本}.vsix`，需要另装 CLI（历史首版 `v0.1.0` 对应 `kiana-vscode-0.1.0.vsix`） |

主归档中的 `kiana` 自带 Agent 和 Work。安装脚本会创建 `kiana-rpc`、`kiana-host` 入口。兼容客户端 `kiana-codex` 单独下载，详见[分包格式](#开发分支的分包格式)。自托管账号服务包为 `kiana-cloud-{版本}.tar.gz`，使用方法见[从零部署](user/cloud.md#从零部署)。

**v0.1.0 使用 GitHub 构建证明和 SHA256。** 首版没有长期 Ed25519 更新密钥、Apple Developer ID 公证或 Windows Authenticode 签名。私有镜像、源码构建或手动复制的程序有各自的信任来源。首版的提交、验证记录和已知限制见下节。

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

账号 PM 快照使用 v4：新程序读取旧快照并保留原记录，但因旧工单缺少可靠的回执接收时间，不把它们计入设备推荐；清空时已存在的工单也不计入。旧程序不能写回 v4 快照，云端阻止旧版覆盖；升级前备份，回退需使用升级前的副本。账号 PM 的版本化履历只读视图由服务端计算，旧服务缺少该视图时新版 CLI 显示未知。

## Personal PM 本地数据兼容

从 v0.1.0 升级前，退出旧客户端，备份本机的项目组合和会话。默认备份 `~/.kiana/agent/` 下的 `http-daemon/`、`sessions/` 和使用中的 `cron/`。项目组合在 `http-daemon/personal-pm/portfolio.json`。如果改过 `KIANA_CODING_AGENT_DIR`，请从实际配置目录备份。如果设置了 `KIANA_CODING_AGENT_SESSION_DIR`，请备份该会话目录，包含隐藏的 `.kiana-work/` 子目录。

v0.1.0 最多能读取 v5 的 `portfolio.json`。回退前先退出新版，另存升级后的工作，再恢复升级前的副本。避免两个版本交替写入。

启用定时任务时，请先退出共用该账本的所有会话。设置过 `cron.dir` 时备份实际目录，相对路径从 Agent 配置目录算起。新版可能为已认领但尚未派发的任务写入版本 2 的退还记录。回退后、重新启用调度前，请对照升级前的备份和新版账本核实已执行的任务，避免重复或漏跑。详见[定时任务](user/background-tasks.md#定时任务)。

在 v0.2.0 中运行 `kiana work portfolio` 查看清单不会改写这个文件。新建项目组合从 v8 开始。旧的 v1 到 v4 在下次成功修改时写为至少 v8。已有 v5 及以上的组合按写入内容升级，团队工单至少需要 v6，派工活动和汇报至少需要 v7，用户原话至少需要 v8，历史回执至少需要 v10。详见[项目组合版本表](08-data-and-memory.md)。

旧登记不会自动获得目录提示，在原项目重新运行 `kiana work link <别名>` 即可启用终端单张派工卡。网页授权方式不变。

**在做**（#439，最后核对 2026-12-29）：普通单项目派工卡保存稳定条目和意见后，项目组合使用 v9；旧版上限为 v8 的程序会拒绝读取 v9。新程序仍读取原有版本，升级前应备份；不要用旧程序与新程序交替写同一份组合。旧版互操作尚未实测。

Work 账本按 Run 记录执行事实，并独立保存验收结果。记录新增执行证据时，单条 Run 版本由 v1 升为 v2，账本文档和 Work 信封版本不变。旧 Run 及进程丢失的中断记录缺少执行证据时，保持原终态和验收结果，动作是否发生仍未知。首次保存带执行证据的工单回执时，项目组合升到 v11。旧版项目组合读取器会拒绝 v11，旧版 Work 读取器无法保留新增事实。升级前备份项目会话和项目组合，并停止旧程序写入。回退使用升级前的备份。

项目管家收到的 Worker 终态新增 Rust 枚举值 `SubagentStopReason::ApprovalExpired`，穷举匹配需补这一项。Work 账本沿用已有的 `approval_expired` 停止码，工单回执仍以 `permission_denied` 阻止自动重试。项目组合首次写入带审批过期原因（`reasonCode` 为 `approval_expired`）的当前或历史回执时升到 v12。旧回执不补写原因。旧程序无法读取 v12，回退前请恢复升级前的备份。

首次保存带 `userExclusions` 的交付约定或个人工作台收下记录 `deskConfirmation` 时，项目组合升到 v13。`deskConfirmation` 关联工单摘要、执行编号和版本，只代表个人收下。旧版本保留的 `accepted_manual` 状态升级时只标 `legacyManual`，不补个人确认或项目证明。`userExclusions` 逐条对应完整的用户原话，空数组表示没有识别到禁止事项。缺少 `userExclusions` 的旧工单仍按整份 `outOfScope` 验收，旧的审批过期原因和历史回执保留。旧程序不能读取 v13，请在升级前备份项目组合，回退时恢复备份。

测试文件组使用 Work 保护基线的 `testsV1` 版本，仅在有对应条款时保存。旧基线按原格式读取，缺失的测试文件组基线不补采。旧程序无法读取新类型，请在升级前备份项目会话，回退时恢复备份。

显式迁移到 v3 账本时，这些事实保留在迁移备份中。v3 活动投影仍只读取原有终态。

新回执只保存与原 Work、Run 和工单合同匹配的执行证据。运行器正常结束时仍以账本的独立验收记录为准。模型失败只保存固定类别及主机证实的动作状态。独立 token 上限只保存该运行实际获配和消耗的额度，以及停止时已开始的模型轮数。现有回执与历史回执使用相同的校验规则。

[团队文件](16-work-teams.md)单独维护 v1 和 v2。首次排入 `staff` 请求时写入限定范围的 `planning`，团队文件升到 v2。打开技能列表、手动建组和只读查看本地交接不触发迁移。旧程序不能处理 v2 团队请求，删除最后一轮也不会自动降级。只创建团队或运行纯文字流程不需要升级项目组合。已移出旧清单的远端提议编号无法补回，新增章程和变更后的派工不能直接降版。原始 Work 账本仍由项目管理。

新版接单可以在项目会话中留下[本地答复记录](08-data-and-memory.md#work-数据)，该答复机制本身不改变项目组合版本。旧记录缺少答复时，`work result` 会拒绝读取。备份原项目会话时按含敏感数据的文件处理。网页启动选项 `--project-dir` 也会授权本次链接按需读取相应项目的已验收答复。

本机工单详情可从已登记的原项目只读查询同一 Work 和 Run 的答复与改动。继续使用 `kiana.work.handoff_reply.v1`，未通过验收也保存正常写完的答复。没有新增项目组合字段或变更协议。原项目 `work result` 成功退出表示取到了答复。已验收输出不变，待核对或失败时另有 `accepted: false`、`state` 和 `notice`，脚本不能只靠退出码判断验收通过。网页和项目会话内的 `:work result` 仍限已验收答复。

本地写入摘要文件 `handoff-writes.v1.json` 的 `version` 为 1。旧数据没有此文件，按空记录读取，首次有合规写入时创建。旧程序忽略它。新程序遇到未知版本或无权访问的文件时不读取其内容用于展示，也不覆盖它。会话和验收协议格式不变。详见[Work 数据](08-data-and-memory.md#work-数据)。

`work report <别名>` 与网页的“核对项目版本”会写入本机项目组合。`siteCheck` 是带时间的版本对照，不能替代已有的验收或用于自动放行。命令行的模型登录引导使用 `kiana auth login`。旧客户端依赖的 SDK 错误文本和 RPC 响应格式继续保留。

跨项目的 `--after` 接单要求能核对直接前置的确切 Git 版本。此前只依赖验收顺序的流程，应把缺席上游的路径作为本次命令的 `--source-dir`。旧回执缺少确切版本时，需要重新验收上游。目录不会写入项目组合。派工与批次的 JSON 输出新增 `sourceProjects` 别名列表，批次可能报告 `check_upstream`。用法见[跨项目复核](user/agent-and-work.md#让集成检查等待上游交付)。

网关模型发现缓存使用 `gateway:v2` 身份。旧缓存不会按相同地址直接复用。可在联网时按当前身份重新发现。安装包无需单独部署浏览器资源，个人工作台网页随 CLI 编译。该界面不增加公网监听、远端控制能力或通用主机协议路由。

Rust 源码中直接构造 `kiana_ai::types::Usage` 或 `SessionStatsTokens` 完整结构体的调用方需补 `cache_read_evidence: None` 或使用默认字段展开；新字段为可选，缺省代表历史未知。旧 JSON 可由新版读取，新字段在缺省时不写出；旧版读取新证据的保留能力取决于客户端，不应交替写入。会话 v3 升级 v4 前备份原件。协议流中的用量仍由 SDK 以通用 JSON 承载；独立 headless 结果差分不提供证据。

## Rust 检查点错误兼容

`master` 和 `dev` 的 `3f4462d3d` 尚无 `CheckpointError::RestoreRecovery`。直接依赖 `next` 源码的 Rust 调用方构造该变体时，将原来的 `PathBuf` 和 `String` 分别写成 `path: path.into()` 和 `reason: reason.into()`。按值匹配后得到 `Box<Path>` 和 `Box<str>`，可用 `path.into_path_buf()` 和 `reason.into_string()` 取回原类型。`recovery` 仍是 `PathBuf`。已发布的 `RewindError::Rollback` 两个字段类型不变。三个 SDK 均未导出该检查点错误，协议和存盘格式不变。

## Rust 测试与评测代码兼容

直接依赖仓库源码的 Rust 调用方，构造 `kiana_ai::providers::mock::MockStep::Respond` 时需传入 `Box::new(response)`，按值匹配后用 `*response` 取出 `MockResponse`。`MockTrajectory::push(response)` 和 `MockStep::from(response)` 仍接收原值。该类型未通过三个 SDK 导出，协议和存盘格式不变。

## 账号审批回执兼容（在做 #784）

账号审批决定增加 `instanceId`，旧客户端不传时会被拒绝，请升级客户端或在执行设备处理。Rust 调用方构造 `Action::Decide` 时须提供所见实例；终端命令从状态输出复制审批实例。账号快照升级至 v3，旧程序不能读取或写回 v3；升级前备份并停止旧版本写入，回退需恢复升级前备份。设备未协商新回执协议、回执丢失或请求已过期时保留未知，不能把发送成功当成应用成功。

## Work 人工确认记录兼容

新版接受经宿主核查的主观文本交付时，在现有 Work 账本写入带版本的人工确认记录。旧记录缺少该字段时仍可读，保留原人工结论和旧证据。新版会拒绝缺少候选和修订绑定的旧确认请求。旧程序读取时可能忽略新版确认明细，升级前应备份原账本，并避免两个版本交替写入同一份账本。

## 版本一致性

以根 `Cargo.toml` 的 `workspace.package.version` 为程序版本。`release.py bump` 同步工作区、独立 IDE、IDE 内置扩展与原生桥、VS Code 扩展、Python 和 TypeScript SDK 的版本，并更新相应锁文件。`cloud/Cargo.lock` 中使用的 Kiana 库版本一起更新，Cloud Worker 自身使用独立的包版本。包版本和协议协商版本分别演进。

VS Code 与 Python、TypeScript SDK 的 README 会随包分发。更新 `desktop/README.md`、`sdks/python/README.md` 和 `sdks/typescript/README.md` 时，把 Wiki 链接固定到将要发布的完整标签，包括预发行后缀。版本检查会在本地核对标签、目标页面和小节标题，并确认上述三个包内的 `LICENSE` 与根目录一致。

[`release.py`](../../scripts/release.py) 以 `v主版本.次版本.补丁` 为标签，允许 `-rc.1` 等预发行后缀。后缀用于标签、归档名、文档链接和版本摘要。扩展与 CLI 继续报告三段式包版本。根 `CHANGELOG.md` 需要唯一、非空、与完整标签对应的二级标题。发布只提取这一节，避免把开发记录或旧版本说明带进压缩包。

## 开发分支的分包格式

[构建工作流](../../.github/workflows/release.yml)对每个平台只编译、签名并压缩一份 Kiana 主程序。它按启动文件名分派 RPC 与 Host，也支持 `kiana rpc` 和 `kiana host`。Host 调用独立库的同一个入口，保留其协议与退出语义。开发用的 Cargo 目标和旧版整包安装逻辑仍可测试。构建使用 `line-tables-only` 调试信息和 `split-debuginfo=packed`：Linux 产出 `.dwp`，macOS 产出 `kiana.dSYM`，Windows 产出 `.pdb`，主程序本身仍 strip。调试信息先经 `--remap-path-prefix` 去掉构建机路径，再单独打成 Release 附件 `kiana-<tag>-<platform>.symbols.tar.gz`（Linux、macOS）或 `.symbols.zip`（Windows）；包内固定有 `BUILD-ID`、`platform` 和该平台的调试文件，不进安装包，也不被安装器下载。每个平台的正式程序由 `KIANA_BUILD_ID` 编入唯一构建编号，与符号包的 `BUILD-ID` 一致。打包前仅从允许列表读取程序和文本，这样可以剔除两份重复链接的运行时以及构建目录里的其他调试文件。

| 归档 | 验证条件 |
| --- | --- |
| `kiana-<tag>-<平台>` | 单个主程序，`KIANA-MULTICALL` 精确列出 RPC 与 Host，包含发布摘要和许可文件。Linux 压缩后须小于 120,000,000 字节，其他平台小于 160,000,000 字节 |
| `kiana-codex-<tag>-<平台>` | 固定版本的兼容客户端及 `CODEX-LICENSE`、`CODEX-NOTICE`、`CODEX-REVISION`，包含发布摘要和许可文件。压缩后须小于 380,000,000 字节 |
| `kiana-<tag>-<平台>.symbols` | 单独 Release 附件，含 `BUILD-ID`、`platform` 和该平台的调试文件（Linux `.dwp`/`.debug`、macOS `.dSYM`、Windows `.pdb`）。不进入安装包，进入 `distribution` 与 `SHA256SUMS`，不得含构建机私人路径 |

[工件检查器](../../scripts/check_release_artifacts.py)要求两个归档使用相同的版本与平台，两者都进入 `SHA256SUMS`、清单的 `artifacts` 和 `distribution`。四个符号包也进入 `SHA256SUMS` 和 `distribution`，但不进入 `artifacts`；检查器核对 `BUILD-ID` 互不相同、`platform` 匹配且不含构建机私人路径。安装器只在明确请求时下载第二个归档，单独验证、解压，仅复制四个允许的兼容文件。Unix 的 `bin` 软链接与 Windows 的 `.cmd` 指向激活版本的三个硬链接，切换时只改变版本指针。显式安装兼容客户端会写入 `.codex-sha256`，启用了签名更新的客户端后续会一并校验并更新它。直接从首版升级请运行[新版安装脚本](user/getting-started.md#使用安装脚本)，旧自更新程序不认识分包。

在 Linux x86_64 上按发布工作流的参数重新打包，原 v0.1.0 归档为 332,930,060 字节。分包改动的本地验证中，默认归档为 69,106,846 字节，兼容归档为 145,855,672 字节。主程序已剥离符号，解压后为 177,085,000 字节。主要节省来自移出可选客户端，且 RPC、Host 与 CLI 共享同一份依赖和程序文件。安装时创建的入口指向同一份文件。后续版本以实际归档和上表的检查上限为准。符号包是独立附件，不计入上表安装归档的大小上限；扫描不得含 `/home/runner` 等构建机私人路径。

## Kiana IDE 的构建与发布

独立 IDE 的 [ide.yml](../../.github/workflows/ide.yml) 运行在 Linux x86_64、Apple Silicon、Intel Mac 和 Windows x86_64，PR 上[没改到 IDE 或打包时只跑 Linux](10-engineering-operations.md#只改文档时跑什么)，产物为 `.deb`、两种架构的 `.dmg` 和 `.exe`，每份配套 `.sha256`。PR、推送 `dev` 和 `release/**` 时只做检查，用低优化编译（`opt-level=1`），为的是少等。只有 `release.yml` 调用时才用完整优化。先构建 CLI、`kiana-env` 和 Node-API 桥接，再通过 `ide/` 的锁定输入组装 Code - OSS 安装包，运行包格式检查和已安装窗口的多项目 Host 回归。Linux 还核对 Debian 依赖和跨终端审批。分支构建产物在 `kiana-ide-package-<平台>` 中。

构建新候选时，[release.yml](../../.github/workflows/release.yml) 用 `workflow_call` 把候选提交的 SHA 传给 `ide.yml`。候选核验任务收集四份安装包和摘要文件，检查格式和逐包 SHA-256，并写入综合发布清单。复用同一提交的有效候选时，也复用其中的 IDE 文件。正式发布随 CLI 和 VSIX 一起生成构建证明。[已有的 v0.1.0](#首版发布记录) 仍只有当时的附件。各平台依赖和签名现状见[维护说明](../../ide/README.md)，下载与安装见[用户指南](user/kiana-ide.md)。

## 公共模型目录的更新与发布

1. [catalog-update.yml](../../.github/workflows/catalog-update.yml) 在默认分支上每周运行或由维护者手动启动，从 `dev` 检出目录，收集公开资料并更新对照夹具。有变化且没有待审的每周目录 PR 时，先跑目录契约测试，再向 `dev` 提交 PR。审阅渠道、参考费用、模型上限和来源记录。
2. [catalog-publish.yml](../../.github/workflows/catalog-publish.yml) 只在默认分支发布。`crates/kiana-ai/data/` 或 `crates/kiana-ai/catalog-sources.json` 变更可触发它，也可手动启动。自动发布程序推进 `master` 且目录变更时会显式触发这个工作流。工作流先检查目录、对照结果和 Rust 读取，再由 `model-catalog` 环境签名并上传到 R2。发布配置全部缺失时，仍执行目录验证，上传步骤记录未发布。配置只有一部分时，发布任务报错。[R2 与签名配置](../../cloud/README.md#发布模型目录)
3. `release.yml` 核对随包目录。设置 `KIANA_CATALOG_PUBLIC_KEY` 后，它还从 `KIANA_DEFAULT_CLOUD_ORIGIN` 的公开入口验证目录签名，并比较目录版本、大小和 SHA-256。公开目录与随包目录不一致时，候选核验会停止。未配置公钥时随包使用仓库内审阅通过的目录。客户端更新行为见[签名公共模型目录](05-agent-model-and-tools.md)。

模型目录的上传由上述环境单独执行。目录资料更新也独立于账号服务中的托管模型、实际配额与上游配置。

## Cloud 的检查、预览与部署

[cloud.yml](../../.github/workflows/cloud.yml) 对 `dev`、`release/**` 的推送和 PR 运行。完整检查构建账号 Worker 和 CLI，在本机运行账号与设备、托管接口、已编译公钥的目录读取及控制台浏览器测试。PR 使用[文档改动范围判断](10-engineering-operations.md#只改文档时跑什么)。

[cloud-preview.yml](../../.github/workflows/cloud-preview.yml) 在独立 Pages 项目配置好后，从可信 PR 基线运行部署脚本，只为同仓库的非 Dependabot PR 提取 `cloud/web/` 的静态文件并加上模拟服务。创建或更新 PR 时部署 `pr-N`，关闭后清理。预览使用合成账号和固定响应，验证真实 Worker 和绑定时使用前述本地测试。配置和回滚见 [Cloud 运维](maintainer/cloud-operations.md)。

从已应用 0032 的账号服务升级时，先备份 D1 和账号 PM 快照，再依次应用 [0033 到 0038](../../cloud/migrations/)。这六次迁移分别涉及设备推荐、推送结果、免打扰时区、审批提醒、跨浏览器草稿交接和未读邮件。旧版不能写入 v4 账号 PM 快照。回退时使用升级前的副本，并核对升级后新增的工单、通知和交接记录。

生产账号服务通过 `cloud/` 的 `npm run deploy:setup` 或运维部署步骤更新。先核对目标账号、D1 迁移和绑定，部署后运行 `npm run doctor`。Worker 部署独立于 CLI 与 IDE 安装包发布。见[部署指南](../../cloud/README.md#从零部署)。

## 包管理器清单元数据

自动或手动运行 `release.yml` 时，只有 `publish=true` 且正式版的 `release` 任务成功后，`packages` 任务才会发布 Homebrew formula 和 Scoop manifest。合并到 `dev` 或完成 `publish=false` 的候选构建不会直接写清单。配置 `WINGET_TOKEN` 后，工作流还会向 `microsoft/winget-pkgs` 提交 winget 清单 PR。未配置时会给出手动步骤。默认分支仍是 `master`，分支保护保持不变。

用户安装时读取独立的 `packages` 分支。仓库根目录的 `Formula/kiana.rb` 和 `bucket/kiana.json` 来自 `v0.1.0` 的 `SHA256SUMS`，只供审阅和手动播种。Homebrew 与 Scoop 在 `packages` 分支首次播种后可用，winget 在上架后可用。先用 `git ls-remote --heads origin refs/heads/packages` 核对分支。若尚未创建，Homebrew 会在 `git clone` 或 `git fetch` 时停止，Scoop 会收到 HTTP 404。可等正式发布写入清单，或按下面的步骤手动播种。

维护者一次性手动播种（在干净的临时目录进行，使用有仓库内容写权限的 `GH_TOKEN` 或 `GITHUB_TOKEN`；推荐直接用已发布正式版 `vX.Y.Z` 的真实附件）：

1. 下载该正式 Release 的 `SHA256SUMS`（以及 Windows 主归档 zip 供 `--layout auto` 本地识别布局；不带 zip 时脚本会按 tag 读取 `check_release_artifacts.py`）到 `$WORK/sums`，再把清单生成到兄弟目录 `$WORK/pkg-out`（脚本会拒绝与 `SHA256SUMS` 所在目录相同或互相包含的 `--out`）：

```bash
TAG=v0.2.0   # 换成已发布的正式 tag
WORK="$(mktemp -d)"
mkdir -p "$WORK/sums"
curl -fsSL "https://github.com/shirosoralumie648/kiana/releases/download/${TAG}/SHA256SUMS" -o "$WORK/sums/SHA256SUMS"
curl -fsSL "https://github.com/shirosoralumie648/kiana/releases/download/${TAG}/kiana-${TAG}-windows-x86_64.zip" -o "$WORK/sums/kiana-${TAG}-windows-x86_64.zip"
python3 scripts/release_packages.py generate --tag "$TAG" --checksums "$WORK/sums/SHA256SUMS" --zip "$WORK/sums/kiana-${TAG}-windows-x86_64.zip" --out "$WORK/pkg-out"
```

2. 写入远端 `packages` 分支（首次写入创建无父提交的 orphan commit，之后非强制追加提交）并核对远端：

```bash
GH_TOKEN="<有 contents:write 权限的 token>" python3 scripts/release_packages.py publish-packages --tag "$TAG" --manifest-dir "$WORK/pkg-out"
git ls-remote https://github.com/shirosoralumie648/kiana.git refs/heads/packages
```

   若只想先用 git 播种最小占位分支让 CI 后续自动接管，也可以在临时克隆里建 orphan 分支放入从仓库根目录复制的 `Formula/` 与 `bucket/`（注意占位种子里的版本号若高于后续正式发布会触发防降级跳过，所以正式播种应优先用上面第 1、2 步按真实 Release 生成）：`git switch --orphan packages` 后提交 `Formula/kiana.rb` 与 `bucket/kiana.json` 并推送 `packages` 分支。播种后再次确认 `git ls-remote` 能看到 `refs/heads/packages`，再宣布 Homebrew / Scoop 可用。

用户侧入口分三类：

- **Homebrew（macOS arm64 / x86_64、Linux x86_64）**：预配置 tap 克隆 `packages` 分支，按 CPU 架构选择归档，非支持架构明确报错，安装 `kiana` 并提供 `kiana-rpc`、`kiana-host` 入口。
- **Scoop（Windows x86_64）**：通过 `packages` 分支上的 `bucket/kiana.json` URL 安装，不写 `extract_dir`，`bin` 保留归档内层目录 `kiana-<tag>-windows-x86_64\`。
- **winget（Windows x86_64）**：目标是外部仓库 `microsoft/winget-pkgs`（清单 ID `Shirosoralumie648.Kiana`，三文件 YAML）。只有配置 `WINGET_TOKEN` 时才由 CI 提交 PR；未配置或上游拒绝时优雅跳过并打印中文手动步骤（含 `wingetcreate` 与 `WINGET_CREATE_GITHUB_TOKEN` 的区别），绝不让已发布的 Release 变红。winget 在 PR 被上游合并前标注「上架后可用」。

`packages` 分支是 orphan（无父提交、不基于 `master`/`dev` 的 tree）分支，根目录只放 `Formula/kiana.rb` 与 `bucket/kiana.json`。这样 `packages` 分支不会触发 `dev`/`master` 的 CI、不改变仓库默认分支 `master`，也不受默认分支保护规则约束；分支 HEAD 历史随每次正式发布追加（非强制更新），公式和桶文件才始终保持最新标签对应的内容。

`scripts/release_packages.py` 三个子命令（纯标准库，兼容 Python 3.10 和 3.12）：

- `generate --tag <tag> --checksums <SHA256SUMS> --out <目录> [--layout auto|multicall|legacy] [--zip <zip>] [--non-blocking]`：先用 `release.version(tag)` 校验标签，再按 `SUM_LINE` 逐行解析 `SHA256SUMS`（非空格式错或文件名重复直接报错，哈希统一转成小写），校验四个平台归档都在 `SHA256SUMS` 里且哈希是 64 位十六进制；只写指定 `--out` 目录（拒绝与 `SHA256SUMS` 所在目录相同或互相包含，避免覆盖哈希清单）。不写 `extract_dir`、`checkver`、`autoupdate`、`persist`、`depends`：包管理器升级统一由重新生成的清单负责，不让 Scoop 的自动更新解析错 multicall 文件名。`--layout auto` 优先看 `--zip` 或 `SHA256SUMS` 同目录下对应标签的 Windows zip（压缩包根目录或任意子目录下有 `KIANA-MULTICALL` 文件判为 multicall；同一前缀目录下同时有 `kiana-rpc.exe` 和 `kiana-host.exe` 判为 legacy；两者都不满足则报错），本地没有 zip 时读取 `https://raw.githubusercontent.com/<repo>/<tag>/scripts/check_release_artifacts.py`（含 `MULTICALL_MARKER` 判 multicall，含 `kiana-rpc` 判 legacy），不拿当前工作树去猜旧标签布局。默认（不加 `--non-blocking`）遇到 `ValueError`/`OSError`/`KeyError`/`TypeError` 向 stderr 打印原因并退出 2，其他异常继续抛出，方便本地和 CI 严格发现问题。`release.yml` 的 `packages` 作业显式传 `--non-blocking`：任何 `Exception` 都向 stderr 和 `GITHUB_STEP_SUMMARY` 输出 `::warning::`（原始错误详情截断到 600 字符，后面的 4 步手动生成与发布指引完整不截断）并返回 0；工作流本身不加 `continue-on-error`、不写 `|| true`（`gates` 作业也跑 `test_release*.py`，`packages` 作业不重复跑单测）。
- `publish-packages --tag <tag> --manifest-dir <generate 的输出目录>`：先做零网络的本地校验——`release.version(tag)` 标签格式、`Formula/kiana.rb`（正则同时支持单引号和双引号 `version '...'` / `version "..."`）与 `bucket/kiana.json` 的 `version` 都等于 `base`（`tag[1:].partition('-')[0]`），以及 `GITHUB_REPOSITORY`（未设置时默认 `shirosoralumie648/kiana`）格式合法；任一项失败都在发出任何网络请求前返回 0，向 stderr 和 `GITHUB_STEP_SUMMARY` 输出 `::warning::` 与完整不截断的 `PUBLISH_TOKEN_GUIDE`（只有原始错误详情截断到 600 字符）。本地校验通过后，若 `tag != "v" + base`（带预发布后缀）直接打印跳过并退出 0；没有 `GH_TOKEN`（或 `GITHUB_TOKEN`）时打印指引、写 `GITHUB_STEP_SUMMARY` 并退出 0（不发网络请求）。首次写分支用无父提交、无 `base_tree`（`parents=[]`、`base_tree=None`）的 commit 创建 orphan `packages`；后续写入统一走共享的 `_write_git_commit`，带 `base_tree=head_tree` 和 `parents: [head]` 提交、`PATCH` `force: false` 更新引用（分支名 URL 编码）。只有 HTTP 409/422 引用冲突会带递增退避（1.5s、3s、4.5s）重试整个「读 head → 比较 → 写 commit → 更新 ref」循环（整个循环最多尝试 4 次、最多重试 3 次）。远端 `Formula` 与 Scoop 字节与本地完全一致时先按幂等跳过（不做版本比较）；否则分别解析远端 Formula 与 Scoop JSON 的版本并取能解析成严格 `x.y.z` 数字元组的最大值 `remote_max`：`remote_max` 高于本地时，若两侧都等于 `remote_max` 则防降级跳过退出 0；若一侧缺失/损坏/版本不等于 `remote_max`，先从 `https://github.com/<repo>/releases/download/v<remote_max>/SHA256SUMS` 拉该远端标签真实 `SHA256SUMS`（拒绝重复文件名、坏行、非 64 位哈希）并从该 tag 的 `check_release_artifacts.py` 判定布局，只重建缺失/损坏的一侧生成 heal commit（`base_tree`/`parents` 指向当前 `head`，`force=False`，健康一侧逐字节不动、绝不降级）；拉取或布局判定失败则不碰分支、发 `::warning::` 和完整指引返回 0。`remote_max` 不高于本地时把本地清单提交到 `head` 上（版本相同但内容不同即在此覆盖自愈）。所有网络错误（超时、`URLError`、HTTP 错误、非 JSON 响应）与 `ValueError`/`OSError` 等未预期异常都被捕获：Token 脱敏后向 stderr 和 `GITHUB_STEP_SUMMARY` 输出 `::warning::` 与完整不截断的手动指引并返回 0（`main` 外层还有兜底 `except Exception`），不影响已发布的 Release。
- `submit-winget --tag <tag> --manifest-dir <generate 的输出目录>`：先做零网络的本地校验——`release.version(tag)`、`winget_target_dir(base)`（由 `WINGET_ID` 推出 `<owner>` 首字母小写路径并校验每段字符合法，不合法抛 `ValueError` 而不是 `KeyError`）、三份 YAML 都存在且含 `PackageVersion: <base>` 与 `ManifestVersion:`；校验失败在任何网络请求前返回 0，向 stderr 和 `GITHUB_STEP_SUMMARY` 输出 `::warning::` 和完整不截断的中文指南（原始错误详情最多 600 字符）。预发布标签（`tag != "v" + base`）或未设置 `WINGET_TOKEN` 时同样不发任何网络请求直接退出 0，无 token 时打印并写入 `GITHUB_STEP_SUMMARY` 的中文指南，包含 `wingetcreate` 安装（`winget install --id Microsoft.WingetCreate -e`）、`wingetcreate new` 与 `wingetcreate update <包标识> --version ... --urls "<url>|x64" --submit`、`WINGET_CREATE_GITHUB_TOKEN`（wingetcreate 工具在本机读取的个人 PAT 环境变量，区别于本仓库 `packages` 分支用的 `GH_TOKEN`/`GITHUB_TOKEN` 和仅给 `submit-winget` 用的 Actions Secret `WINGET_TOKEN`）、微软 CLA 签署说明，以及直接使用 `winget/` 下三份 YAML 向上游提 PR 的步骤。有 `WINGET_TOKEN` 时按顺序执行：`GET /user` 拿 `login`（校验字符集）和上游默认分支（取不到回退 `master`）→ 上游已有 `winget_target_dir(base)` 目录（HTTP 200 跳过，404 继续）直接跳过 → 查 `state=all` 并严格筛 `state == "open"` 且 `head.label` 等于 `<login>:kiana-<版本>` 的已开 PR（有则复用其链接并退出 0）→ fork `microsoft/winget-pkgs`（fork 不存在才 `POST /forks` 并轮询仓库与默认分支 ref，最多 10 次、每次间隔 2 秒；已存在同名仓库时必须 `fork == True` 且 `parent.full_name == "microsoft/winget-pkgs"`，否则拒绝向该仓库推送）→ 读上游默认分支 head commit 的 tree 作为 `base_tree`、`parents=[upstream_head]`，用共享的 `_write_git_commit` 在 fork 的 `kiana-<版本>` 主题分支提交（主题分支不存在时 `create_ref=True`、`force=False`；只有更新 fork 上已存在的自己的 `kiana-<版本>` 主题分支才传 `force=True`）。`POST /pulls` 最多只尝试一次（`POST` 本身绝不重试，防止 5xx 实际已建 PR 造成重复 PR）；失败后重新查 `state=all` 并严格筛 `open` 同 head PR，查到就复用并返回 0，查不到或任何 API/分支准备失败只发 `::warning::`（Token 脱敏、原始错误详情限 600 字符，手动指引与 compare 链接完整不截断）并写入 `GITHUB_STEP_SUMMARY`，返回 0。

自包含下载引导页 [docs/download.html](../download.html) 存放在仓库里，不托管到 GitHub Pages、不改仓库默认分支 `master`、不加载任何外部脚本、样式、字体或图片，也不伪造 Kiana IDE 截图（仓库现有桌面截图是 Web 工作台）。它的静态下载按钮指向 `releases/latest`（不能写成 `releases/latest/download/kiana-...`，因为带版本号的归档名拼在 `latest/download/` 下会跳到不存在的 `latest` tag 而 404），联网且未触发 GitHub API 匿名限流时再由原生 JS 请求一次 `https://api.github.com/repos/shirosoralumie648/kiana/releases/latest`（8 秒 `AbortController` 超时、只校验 `https://github.com/` 前缀和精确文件名、只写 `textContent`/`setAttribute`），把按钮升级为精确文件直链；失败时保留静态按钮和中文说明。页面脚本加载时同步读取 `navigator.userAgent` / `navigator.platform`（Mac 上辅助参考 `navigator.userAgentData.architecture`；Safari/Firefox 只报 `MacIntel` 时默认按 Apple Silicon `macos-aarch64` 推荐并在提示里说明 Intel Mac 改选方法，Windows 推荐 `windows-x86_64`，其余默认 `linux-x86_64`），给对应的 `data-asset-kind="archive"` 按钮加唯一 `.primary` 样式类和 `aria-current="true"`（不等 fetch 返回），同步写入 `#recommended-install` 一行安装命令（POSIX `curl ... install.sh | bash` 或 Windows 下载到临时 `.ps1` 后执行的 PowerShell 单行命令；Windows 单行命令把子进程脚本用单引号字面量传给 `-Command` 并转义内部单引号，避免调用方 PowerShell 在启动子进程前提前展开 `$p` / `$env:TEMP`）并给第 3 节对应的 `<pre>` 加推荐框线；`.primary` 不随 fetch 成败改变。页头有 `<nav aria-label="本页目录">` 跳转到全部 9 个 `<section>` 锚点；复制按钮逐个闭包绑定，优先 `navigator.clipboard.writeText`，无剪贴板权限或 reject 时用临时 `textarea` + `execCommand("copy") === true` 判定兜底并 `finally` 移除临时节点，只有真正成功才显示「已复制」，失败显示「复制失败，请手动选中命令复制」，两种情况都把焦点恢复到按钮并用一个可清理的 1500ms 定时器还原原始按钮文字。从 GitHub 网页或 Raw 链接访问时（仓库未开 Pages，`raw.githubusercontent.com` 返回 `text/plain` 且带 `x-content-type-options: nosniff`），页头、第 9 节、`README.md`、`desktop/README.md`、`user/getting-started.md`、`user/ide.md`、`user/kiana-ide.md` 都在链接处提示先保存到本地：Raw 页 `Ctrl+S`（macOS `Cmd+S`）另存为 `kiana-download.html`（保留 `.html` 后缀）或 `Code → Download ZIP` 解压后再双击打开，页内也给出 `curl ... -o kiana-download.html` 下载块。IDE 产物查询命令统一用受支持的仓库级端点 `gh api --paginate 'repos/shirosoralumie648/kiana/actions/artifacts?per_page=100' --jq ...`（GitHub REST API 只有 `actions/artifacts` 与 `actions/runs/{run_id}/artifacts`，没有工作流级 artifacts 端点），按 `startswith("kiana-ide-package-")` 前缀和 `expired` 过滤并拉全分页，同时输出 `workflow_run.head_branch`、短 `head_sha` 与 run ID 供核对，避免全仓库其他工作流新 artifact 过多把没过期的 `kiana-ide-package-*` 挤出前面几页（`package` 任务受 `needs.changes.outputs.full == 'true'` 门控，`kiana-ide-ui-*` 上传带 `if: always()`）。页面内说明三种本地打开方式（双击 / `open` / `xdg-open` 走 `file://`、仓库根目录 `python3 -m http.server 8000` 后开 `http://127.0.0.1:8000/docs/download.html`、单文件拷走打开）、`raw.githubusercontent.com` 返回 `text/plain` 供 Scoop 直接读取所以不受浏览器 CORS 影响，以及 IDE 三种替代获取方式（Release 若附带的 `kiana-ide-{版本}-...`、分支构建的 `kiana-ide-package-<平台>` Actions artifact（默认保留期，GitHub 默认 90 天；界面截图 `kiana-ide-ui-` 设了 `retention-days: 7` 只留 7 天，用 `gh api` 查 `expires_at` 与 `gh run download` 下载）、自行构建）。注意 `ide.yml` 自身没有 `workflow_dispatch`（触发器是 `dev`/`release/**` push、PR 和 `workflow_call`），带 `workflow_dispatch` 与 `publish` 输入项的是 `release.yml`。

安装侧契约（`README.md`、[首次上手](user/getting-started.md) 与 [下载引导页](../download.html) 三处一致）：

- Homebrew（`packages` 分支首次播种后可用）不用 `brew install --formula <URL>`（Homebrew `formulary.rb` 已拒绝通过 URL 加载 formula），而是运行统一的预配置 tap 子 shell 块（`README.md`、`getting-started.md` 与 `download.html` 逐字一致，测试锁死三处相同并对真实 git 仓库跑行为测试）：把 `https://github.com/shirosoralumie648/kiana.git` 的 `packages` 分支克隆到 `$(brew --repository)/Library/Taps/shirosoralumie648/homebrew-kiana`（新克隆用 `--branch packages --single-branch`）；若 `$TAP_DIR` 已存在，必须同时满足 `git rev-parse --git-dir` 可用、`git rev-parse --verify HEAD` 有有效提交、`--show-toplevel` 物理路径等于 `$TAP_DIR` 的物理路径、且 `--git-dir` 等于 `--git-common-dir`（排除残缺 `.git` 目录与 git worktree 的 `.git` 链接文件），才原地复用——复用时把 `origin` URL 指回上游、写入 `+refs/heads/packages:refs/remotes/origin/packages` 抓取 refspec（兼容先前只抓 `master` 或 `--single-branch packages` 的仓库）、`git fetch` 后 `checkout -B packages refs/remotes/origin/packages` 并设置上游跟踪。切分支失败或不满足复用条件时，用 `mv` 把整个原路径移到同级唯一的 `$TAP_DIR.backup.<时间戳>.<PID>`（重名循环追加 `.1`，绝不嵌套进已有备份），块内永不执行 `rm -rf`，也不用 Homebrew 的 untap 子命令；备份留在磁盘上供用户核对后自行删除具体路径。随后固定 `origin/HEAD` 为 `refs/remotes/origin/packages` 并执行 `git remote set-head origin packages`（禁止用 `--auto` 让它去探测默认分支 `master`，否则 `brew update` 的 `fetch` + `reset --hard refs/remotes/origin/HEAD` 会退回 `master` 种子）。`brew trust --tap https://github.com/shirosoralumie648/kiana` 失败只打印提示不中断（兼容无该子命令的旧 Homebrew），最后按是否已安装执行 `brew upgrade shirosoralumie648/kiana/kiana` 或 `brew install shirosoralumie648/kiana/kiana`。所有 git/安装关键步骤显式 `|| exit 1`（不依赖子 shell 在 `if`/`||` 条件里会被禁用的 `set -e`）：远端 `packages` 不存在或 fetch 失败时非零退出，绝不执行 `brew install`/`brew upgrade`。
- Scoop（`packages` 分支首次播种后可用）官方桶默认分支固定是仓库默认分支，因此推荐用 URL 直接安装（Scoop 会把来源 URL 写进该应用的 `install.json`，`scoop update kiana` 会按这个 URL 重新拉取清单与归档）：
  `scoop install https://raw.githubusercontent.com/shirosoralumie648/kiana/packages/bucket/kiana.json`
  升级**只**执行 `scoop update kiana`：上游 `scoop-install.ps1` 对已安装的 URL 应用（未指定 `@版本`）只打印 `'kiana' (<版本>) is already installed. Use 'scoop update kiana' to install a new version.` 警告并 `exit 0`，不下载新清单、不改版本；`scoop-update.ps1` 才会读取 `install.json` 里的 URL 更新。若 `scoop update kiana` 报错，排查 `packages` 分支是否已播种（URL 是否 404）与网络，不要退回重跑安装命令。注意两点上游行为：不要用 `scoop bucket add kiana .../tree/packages/bucket`——Scoop 的 `add_bucket` 只做 `git clone <repo>`，不认 `tree/packages` 子路径；即便克隆仓库 URL，它克隆的也是默认分支 `master` 而不是 `packages` 分支，而且不允许同一 git 远端 URL 再加第二个 bucket。

```powershell
scoop install https://raw.githubusercontent.com/shirosoralumie648/kiana/packages/bucket/kiana.json
```

## 自动发布功能版

功能版用 `minor`（如 v0.2.0），补丁版用 `patch`（如 v0.2.1）。[`auto_release.py`](../../scripts/auto_release.py) 已开启自动公开（`PUBLISH = True`）。合入 `dev` 后，只有同一提交的完整检查和候选包验证都通过，工作流才会快进 `master`、打标签并公开附件。

v0.2.0 合入前，先用默认服务地址走通设备登录，核对仓库变量 `KIANA_DEFAULT_CLOUD_ORIGIN` 和 `KIANA_CATALOG_PUBLIC_KEY`。在待发布提交上运行 `CATALOG_ORIGIN="$KIANA_DEFAULT_CLOUD_ORIGIN" CATALOG_PUBLIC_KEY="$KIANA_CATALOG_PUBLIC_KEY" python3 -B scripts/catalog_refresh/tool.py release`，确认线上签名清单的版本、长度和摘要与随包目录一致。未设置公钥时脚本只检查随包目录，仍需单独完成线上验证。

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
| 3. 更新 `master` | 再核对一次检查结果，只前进，不强推。目录数据有变化时另行触发模型目录工作流 | 不打标签 |
| 4. 发布 | 打标签，复用刚验证过的文件，生成构建证明后公开 | 保留草稿，可以重跑失败的任务 |

发布前运行 `python3 -B scripts/live_models.py release-checklist`，核对[真模型渠道通过表](12-validation.md#真模型测试与回放)里每个渠道最后一次通过日期；没有记录或超过 90 天的渠道按“没测”处理。

任何一步失败，会开一条带 `release-failed` 标签的 issue，写明停在哪里，发布成功后自动关闭。

- **没排到机器**：GitHub 的 macOS 机器常常不够，任务一步没跑就被取消。这种会自动重跑，最多跑 4 次，PR 和 `dev` 上也一样。真正失败的任务不会自动重跑。
- **排队**：一次只发一个，旧版本先发。上次最慢的 Intel Mac 用了 3 小时 47 分。
- **大版本不会自动发**：第一位数字变了就停下，等用户确认后走下面的步骤。
- **先看会发什么**：`python3 scripts/auto_release.py next --plan`，只查看，不改任何东西。
- 要暂时只构建和验证候选包，可以将 `PUBLISH` 设为 `False` 并合进 `dev`。若候选包验证成功却未找到标签，请按脚本给出的链接检查发布记录，不要移动现有标签。
- **工作流文件以 `master` 为准**：GitHub 只用 `master` 上的 `release-auto.yml`，改了它要等下次发布才生效。脚本用 `dev` 上的。
- **分支保护**：给 `master` 只开“禁止删除”和“禁止强推”。如果还要求必须经过 PR，自动更新会被拦下。

## 发布大版本

用户决定发大版本后才开始。先从 `master` 拉出 `release/v1.0.0`，只修问题，用 `python3 scripts/release.py bump major` 改版本号。要先给人试用时，在更新日志里加一节 `[1.0.0-rc.1]`，对验证通过的提交打 `v1.0.0-rc.1` 标签。试用版不会成为默认下载。

正式发布前，先把发布分支合回 `dev`，再把 `master` 前进到这个提交，见[分支](10-engineering-operations.md#分支)。自动发布停用或出问题时，功能版也可以按这些步骤手动发。

维护者在仓库根目录操作。下面使用 `v0.1.0` 演示命名，发布新版本时改用尚未占用的版本号。不要移动或重建已公开的标签。

1. **检查提交。** 先合入要发行的功能，用 `release.py bump` 更新版本和变更记录，再更新当前安装示例和本页平台表。用 Python 3.11 以上版本检查。修正锁文件差异并提交，确保没有未跟踪的构建输入或未提交的修复。发布前运行 `python3 -B scripts/live_models.py release-checklist`，核对[真模型渠道通过表](12-validation.md#真模型测试与回放)里每个渠道最后一次通过日期；没有记录或超过 90 天的渠道按“没测”处理。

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

[`deny.toml`](../../deny.toml) 的 `[bans]` 把 `multiple-versions` 设为 `deny`：新增依赖带入重复版本时，`supply-chain-audit` 会失败并打印依赖链。当前的重复版本以精确版本列在 `[bans] skip` / `skip-tree` 例外里，每条 `reason` 写明带入方；上游升级去掉重复版本后，`cargo deny check bans` 会提示未匹配的例外，届时删掉对应条目。

## Headless 明确拒答

`json` 与 `stream-json` 的终态在模型明确拒答时报告失败，并以可选 `content_blocks` 按顺序提供 `kind`（`text` 或 `refusal`）和 `text`，保留正文与拒答的边界；`text` 是展示文本，可能含拒答前缀；未拒答时维持既有载荷。停止原因仍保留上游原因，旧 JSON 客户端可忽略新增字段；Rust 源码中直接构造 `ResultObject` 的 struct literal 需要补充该字段。当前调用未产生 assistant 时不沿用上一轮的拒答和文本。内建会话从本次完成事件读取消息；旧的自定义宿主若未实现本轮消息接口，只在同一会话的旧消息前缀不变时识别追加消息，若调用中改写或压缩历史，无法确认本次消息时终态返回失败且文本为空。

## Rust 扩展的工具输入（#1167）

`kiana_ext_api::tool_types` 里的内置工具输入和 `ReplaceEdit` 用 `extra` 保留其余参数。它们在 JSON 里仍按原名放在同一层，JS 扩展可以直接读写 `event.input.workdir` 等字段。Rust 代码用完整结构体字面量构造这些输入时，需补 `..Default::default()`，替换文本也可用 `ReplaceEdit::new(old, new)`。旧版能读取原有字段，经过旧版扩展回调时仍可能丢失新增参数。

## 兼容性责任矩阵

| 数据或接口 | 兼容性所有者 | 升级要求 |
| --- | --- | --- |
| Headless `stream-json` | `kiana-protocol`、`kiana-server` 与三个 SDK | 协商协议版本；同步 schema、生成类型、客户端解码和兼容测试 |
| 本机 IDE/Work 协议 | `kiana-session`、`kiana-server`、`kiana-host` 与 IDE 客户端 | 核对 `protocol/manifest.json`、操作映射、schema 版本和能力协商 |
| 用户设置 | `kiana-config` | 新字段要有默认、验证、迁移和诊断行为；检查 `schemas/settings.schema.json` |
| 会话与 Work 持久化 | `kiana-session-core`、`kiana-session` | 识别读写两端、旧数据版本、迁移失败及崩溃恢复语义 |
| 独立工作台数据 | `kiana-session` | v0.2.0 可读[项目组合 v1 到 v13](#personal-pm-本地数据兼容)，查看清单不改写档案。团队 v1 和 v2 独立存储，PMP 规划及模型简报使用 v2。降级前保留备份。会话的问答索引缺失只影响自动选取历史 |
| 本机工作台网页 | `kiana-server`、`kiana-coding-agent` | 页面和 Host 随同一可执行文件更新。独立回环监听，临时链接，项目接单、个人设置分别在启动时授权。没有并入通用 daemon 或远程协议 |
| SDK 公共 API | `crates/kiana-sdk/`、`sdks/python/`、`sdks/typescript/` | 三语言语义与错误类型保持可比，分别更新版本与发布说明 |
| Codex TUI 上游 | `scripts/build_codex_ui.py` 与固定 `third_party/codex/REVISION` | 更新 pin 后重新核对构建补丁、协议边界、许可证和各平台产物 |
| Kiana IDE | `ide/`、`kiana-desktop-core` | [四平台 IDE 工作流](#kiana-ide-的构建与发布) 生成安装包与校验文件。核对原生模块、平台依赖和已安装窗口，见[安装说明](user/kiana-ide.md) |
| VS Code 扩展 | `desktop/` | 校验命令入口、受信工作区要求、配置项和 VSIX 内容 |

Manifest 的当前兼容声明包括 IDE daemon API `v1`、headless `1.x` 和协议 schema `3`。代码支持的实际协议范围应以 schema、manifest 和版本协商逻辑为准；不要仅修改发布 manifest 来宣称兼容。

### 审批提醒核对协议

到点核对使用独立只读消息，绑定任务、请求、审批实例和一次性查询编号；只有执行设备即时确认仍待决才能提醒。旧设备、断线、超时及无法核对均为未知，查询不产生审批决定。旧设备忽略新消息，不改变原有审批协议。

Work 中继把查询放在既有 `stream_chunk` 的 `content` 中：`approval_presence_query` 包含 `probeId`、`requestId`、`instanceId`，外层 `taskId` 标识工单；执行端以相同四项返回 `approval_presence_result`，其 `presence` 为 `pending`、`not_pending` 或 `unknown`。查询不携带决定或理由。账号只接受发给原执行设备、同一连接且未超时的查询对应回复；重连、超时、未实现查询的旧端和无法核对都按未知处理。旧执行端的 Work 消息解码器不认识此类型，现有执行循环忽略无法解码的内容，不会将它当作决定；旧中继无法转发此新类型时也不能得出待决结论。上述旧端行为仍须在组合版本的互操作测试中核实。

本次消息属于账号中继内部 Work 流，不是 headless `stream-json`：Python 与 TypeScript SDK 的公开入口仅封装后者；Rust SDK 的 `mesh` 导出 peer 帧及策略，不导出账号 relay 的 Work 消息。当前三个 SDK 均无此消息的生成或解码器，现有公开 API 无对应类型可同步；若以后暴露账号中继，应同步三种语言的类型和兼容测试。这是适用性检查，不替代仓库 R08 要求的最终协议与 SDK 独立核对。
