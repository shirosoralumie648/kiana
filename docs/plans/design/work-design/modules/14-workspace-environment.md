# 14 工作区锚点、隔离与环境（Workspace & Environment）

- 状态：设计裁决（本文档只做设计；不声称已实现）
- 定位：为 Work / Run / 事实 / 证据 / 验收提供**可复算的工作区版本戳**，并提供产生该版本戳的隔离与环境边界。
- 一句话：工作区锚点不是 `git commit` 的别名，而是对一组**显式声明输入**做内容寻址的版本戳；隔离与环境决定这个版本戳在什么边界内成立、能否重现。
- 与其他文档的关系：`05-pm-orchestrator` 的 `RevisionRef`、`12-context-compiler` 的 `work_revision`、`07-worker-delegation` 的 `applicable_revision` 都消费本模块产出的戳；本模块不判定事实是否仍然成立。

## 职责与边界

| | 内容 |
|---|---|
| 负责 | 计算 `WorkspaceRevision`：每个 root 的 HEAD/索引/工作区内容、未提交修改、untracked、显式声明的 ignored 输入、子模块 gitlink、嵌套仓库、符号链接、搜索范围、行为配置、工具链/依赖锁文件、环境身份。 |
| 负责 | 低成本变更检测：watcher 只作提示；stat/lstat 探测；在事实产生、证据落盘、验收、恢复、检查点、合并等边界做内容级核验；记录扫描覆盖度，覆盖不全时返回 `Unknown` 而不是 `Clean`。 |
| 负责 | 写隔离：Shared / worktree / CowClone（reflink 或 overlayfs）/ 全量复制 / bwrap / Landlock / 容器 / 微虚拟机 / 远程机器的能力探测、租约、单写者、合并与回收。 |
| 负责 | 多 root / 多仓库 / 子模块 / 符号链接的归属与逐 root 版本；不伪造一个全局 git commit。 |
| 负责 | 环境身份：镜像 digest、锁文件、工具链、OS/内核、环境变量白名单、网络策略、挂载/可写根、隔离后端、浏览器/远程机器身份；把身份绑定到证据与验收。 |
| 负责 | 依赖安装阶段（setup phase）、网络默认拒绝与出站代理、密钥注入与不落明文、产物内容寻址存储、配额、保留与孤儿回收、失败现场保留。 |
| 不负责 | 语义失效与事实图（`fact-version-graph`）：本模块只发变更事件和版本戳；哪些事实失效、是否重查由事实层按依赖判定。 |
| 不负责 | 验收判定（`acceptance-gate`）：本模块提供绑定信息与不一致证据；`Accepted` 只能由验收门写。 |
| 不负责 | 审批（`approval-center`）：网络、密钥、外网、保留延长等升级请求走审批；本模块执行已批准策略。 |
| 不负责 | 调度（`work-scheduler`）：本模块报告容量、后端可用性、排队与配额状态，不决定谁先跑。 |
| 不负责 | 沙箱内进程的具体执行细节（`kiana-sandbox` 的 spawn/relay/Landlock 实现）；本模块产出策略与租约，执行层落地并回报。 |

**本模块的硬不变量**

| ID | 不变量 |
|---|---|
| W1 | 任何对外返回的 `WorkspaceRevision` 都必须是内容核验的（`coverage.verified=true`），否则必须置 `coverage.verified=false` 并列出 `gaps`，不得伪装成干净版本。 |
| W2 | 版本戳不得包含时间戳、扫描耗时、临时路径等非语义输入；同一内容、同一环境、同一搜索范围必须得到同一 digest。 |
| W3 | 同一 root 同一时刻至多一个可写租约；只读引用可并发；合并只接受已提交变更或显式补丁，不直接共享可写目录。 |
| W4 | 证据/回执/验收绑定的是产生它们时的版本戳，而不是验收时的现场；验收现场不一致必须 `Unverified`。 |
| W5 | 环境身份用 digest，不用镜像 tag/版本字符串；tag 改变但 digest 相同不构成环境变化，digest 改变必须重验。 |
| W6 | 密钥明文不进入 Worker 的环境变量、argv、工作区、上下文、日志、证据或产物；只允许在已授权的出站边界被替换。 |
| W7 | 删除/回收不得删除被验收记录、Current 事实、活动租约或显式 pin 引用的对象；删除必须留审计事件。 |

## 用户原始想法与扩展（标明哪些是用户提的、哪些是调研新增）

| ID | 内容 | 来源 | 归属 |
|---|---|---|---|
| U1 | Git commit 只适合冻结已提交版本；未提交内容、新文件、搜索范围、配置、环境也要参与核对 | 总览 L49；对话 L652 | 用户提出 |
| U2 | 回执 = 结论 + 证据定位 + 适用版本 + 未知项；证据定位在文件改动后不能假装仍有效 | 总览 L42；对话 L650–652 | 用户提出 |
| U3 | 提交不等于接受；验收要绑定实际受检产物、运行身份与环境；组合工作要在组合版本上验收 | 总览 L50 | 用户提出 |
| U4 | 并发 Worker 共用一个工作区是明确风险；恢复/回滚不能忽略仍在运行的 Worker | 对话 L531 | 用户提出 |
| U5 | Verifier 应使用受保护测试源（基线版本或只读快照），避免 Workers 改测试自证 | 对话 L650 | 用户提出 |
| U6 | 同一 Work 单一可写 owner；引用只读；fork 默认复制成新 Work | 总览 §4；Work Domain Model | 用户提出（历史 V1.1 裁决） |
| U7 | 查不到就标未知；变动只使相关事实失效，不能只删旧上下文 | 总览 L49 | 用户提出（事实层原则） |
| U8 | 同一仓库让多个 Agent 并行、Git 隔离修改，独立 worktree、不可变审计批次、串行集成；这是实践线，不自动等于产品规格 | 总览 L29 | 用户提出（实践，不直接入产品） |
| V1 | `git:<sha>+dirty` 把所有脏状态折叠成同一字符串，不能作为版本锚点 | `work_lifecycle.rs:626-653` [3] | 调研新增（现状反例） |
| V2 | 影子基线仓库（ghost repo）用版本文件、锁和隔离 gix 打开，能在非 git 目录提供内容快照 | Codex `baseline.rs` [18] | 调研新增 |
| V3 | 内部 git 命令必须禁用仓库自选的 fsmonitor 可执行 helper，否则仓库配置能执行任意程序 | Codex `fsmonitor.rs` [25]；Kiana checkpoint `[10]` | 调研新增 |
| V4 | watcher 只能当提示：inotify 有队列溢出和事件丢失；git 的 stat 缓存有 racy-clean 窗口 | inotify(7) [35]；git-update-index [58] | 调研新增 |
| V5 | worktree 便宜但不是通用隔离：共享对象库/配置，子模块支持有限，prune/remove 语义需区分 | git-worktree [33] | 调研新增 |
| V6 | overlayfs 的 copy-up 白盒/whiteout/opaque 语义可表达写差异；ext4 默认不支持 reflink，`cp --reflink=always` 会失败 | overlayfs [36] | 调研新增 |
| V7 | 容器共享宿主内核，不能当恶意代码的安全边界；微虚拟机才分离内核 | qwen-code 设计 [24]；Docker 安全文档 [46]；runc CVE [45]；Firecracker [37] | 调研新增 |
| V8 | 出站代理必须在授权目的地之后才替换密钥；DNS 解析后要按 IP 再检查，防 rebinding | Codex `secret_substitution.rs`/`credential_broker.rs` [21]；`connect_policy.rs` [22]；ClaudeCode `ssrfGuard.ts` [23] | 调研新增 |
| V9 | 环境身份应是镜像 digest + 锁文件 + 工具链 + 环境白名单 + 网络策略等元组，而不是 tag | 可复现构建定义 [40]；in-toto [41]；Codex cloud 环境（修正）[49] | 调研新增 |
| V10 | 产物 CAS + “最后写 commit marker” + 按 Work 可达性 GC + 显式 pin，能兼顾崩溃一致性与回收 | Inspect AI checkpointing [54]；Nix GC roots [39]；FastCDC [42]；去重研究 [43] | 调研新增 |
| V11 | 事实需要三态有效性与“离开时的版本”；模型不会自己发现观察过期 | Concord（修正）[28]；TRACE（修正）[29]；When Retrieval Hurts（修正）[31] | 调研新增 |
| V12 | 多 Agent 并行收益依任务结构和协调开销而变，不稳定占优；不能把“隔离越多越好”当默认 | Agent Scaling [32] | 调研新增 |
| V13 | 每 Agent 独立工作区与预热池可降低切换成本，但必须解决回收与残余状态 | AgentScope workspace manager [56]；E2B snapshots [55] | 调研新增 |
| V14 | “‘有没有变’的脏位探测很便宜，但粒度不足，不能替代内容级版本” | OSWorld dirty-bit（修正）[53] | 调研新增 |
| V15 | 不注册依赖的增量系统会给出错误结果；版本戳必须显式列出输入，不能假设工具/模型自己知道全部依赖 | Bazel Skyframe（修正）[26]；Build Systems à la Carte（修正）[27] | 调研新增 |

## 业界与开源怎么做（对比表）

| 项目 / 机制 | 具体做法（locator） | 可借鉴 | 不适用 / 边界 |
|---|---|---|---|
| Codex 工作区基线 | `ensure_git_baseline_repository` / `reset_git_repository`，带锁、版本文件、隔离 gix 打开（`reference_project/codex/codex-rs/git-utils/src/baseline.rs:78-104`）[18] | 非 git 目录也能有内容快照；版本文件防旧库误用；跨进程锁 | 影子仓库自身也是 git，仍需禁用仓库配置/hook；不能把共享 `.git` 当隔离边界 |
| Codex 状态探测 | `git status --porcelain=v2 --branch --no-ahead-behind --ignore-submodules=dirty`（`status.rs:60-70`）[19] | 稳定解析、忽略子模块内部脏、把子模块指针变化留给单独字段 | 只是提示；`--ignore-submodules=dirty` 会漏掉子模块内部输入，必须单独声明 |
| Codex fsmonitor 策略 | 覆盖 `core.fsmonitor`，只有布尔 true 才保留 Git 内建 daemon，禁止仓库选可执行 helper（`fsmonitor.rs:1-26`）[25] | 内部 git 的最小安全配置；可显式选择内建加速 | 内建 daemon 也可能漏事件/陈旧；仍要边界核验 |
| Claude Code worktree | `validateWorktreeSlug` 限制长度；`symlinkDirectories` 共享依赖并做路径穿越检查（`ClaudeCode/src/utils/worktree.ts:60-115`）[20] | worktree + 共享 node_modules 降低成本；slug/路径校验 | worktree 共享对象库/配置；符号链接共享可写依赖会引入跨 Worker 干扰，只能共享只读/可重建依赖 |
| Codex 网络代理与凭据 | 目的地授权后才做有界字节替换（`network-proxy/src/secret_substitution.rs:1-4`）；broker 环境变量只放占位/dummy（`credential_broker.rs`）[21]；连接策略区分“解析出的私有地址”与“显式允许的本地目标”（`connect_policy.rs:334-378,466-475`）[22] | 代理侧持有明文；Worker 只见 handle；DNS 解析后按 IP 校验；允许本地目标需显式授权 | 代理是新的攻击面；TLS MITM 与 CA 安装需额外信任管理；非 HTTP 协议需另走 credential helper/远程执行 |
| Claude Code SSRF guard | 阻止 0/8、10/8、100.64/10、169.254/16、172.16/12、192.168/16、fc00::/7、fe80::/10；环回按本地开发策略放行（`utils/hooks/ssrfGuard.ts:1-60`）[23] | 完整私有/链路本地/CGNAT 清单；映射 IPv4 也要查 | 环回放行是 hook 的局部策略，不能用于 Worker 出站；否则可打宿主本地服务 |
| qwen-code 分层 microVM | PR 代码可控制构建、依赖、测试、网络与 guest root；bwrap `--ro-bind / /` 仍让宿主文件可读；网络策略必须在 VM 外（`reference_project/qwen-code/docs/design/2026-11-23-verify-pr-tiered-microvm.md`）[24] | 明确“信任分级决定残余风险，后端决定可宣称的隔离等级”；不自动回落到低等级 | microVM 运维成本高；本条是设计文档，不是已证性能结论 |
| Firecracker | 每 microVM 一个 Firecracker 进程，virtio-net、virtio-block、串行控制台；内存开销 <5 MB（NSDI'20，修正：论文不含 vsock）[37] | 强隔离的密度基础；快照/恢复可做预热池 | 需要 KVM/宿主能力；设备与 jailer 配置复杂；v1 不默认启用 |
| gVisor | 用户态内核拦截系统调用；性能案例显示最佳配置约 2.8×、host call 约 9×、Gofer 约 72×、tmpfs 约 216×/12× 于 runc（口径按调研修正）[38] | 可作为无 KVM 环境的折中强隔离 | 不是零成本；I/O 密集任务可能不可接受；兼容性需逐工具验证 |
| git worktree | 同一仓库多工作树；`git worktree remove` 删除，`prune` 只清陈旧记录；子模块支持有限（修正：文档无成本成比例声明）[33] | 单 git root 的默认隔离；对象库共享省磁盘 | 共享 `.git/config`/refs；不适合 superproject 多 checkout；并发 gc/prune 要串行化 |
| overlayfs | 写时复制、copy-up、whiteout/opaque；`metacopy` 只复制元数据有兼容代价（kernel docs）[36] | 非 git root 的写差异与快速回滚 | 需要 overlay 支持/权限；copy-up 首次写整文件；ext4 无 reflink；upper 目录增长需配额 |
| Nix GC roots | 显式 root 保持闭包可达；GC 按可达性回收 [39] | 产物/证据用“引用根”决定去留，避免 LRU 误删 | Nix store 语义不能直接套到工作区；需要为 Work/验收建显式 root |
| Inspect AI checkpoint | 采样/检查点落盘，使用 restic 快照与提交；恢复语义明确 [54] | “先写内容、最后写可见标记”的崩溃一致性；按样本/Work 隔离 | 不是工作区版本模型；restic 不解决内容 Merkle/环境身份 |
| E2B sandbox | 快照/恢复与从快照克隆环境 [55] | 预热池、环境快照、避免每次冷启动 | 云端服务依赖；快照包含的状态必须可审计；跨租户不能共享可写快照 |
| AgentScope workspace | 每 Agent 独立 workspace；预热池；显式清理 [56] | 每 Agent 隔离粒度与池化 | 池复用必须可证明清理；否则残余状态污染 |
| OSWorld | 用 dirty-bit 标记虚拟机状态是否被用过（修正：locator 未完整，资源常量 :57，`save_state` :212 为 NotImplemented）[53] | 低成本“是否可能变过”的提示 | 只到“可能变过”，不能给出内容版本；不能支撑验收 |
| SWE-bench | 每个实例独立镜像 + 运行时注入测试资产 | 环境镜像化；测试资产与待测代码分离 | 依赖 Docker/镜像分发；不是通用本地工作区方案 |
| GitHub Copilot coding agent firewall | 默认拒绝 + 可配置域名 allowlist；包管理器预设 [52] | 默认拒绝、按生态给预设、可审计 | 托管服务实现；本地代理需自己防绕过 |
| Claude Code cloud environments | 云端环境与本地分离，环境配置/网络策略独立 [50] | 环境配置显式化；本地/远程身份分开 | 云端行为不能直接复制到本地 |
| Claude Code web upload | 上传时排除敏感文件、拒绝异常 git 布局（修正：仅 macOS/Linux/WSL 适用，Native Windows 不同）[51] | 上传/导出前做敏感文件与布局检查 | 平台差异必须写清，不能当跨平台保证 |
| Codex Cloud environments | 旧页描述容器缓存/镜像；现行为改为 VM/workspace，已保存 VM 状态可恢复 ≤7 天（修正：12h 缓存、universal image、setup-only secrets 已过时）[49] | 环境配置、密钥、网络、setup 阶段分离；VM 快照身份 | 不要把旧页数字当现行行为；托管语义不可照搬 |
| Bazel Skyframe | 声明依赖、局部失效与重算；未注册依赖会导致错误增量构建（修正：文档无 “unsafe” 表述）[26] | 显式依赖图、early cutoff、最小重算 | 不能假设模型/工具会主动列全依赖；版本戳必须强制声明 |
| Build Systems à la Carte | 把构建系统拆成 **scheduler + rebuilder**；early cutoff、minimality、verifying/constructive trace（修正：不是 scheduler+executor）[27] | 变更检测与重算分离；early cutoff 需要内容等价判断 | 构建系统假设依赖可由规则枚举；Agent 工作区依赖更开放，需要声明+保守 unknown |
| 可复现构建 | 可复现 = 从相同源码与**全部构建依赖**可得到逐字节相同产物，独立于环境（修正：不是“同源码+同环境”）[40] | 环境身份必须包含依赖与工具链；产物 digest 是验收素材 | 完全可复现对多数项目不现实；要标 `reproducible=false` 并约束验收 |
| in-toto | 用签名的 link 元数据记录材料、命令与产物 [41] | 证据/验收绑定材料与产物 digest；供应链可审计 | 本地单用户不必全套签名；但字段模型可借鉴 |
| Concord / TRACE | Concord 受控实验支持“文件改变后旧工具观察需要更新”，oracle 可恢复 40/40；TRACE 把记忆有效性治理显式化（两条均按修正后的标题与结论）[28][29] | 证据必须带适用版本；旧观察不能静默当当前 | 都不能证明“只失效相关事实”可自动完成；本模块不判定语义失效 |
| TVCache | 以完整历史为缓存键，避免只按最近状态命中 [30] | 版本戳应覆盖历史输入，而不是只看最新 mtime | 缓存策略不是版本模型；仍需内容核验 |
| When Retrieval Hurts | 旧代码片段会伤害补全；无检索也仅 1/17 通过（修正：不是“模型只是在复制旧片段”）[31] | 旧证据/旧上下文不能直接重用 | 不能推出“禁用检索即可”；要按版本筛选并显式 unknown |
| 多 Agent 扩展 | 并行收益从 +80.8% 到 −70.0% 依任务结构/协调开销而变 [32] | 隔离与并行要按任务验证，不默认越多越好 | 没有“编码/终端任务上稳定占优”的结论 |
| FastCDC / 去重研究 | 内容定义分块用于大对象去重；实际去重率依数据 [42][43] | 大产物分块、断点续传、跨 Work 去重（需防侧信道） | 小文件分块开销大；不能把去重率当收益承诺 |

## 研究证据（支持 / 反面，分开列）

### 支持

| ID | 证据 | 对本模块的含义 |
|---|---|---|
| S1 | `git:<sha>+dirty` 把 HEAD 相同但任意未提交状态折叠为同一字符串；验收现场才现算（[3][4]） | 必须内容寻址到逐路径；必须在 Run 期间捕获而不是验收时现算 |
| S2 | Codex 影子基线用版本文件、锁、隔离 gix，能在非 git 目录冻结内容快照（[18]） | 非 git / 多 root 需要自己的内容存储，而不是要求用户先 git init |
| S3 | 内部 git 可被仓库配置的 fsmonitor helper 执行；Kiana checkpoint 已有禁用 hooks/fsmonitor/全局配置的先例（[25][10]） | 所有内部 git 统一 hardened wrapper；仓库配置/属性/hook 本身是输入 |
| S4 | worktree 共享对象库，创建成本低；Claude Code 用符号链接共享依赖（[33][20]） | 单 git root 默认 worktree；共享依赖只读/可重建，且路径校验 |
| S5 | inotify 有 `IN_Q_OVERFLOW`，事件可能丢失；git stat 缓存有 racy-clean（[35][58]） | watcher 只能提示；边界必须内容核验；溢出触发全扫 |
| S6 | overlayfs copy-up/whiteout/opaque 可表达写差异；ext4 无 reflink（[36]） | CowClone 先探测能力；不能假设 `reflink` 可用；不支持就全量复制或拒绝 |
| S7 | 容器共享宿主内核；runc 有容器逃逸 CVE；microVM 分离内核；bwrap `--ro-bind / /` 仍暴露宿主文件（[24][45][46][37][8]） | 隔离要分“防误写/防恶意”；不能把容器/ bwrap 宣称为安全边界；Work 隔离不应 ro-bind 整个 `/` |
| S8 | 出站代理在授权目的地后替换密钥；解析后按 IP 检查；元数据/私有/CGNAT/环回必须拒绝（[21][22][23]） | 默认拒绝 + 代理 + IP pin；metadata 永远拒绝；本地服务默认拒绝 |
| S9 | 凭据 broker 让 Worker 只见 handle/dummy 环境变量（[21]） | 密钥不落 Worker 环境/文件；替换只在代理或宿主 helper |
| S10 | 产物 CAS、最后写 commit marker、可达性 GC、pin 是成熟模式（[54][39][42][43]） | 证据与产物分层；不可变 manifest；按 Work 根回收；失败现场显式保留 |
| S11 | 可复现构建要求包含全部构建依赖与环境独立；in-toto 记录材料/命令/产物（[40][41]） | `EnvironmentIdentity` 必须覆盖镜像 digest、锁文件、工具链、网络/挂载；产物 digest 入证据 |
| S12 | 事实/观察需要适用版本；模型不会稳定地发现观察过期（[28][29][31]） | 版本戳随证据/回执走；事实层做三态；本模块提供 departure checkpoint |
| S13 | 每 Agent 独立 workspace 与预热池可降低切换成本（[56][55]） | 隔离粒度默认 per-Worker；池化必须有清理证明与配额 |
| S14 | 声明依赖与局部失效是正确增量的基础；未注册依赖会算错（[26][27]） | 扫描集合是显式声明、版本化的；未知输入必须显式 unknown |
| S15 | 多 Agent 并行收益不稳定（[32]） | 不把“更多隔离/更多并行”作为默认；按任务评测 |

### 反面

| ID | 反面证据 | 应对 |
|---|---|---|
| N1 | 大仓库全量内容哈希成本高；每轮全扫不可接受（[58][35]） | 三级扫描；只在边界全量；opaque 依赖目录与大于上限文件显式降级/Unknown；记录耗时与覆盖 |
| N2 | watcher 无法保证完整性：溢出、重启、网络文件系统无 inotify（[35]） | 不承诺实时；承诺边界正确；关键点 1s 轮询、冷源 30min、溢出/网络 FS 全扫 |
| N3 | worktree 共享 config/refs/对象库；子模块支持有限；prune/remove 语义易错（[33]） | 单 git root 才默认；共享配置做只读/隔离配置；子模块单独 root；gc 串行；remove 用专用命令 |
| N4 | ext4 无 reflink；overlay 需权限；首次写整文件 copy-up；磁盘可能爆（[36]） | 能力探测；全量复制前测容量；配额与预检；不支持时明确拒绝而非静默共享 |
| N5 | 容器不是安全边界；gVisor 有性能代价；microVM 运维复杂（[45][46][38][37]） | 分级诚实标注；恶意代码必须 L3 或拒绝；没有后端不自动降级 |
| N6 | 代理可被不合作的进程绕过；只查域名会被 DNS rebinding 绕过；允许环回可打宿主服务（[22][23]） | netns 阻断直连；解析后按 IP 检查并 pin；环回/私有默认拒绝；显式本地绑定审批 |
| N7 | 环境变量/argv 可经 `/proc` 泄露；日志脱敏易错（Codecov 2021 与 tj-actions 事件）[48] | 明文不进环境/argv；broker 替换；DLP/金丝雀 fail-closed；`secret_exposure_suspected` 阻断验收 |
| N8 | 环境身份无法覆盖可变外部服务；构建存在时间戳/顺序/网络非确定性（[40]） | 标 `reproducible=false`；验收要求同一 VM 快照或现场探针；关键依赖用 digest |
| N9 | GC 可能删掉证据、崩溃窗口产生孤儿、加密密钥丢失导致不可读（[54][39]） | 引用根 + 宽限 + 先写 manifest 后提交标记；证据叶永久保留；密钥托管/导出 |
| N10 | 版本变化不等于语义失效；模型不会自动发现过期（[28][29]） | 本模块只发 `WorkspaceChangeEvent`；事实层按依赖判定；无法判定标 `Unknown` |
| N11 | 多 Agent 并行不总更快，隔离会增加复制/合并成本（[32][20]） | 默认单 Worker / 单 Work；并行需要评测与配额；合并串行 |
| N12 | 多 root/子模块/符号链接归属易混，父仓库与嵌套内容可能重复计数（[33][19]） | 每 root 独立 id；父仓库排除嵌套内容；子模块 gitlink 与递归 root 分开；外部符号链接需声明 |
| N13 | dirty-bit/stat 探测粒度不足（[53]） | 只作提示；边界内容核验 |
| N14 | 不同工具的搜索范围语义不同（.gitignore vs .ignore vs 内置过滤） | 声明式 `SearchScope` + 记录工具实际 scope digest；不一致标 `scope_mismatch` |
| N15 | 大二进制/LFS/生成文件使内容哈希预算失真（[43]） | 文件上限、opaque 目录、LFS 指针单独识别；需要时全量哈希并计费 |
| N16 | 可复现构建定义是“环境独立”，不是“同环境” | 环境身份与产物 digest 分开；不把“同机器通过”当可复现（[40]） |

## 设计决策（D1, D2...）

### D1 版本锚点 = 显式输入集的规范 Merkle 根，禁止 `+dirty`

**决策**：`WorkspaceRevision` 由以下部分组成，并用 `kiana-json` 规范化后做域分隔 SHA-256：

1. 每个 root 的 `RootRevision`：HEAD/引用、索引树、工作区内容 Merkle 根、untracked 内容根、显式 ignored 输入、子模块 gitlink/递归根、VCS 可执行输入（config/attributes/hooks/modules）；
2. `search_scope_digest`（root 集合、include/exclude、`.gitignore`/`.ignore` 快照、跟随符号链接策略、大小上限）；
3. `config_digest`（行为相关配置的显式 allowlist，见 D6）；
4. `environment_id`（见 D6）。

`+dirty` 仅可作为“需要重新核验”的提示，永不进入 digest。`WorkspaceRevisionId = sha256("kiana.workspace.revision.v1\0" || canonical_json)`；时间戳与扫描耗时作为 `RevisionObservation` 的旁路字段，不参与 digest。完整 `WorkspaceRevision` 含环境身份；只需要比较文件内容时使用 `RootRevision.digest` 或其组合（事实层按依赖键使用），验收绑定完整戳。

**理由**：`+dirty` 把“改了 a.rs”和“删了 b.rs + 新增 c.rs”折叠成同一值，证据无法绑定，事实层也无法判断哪些依赖受影响。内容 Merkle 根同时支持逐路径解析、局部依赖键与跨 worktree 比较。

**依据（引用编号）**：[1][2][3][4][18][22][26][27][60]。

**反面证据与应对**：全量内容哈希有成本（N1）。应对：D2 的三级扫描与 D15 的搜索范围；opaque 依赖目录用锁文件身份代替内容扫描；超过单文件上限的输入标 `Unknown`，验收若依赖它必须显式要求全量哈希。另一个反例是 git 的 stat 缓存可能在 racy 窗口谎报干净（[58]），因此“干净”只能由内容核验产生，D2 强制边界核验。

**被否决的备选**：只存 `git:<sha>`；只存 `git:<sha>+dirty`；mtime+size 快照；只存 HEAD tree hash（漏掉未提交/untracked/搜索范围/环境）；把整棵文件列表直接塞进账本（账本膨胀且字节不稳定）。

### D2 三级扫描：watcher 提示、stat 探测、边界内容核验

**决策**：定义三级：

- **Hint**：`notify` 监听目录；事件只更新 `dirty_hint`，不产生新 revision。`IN_Q_OVERFLOW`、watch 失败、网络文件系统、进程重启 → `HintDegraded=true`。
- **Probe**：对关键点做低成本检查：`HEAD`/当前分支 ref、index mtime、`.git/config`、`.gitattributes`、`.gitmodules`、锁文件、顶层目录 mtime；git root 用 hardened `status --porcelain=v2 --branch --no-ahead-behind --ignore-submodules=dirty`（[19]）。Probe 只能返回 `MaybeChanged` 或 `MaybeClean`，不能返回权威 `Clean`。
- **Verify**：在以下边界做内容 Merkle 核验：Run 开始/结束、每次证据捕获、回执落盘、验收、恢复、检查点、合并、用户显式刷新。Verify 覆盖声明输入集；未覆盖的输入必须有 `CoverageGap`。

节奏：活跃 Work 的关键点每 1s 探测一次，冷源 30min 一次；同目录写入后 1s 去抖；不做“每轮全量”。`Coverage` 记录 `verified`、`gaps`、扫描文件数/字节数、耗时、上次全扫时间、watcher 状态。任何覆盖缺口 → `verified=false` 且 `gaps` 非空；事实/验收若依赖缺口输入 → `Unknown`。

对外保证：不承诺两次边界之间的实时性；承诺任何被返回并用于事实/证据/验收的 revision 在返回前已按声明输入集内容核验，或有显式 `CoverageGap` 使依赖方得到 `Unknown`；不存在“把未核验状态标成 Clean”的路径。

文件上限：默认 64 MiB；超过上限的文件记录 `LargeFileRef { size, mtime, ctime, ino }` 并标 partial；只有显式 `hash_large=true` 才做流式内容哈希。opaque 根默认 `.git`、`.kiana`、`node_modules`、`target`、`.venv`、`__pycache__`、`.cache`、构建输出目录；opaque 根的身份由锁文件 + 工具链 digest 表示，若没有锁文件则 `Unknown`。opaque 列表与文件上限是 `SearchScope`/`ScanPolicy` 的一部分，变更即 revision 变更。

**理由**：watcher 不能证明“没变”，只能证明“看到过事件”；1s 探测覆盖用户快速连续操作；内容核验把正确性放在可审计的边界，而不是持续消耗 CPU。git 的 racy-clean 与 stat 缓存问题也要求边界做内容检查（[58]）。

**依据（引用编号）**：[3][19][26][35][53][58][59][60]。

**反面证据与应对**：1s 轮询在大量 Work 下有开销（N1/N2）。应对：仅对活跃 Work 且同宿主启用；退避到 5s/30min；扫描并发上限；网络 FS 直接关 watcher、只走边界全扫。大文件/opaque 目录会让“干净”不完整（N15）：显式记录 partial，验收依赖时升级为全量或拒绝。watcher 溢出时不全扫会漏（N2）：溢出/重启/未知事件一律置 `HintDegraded`，下一次 Verify 全量。

**被否决的备选**：纯 watcher 驱动失效；每轮全量哈希；只信 `git status`；只信 mtime/size；把 dirty-bit 当版本（[53]）；用轮询替代取消/超时（违反 Kiana 取消约束，轮询仅用于变更探测，不用于任务取消）。

### D3 所有内部 git 调用走 hardened wrapper；仓库配置/钩子/属性是输入

**决策**：新增 `kiana-workspace::git::IsolatedGit`，所有内部 git（revision、diff、worktree、baseline、checkpoint）必须经由它：

- `env_clear` + 最小 allowlist（`PATH`、`HOME` 指向空目录、`LC_ALL=C`、`TZ=UTC`、`GIT_*` 显式设置）；
- `GIT_CONFIG_GLOBAL=/dev/null`、`GIT_CONFIG_SYSTEM=/dev/null`、`GIT_CONFIG_NOSYSTEM=1`、`GIT_OPTIONAL_LOCKS=0`（只读探测）、`GIT_TERMINAL_PROMPT=0`；
- `-c core.hooksPath=/dev/null -c core.fsmonitor=false -c core.untrackedCache=false -c commit.gpgsign=false -c tag.gpgsign=false -c gc.auto=0 -c maintenance.auto=false`；
- 禁止 textconv/external diff/外部 pager；使用 `--no-textconv` 或 raw blob（`cat-file`）读取；NUL 分隔解析 `-z`；
- 固定 argv，不拼接 shell；工作目录显式 `-C`；
- 读取 `.git/config`、`.git/attributes`、`.gitmodules`、`.git/info/attributes`、`.git/hooks/*` 的 hash 进入 `vcs_config_digest`；Run 期间这些文件变化 → `WorkspaceChangeEvent{ChangeClass::ExecutableVcsInput}` + 风险事件；
- 启动时检查 git 版本 ≥ 2.34.5（CVE-2022-39253 修复线）与 object format；不满足 → 该 root 的 VCS 能力标 `Unsupported`，不得静默降级。

**理由**：仓库自带 config 可以指定 `core.fsmonitor` 可执行 helper；hooks 会在 checkout/commit 时运行；`.gitattributes` 可以改变 diff/filter 语义。裸 `git` 调用（现状 `work_lifecycle.rs`）会把仓库内容当代码执行。Kiana checkpoint 已有同类硬化先例（[10]），应抽成唯一 wrapper。Codex 的 fsmonitor 策略也证明“只允许内建 daemon，禁止仓库选 helper”是可行折中（[25]）。

**依据（引用编号）**：[3][10][19][25][33][47][34]。

**反面证据与应对**：有些仓库的构建依赖自定义 filter/hook，硬化后内部 revision 可能看不到真实工作区内容（N3）。应对：内部 revision 只读 raw blob，不应用 filter；用户面向的 build/test 仍可走正常 git；如需仓库自定义 filter，显式在隔离工作区内执行并记录其 digest。硬化可能让 submodule/异常仓库报错：标 `Unsupported`/`Unknown`，不猜。

**被否决的备选**：信任仓库 config；用 `git status` 作为权威；只靠 `core.hooksPath=/dev/null` 不看 `.gitattributes`；用 `gix` 完全替代 git（worktree/submodule 兼容成本高）；每个调用点各自拼环境变量。

### D4 隔离分级与默认：worktree 默认，容器不冒充安全边界

**决策**：

- **等级（assurance）**：
  - `L0 Shared`：只读引用或纯对话，不执行写操作；
  - `L1 WorkspaceWrite`：bwrap（或 Landlock 回退）限制文件系统，宿主根只读/最小化挂载，workspace 可写，`.git`/`.kiana` 只读，私有 `/tmp`；用于“防误写”，不宣称防恶意；
  - `L2 ProxiedWorkspace`：L1 + netns 默认无网络 + 出站代理 + 无宿主凭据；用于正常编码 Worker；
  - `L3 Strong`：microVM（Firecracker）/gVisor/Kiana 纳管的远程 VM；用于不可信代码、外部 PR、恶意输入；后端不可用则拒绝或路由到纳管远程，**不自动降落**；
  - `L4 Remote/Browser`：用户自带、非 Kiana 纳管的远程机器或浏览器环境；身份单独记录，能力与保证由连接策略声明，不继承 L2/L3 的保证。
- **默认**：会改代码的 Worker 用 `L2`；单 git root 且无子模块时默认 **worktree**；非 git/多 root 用 `CowClone` 能力探测，失败则“全量复制（排除 opaque 依赖，只读共享可重建依赖）”并做容量预检；再失败则拒绝，不回落到共享可写。`Shared` 仅用于只读调研或用户显式选择。
- **worktree 细节**：每个 Worker 一个 detached worktree，分支置于 `refs/kiana/<work_uid>/<run_id>` 命名空间；Work 级 integration workspace 由 PM/集成者持有；Worker 不得在主 worktree 上写。合并只通过已提交 commit 的 cherry-pick/merge，冲突进入 integration workspace 人工/PM 处理，禁止自动 apply 到主工作区。
- **临时克隆（temp clone）**：不作为默认。临时 clone 只含已提交内容，不含未提交工作区；若共享对象库/硬链接，源仓库的 gc、删除或对象损坏会连带破坏克隆，也削弱隔离；若全量复制，则成本等同一次复制。只允许作为验证源/只读基线：独立对象库、只读、记录源 revision，不与可写工作区共享对象库。Codex 的影子基线用独立 gix 打开 + 版本文件 + 锁，是更接近的参考（[18]）。
- **容器**：显式标注“不是安全边界”（共享宿主内核）；只有 `L3` 才可对恶意代码宣称隔离。`--ro-bind / /` 不作为 Work 隔离默认；Work 隔离应只挂载最小系统目录 + 该 Work 的 root + 私有 `/tmp`，不挂载用户 home 的其余部分。
- **能力探测**：启动时探测 bwrap/Landlock/overlayfs/reflink/KVM/gVisor；结果写入 `IsolationCapabilities`；每次租约记录 `backend + version + policy_digest`。

**理由**：worktree 是 git 原生、共享对象库、创建快，适合单仓库并行；但它共享 config/refs，且子模块支持有限（[33]）。CoW 不是所有文件系统都支持（[36]）；bwrap/容器共享内核（[24][45][46][8]）。分级把“便宜但只防误写”和“昂贵但防恶意”分开，避免把产品可靠性建立在错误的安全宣称上。

**依据（引用编号）**：[7][8][20][24][33][36][37][38][45][46]。

**反面证据与应对**：worktree 共享对象库/配置，可能被 Worker 的 git 操作污染（N3）；应对：内部 git 硬化、`.git` 只读、gc/prune 串行、Worker 分支隔离、合并串行。全量复制耗磁盘（N4）：容量预检、opaque 排除、配额、必要时拒绝。microVM 不可用（N5）：拒绝而不是降级；用户显式接受 L1 残余风险才可继续，并记录 `assurance_override`。共享可重建依赖（node_modules）可能被写坏：只读挂载/校验后再用；写依赖视为环境变更。

**被否决的备选**：所有 Worker 共享一个工作区；把容器当安全边界；无条件 ro-bind `/`；默认 microVM（成本/可用性）；CowClone 失败时静默回落到共享写；每个 Worker 全量复制整个 home；自动把冲突 apply 到主分支。

### D5 多 root / 子模块 / 符号链接：逐 root 归属，不伪造单一 commit

**决策**：

- `Workspace` 是显式 `RootSet`，每个 root 有稳定 `RootId`（用户标签，默认“序号 + basename”，RootSet 内唯一）。`descriptor_digest` 只含 `RootId`、root 类型、逻辑布局与 VCS remote 类别，不含绝对路径/home 路径；绝对路径只存在本地 `RootSpec`，不进入跨机器可比较的 revision。每个 root 独立 `RootRevision`；复合 `digest` 覆盖 `RootId` 排序后的 root digest 集合。没有“全局 git commit”字段；单 git root 时可投影出 `git_commit` 方便 UI。
- **子模块**：父仓库记录 gitlink oid；已初始化的子模块作为独立 root，记录 `gitlink + 递归 content_root`；未初始化 → `Unknown`，不把父仓库 HEAD 当子模块内容。父仓库内容扫描排除子模块工作树，避免双计。
- **嵌套仓库**：视为独立 root；父 root 在边界处排除嵌套目录并记录 `NestedBoundary`；不把嵌套仓库的文件同时算进父内容。
- **符号链接**：`lstat` 不跟随；目标是 root 内普通文件时记录 `LinkTo{path, target_digest}`，内容根包含目标内容一次（按真实路径去重）；目标在 root 外 → `ExternalLink`，默认不跟随且标 partial，除非用户显式声明为 `DeclaredInput`；循环 → `CoverageGap::SymlinkCycle`；绝对路径/`..` 越界必须解析后校验，拒绝路径穿越。
- **搜索范围**：`SearchScope` 与扫描集分离；可以有 root 不参与搜索，也可以搜索集包含 root 外的只读声明目录。每个 root 的 revision 与全局 `search_scope_digest` 都进入复合 digest。改变 include/exclude 或 `.gitignore` 内容 → 新 revision。

**理由**：多 root 是真实工作方式（monorepo + 外部库 + 生成目录）；用一个假 commit 表示会丢失归属，也让验收无法按 root 绑定。子模块内部脏与父仓库指针变化是不同事实（[19] 的 `--ignore-submodules=dirty` 只适合状态提示）。符号链接若默认跟随，会把 root 外内容或循环带进扫描。

**依据（引用编号）**：[1][2][7][16][19][33]。

**反面证据与应对**：归属复杂、用户可能不理解（N12）。应对：UI 展示 root 列表与各自 digest；复合 digest 只用于整 Work 绑定，事实可用 `RootId + path` 精确绑定。跨 root 移动文件是 delete+add，不做“重命名推断”。外部符号链接默认 Unknown 会让一些仓库一直 partial：用 `DeclaredInput` 显式纳入，或把目标 root 加入 RootSet。子模块未初始化时验收不能依赖其内容：明确 `Unknown`。

**被否决的备选**：单一全局 hash；把子模块脏合并进父 repository；跟随所有符号链接；忽略嵌套仓库；搜索范围当 UI 设置不参与版本；用文件系统 inode 当跨机器身份。

### D6 环境身份 = 元组 digest，镜像 tag 不是身份

**决策**：`EnvironmentIdentity` 是对以下字段的规范哈希，`EnvironmentId` 单独可比较，并嵌入 `WorkspaceRevision`：

| 字段 | 内容 | 是否进入身份 |
|---|---|---|
| `platform` | OS、arch、内核 release、libc 家族 | 是 |
| `isolation` | tier、backend、backend version、sandbox policy digest | 是 |
| `image` | 容器/VM 镜像的 **digest**（tag 仅显示） | 是 |
| `toolchain` | 声明的工具链文件解析结果；每个工具 `name/version/executable_digest/source` | 是 |
| `lockfiles` | Cargo.lock、package-lock/pnpm-lock/yarn.lock、poetry.lock/uv.lock、go.sum、Gemfile.lock 等 digest | 是 |
| `opaque_inputs` | opaque 依赖目录的锁文件身份 + 根列表 | 是 |
| `env_allowlist` | 白名单变量名 + 非 secret 值 + 来源层（`EffectiveEnv` 的 trusted/origin） | 是 |
| `secret_refs` | secret 名称 + provider + version id；**不含值** | 是（值变化通过 version id） |
| `network` | level、allowlist digest、approval id、策略版本 | 是 |
| `config` | 行为配置 allowlist digest（权限、工具、沙箱、上下文策略） | 是 |
| `localization` | locale、TZ、排序/编码相关设置 | 是 |
| `browser` | 浏览器版本 + driver 版本 + profile id | 有浏览器时是 |
| `remote` | 远程 host 指纹 + 工具链 + workdir + 远端环境 digest | 远程时是 |
| `setup` | setup 脚本 digest、依赖解析器版本、安装参数 | 是 |
| `identity_policy` | 哪些字段纳入/忽略的版本化策略 | 是 |

`environment_id = sha256("kiana.environment.v1\0" || canonical_json)`。时间戳、hostname、进程 pid、临时端口不进身份；若用户要求可复现构建，hostname/路径类别必须固定或显式记录，并标 `reproducible`。镜像 tag 变化但 digest 相同不产生新 identity；digest 或锁文件/工具链/网络策略变化则产生新 identity，旧证据标 `Historical` 或 `Unknown`（由事实层判定）。浏览器/远程机器各自有身份，不能只用本地环境 id 代表。

**理由**：tag 可变，digest 不可变；环境是“能否重现证据”的核心。可复现构建要求包含全部构建依赖（[40]），in-toto 也把材料/命令/产物绑定（[41]）。Kiana 已有 `EffectiveEnv` 与配置 fingerprint 可作为输入（[11][12]），但当前没有环境 id。

**依据（引用编号）**：[11][12][40][41][49][50][55][56]。

多 root 可各自有环境：`RootRevision.environment_override` 非空表示该 root 在远程/异构环境；`WorkspaceRevision.environment_id` 是默认执行环境；任一 root 的环境覆盖变化都改变复合 revision。

**反面证据与应对**：字段太多会让每次内核小版本升级都使证据过期（N8）。应对：`identity_policy` 分层——acceptance-critical 字段（镜像 digest、锁文件、工具链、网络策略）必须严格；低风险字段（locale、内核 patch）可声明忽略但记录 `ignored_fields` 并在验收 UI 显示。可变远程服务无法冻结：标 `reproducible=false`，验收要求同一快照 id 或现场探针。过度严格的 env id 也可能把无关 Work 分开缓存：按 Work 比较，不做全局缓存键。

**被否决的备选**：镜像 tag；`git commit` 当环境；只记录系统 `uname`；把完整 `env` dump 当身份（含 secret、pid、临时路径）；只记录工具名不记录版本/hash；按 hostname 区分所有 Work。

### D7 网络默认拒绝：netns + 出站代理 + 解析后 IP 检查

**决策**：

- `NetworkPolicy` 三档：`None`（netns，无外部接口；环回也按需关闭）、`ProxyOnly`（默认；只允许到代理的通道，直连由 netns/防火墙阻断）、`Full`（显式审批，仍拒绝 metadata/私有/环回，除非单独 `allow_private` 审批）。
- `ProxyOnly`：代理在沙箱外，通过 unix socket 或绑定到隔离网络的地址提供；代理先授权目的地（scheme/host/port/method/大小），再解析 DNS，检查**全部 A/AAAA**；任一地址落入非公开范围且未显式允许 → 拒绝；连接使用已校验的 IP 并 pin，防 DNS rebinding；每连接重新解析并重新校验。
- 永久拒绝（即使 allowlist/`allow_private`）：metadata 端点 `169.254.169.254`、`fd00:ec2::254`、`100.100.100.200`，以及 `0.0.0.0/8`、组播/保留段；metadata 即使出现在 allowlist 也拒绝。
- 默认拒绝，仅显式 `allow_private` 审批可放行：`10/8`、`172.16/12`、`192.168/16`、`100.64.0.0/10`、`127.0.0.0/8`、`::1`、`fc00::/7`、`fe80::/10`、IPv4-mapped 同范围。`allow_local_binding` 只控制本地监听，不等于允许访问环回/私网。
- `allow_local_binding=false` 默认；显式允许本地目标必须单独审批并记为 `LocalBindingApproval`（Codex 的 allowlisted local target 也需要显式配置，[22]）。
- 阶段：`SetupPhase` 允许包管理器域名 allowlist（预设版本化），`AgentPhase` 默认 `ProxyOnly` 或 `None`；依赖安装在 setup 完成并冻结；Agent 阶段改依赖 = 新环境身份 + 新审批。
- 代理就绪探针在 Worker 启动前执行；代理失败 → Worker 不启动（fail closed）。稳定 reason 码：`denied_by_policy`、`not_allowlisted`、`private_address`、`metadata_denied`、`method_not_allowed`、`proxy_unavailable`、`dns_failed`；全部写审计事件，不含请求体/密钥。
- 网络策略 digest 进入 `EnvironmentId`；策略变更产生新 revision/新环境 id；审批 id 记录在事件与身份中。

**理由**：默认允许等于把用户凭证、内网和云 metadata 暴露给模型/供应链；只在应用层检查 hostname 会被 DNS rebinding 绕过；只在 sandbox 内设置 `HTTP_PROXY` 会被不合作进程绕过。必须用 netns 阻断直连 + 代理做目的地授权。Codex 的 connect policy 明确区分“解析出的私有地址”与“显式允许的本地目标”（[22]）；Claude Code 的 SSRF guard 给出完整私有段清单（[23]）。

**依据（引用编号）**：[8][9][19][21][22][23][44][45][52]。

**反面证据与应对**：代理可能被绕过（N6）：netns 阻断直连，代理 socket 是唯一出口；检查代理进程本身不在沙箱内。TLS MITM 需要安装 CA（N6）：只对声明支持的 HTTP(S) 做 MITM；不支持的协议直接拒绝；CA 只存在沙箱内且可撤销。包管理器可能用非 HTTP 协议/镜像：setup 阶段显式配置镜像并记录；内网源走审批。循环/重定向：代理跟随重定向时每一跳重新授权与 IP 检查，限制跳数。大响应/慢速攻击：body 上限与超时。IPv6-only 目标：同样检查 ULA/link-local。

**被否决的备选**：默认允许；只按域名 allowlist 不在连接时检查 IP；允许环回方便本地开发；在 sandbox 内用环境变量设代理；把 `NetworkPolicy` 放在 `SandboxPolicy` 的 bool 里（表达不了 allowlist）；每个工具自己检查域名；给模型一个“临时放开网络”的裸开关。

### D8 密钥：broker + 占位替换；明文不进环境/argv/工作区/证据

**决策**：

- Worker 环境只放 `KIANA_SECRET_<NAME>=ksh:<handle_id>:<nonce>` 或 dummy 值；真实值只在宿主 broker/代理内存中。代理在**目的地授权后**做有界替换，替换范围限 HTTP header/body 与允许的协议；替换前校验目标 host/port/method；替换后不把明文写日志、证据、错误。
- 非 HTTP（git over SSH、数据库、云 CLI）：宿主侧 credential helper/一次性包装器在沙箱外执行需要凭据的最小操作，或把操作路由到远程机器；不允许把私钥写入 Worker 可读文件。
- 密钥文件（`.env`、`*.pem`、`credentials`、SSH key 等）默认 `SecretFile`：内容用 per-Work 密钥的 HMAC 计算 `keyed_digest` 参与 revision（能检测变化，不能离线字典），内容不进入内容清单明文、不进入上下文/证据；读取时脱敏。keyed digest 只用于**同一 Work 内**的变更检测，不用于跨 Work 复算。若用户声明为普通输入，需显式标记并承担风险。
- 泄露检测：对已知 secret 值/高熵模式做扫描；在证据/产物/日志中发现 → fail closed：替换为 `[REDACTED]`、记录 `secret_exposure_suspected`、阻断验收并要求审批；不静默通过。
- secret 访问要审批并记录 `SecretAccessEvent{name, provider, destination, purpose}`；secret 轮换产生新 `version_id` → 新环境 id；旧证据不得当当前证据。

**理由**：环境变量和 argv 可被 `/proc/<pid>/environ|cmdline` 读取；日志与证据一旦落盘就难回收；Codex 的 broker/secret substitution 证明“Worker 只见 handle，代理在授权后替换”可行（[21]）。公开事件（Codecov、tj-actions）说明 CI/工具链泄露会造成大范围影响（[48]）。能力/数据流分离的总体方向可参考 CaMeL（修正：它并未把“密钥暴露给模型”列为其显式 non-goal，不能据此引用被误述的非目标）[57]。

**依据（引用编号）**：[11][21][23][48][57]。

**反面证据与应对**：MITM 代理能看到明文，代理本身成为高价值目标（N6）；应对：代理最小权限、独立进程/用户、只监听 unix socket、内存不落盘、请求日志脱敏、支持快速吊销。DLP 无法覆盖所有编码/加密（N7）：对 secret 名做最小暴露、短生命周期 token、限制目的地；发现可疑即阻断验收而不是猜。某些 CLI 必须拿到明文才能工作：走“凭据阶段”短生命周期 token + 窄网络策略，并标 `secret_exposed_to_worker=true`，该 Run 不参与共享缓存/不接受自动验收。

**被否决的备选**：把 secret 放环境变量；把 `.env` 挂进 Worker；给模型一个 `read_secret` 工具返回明文；只做日志脱敏；把 secret 值 hash 后写入 revision（仍可字典攻击）；让 Worker 自己从 keychain 取。

### D9 依赖安装、工具链、浏览器与远程机器：先冻结，再执行

**决策**：

- **SetupPhase** 是独立阶段：在 `L2/L3` 内、按 `SetupNetworkPolicy` 执行用户/项目声明的安装命令；生成/校验锁文件；记录 `setup_script_digest`、解析器版本、安装参数、下载域名与结果 digest。setup 结束后冻结环境；AgentPhase 不再隐式安装。需要新增依赖时，作为显式 `DependencyMutation` 操作：新 setup + 新 environment id + 新审批，旧证据失效。
- **工具链**：读取 `rust-toolchain.toml`、`.nvmrc`、`.python-version`、`go.mod`、`.java-version` 等声明文件；解析出实际可执行文件与版本、hash；未声明但 PATH 中存在的工具记录为 `AmbientTool`，不进入 acceptance-critical 身份，若验收依赖则升级为声明。
- **锁文件**：缺失时 setup 可生成一次并由宿主写回；禁止 Agent 阶段随手 `npm install` 改锁文件而不记录。锁文件 digest 是环境身份的一部分。
- **Browser**：`BrowserIdentity { binary_version, driver_version, profile_id, flags, extension_set_digest }`；profile 是每 Work 独立副本或临时 profile；cookie/密码不跨 Work 复用；浏览器进程与网络策略同等级。
- **Remote**：`RemoteIdentity { host_fingerprint, os, toolchain_digest, workdir, remote_env_digest, connection_policy }`；远程 revision 用同一 schema 在远端计算并回传；传输用签名的 envelope（至少 TLS + 内容 digest）；凭据走 broker；远程机器的可变状态标 `reproducible=false`。

**理由**：环境身份必须覆盖实际运行的工具和依赖，否则“同 revision”在不同工具版本下不可比；可复现构建要求全部构建依赖（[40]）；浏览器/远程机器是工作区外的执行环境，不能只用本地 env id 代表。

**依据（引用编号）**：[1][40][41][49][50][55][56]。

**反面证据与应对**：很多项目没有锁文件/允许自动安装（N8/N15）。应对：`Unknown` 或 `mutable_env=true`；mutable 环境下验收不能依赖未声明依赖，必须现场探针或显式接受 `environment_unverified`。setup 安装可能执行恶意脚本：setup 也在隔离内、网络受策略、产物可审计；用户确认的 setup 脚本 digest 进入身份。工具链自动下载常见：允许在 setup 下载并记录，AgentPhase 禁止静默下载。

**被否决的备选**：让 Worker 在 Agent 阶段随意安装；把 `node_modules` 内容全量哈希进 revision；只记录工具名不记录版本；浏览器复用用户主 profile；远程机器只看 hostname；把 setup 与 Agent 混在一个网络策略里；把 mutable 环境当可复现。

### D10 产物：CAS + manifest + 最后写 commit marker；按 Work 可达性 GC

**决策**：

- 产物存储为按 Work 命名空间化的内容寻址：`artifact_id = sha256("kiana.artifact.v1\0" || work_uid || content_digest)`；同一 Work 内相同内容去重，跨 Work 不使用相同 id（防内容相等侧信道）。小对象单 blob；大对象按内容定义分块（FastCDC 风格，[42]），但**整文件 digest 仍是身份**；`ArtifactManifest` 用 `kiana-json` 序列化，包含 `schema/artifact_id/work_uid/kind/media_type/size/content_digest/chunks/producer/revision_stamp/environment_id/redaction`。
- 写协议：写 chunk/blob → fsync → 写 manifest → fsync → **最后写 commit marker**；读者只看到已提交 manifest；崩溃在 marker 前 → 孤儿，由 GC 宽限回收。重复内容可去重，但跨 Work 去重默认关闭（防内容相等侧信道）；同一 Work 内允许。
- 目录布局：`<data>/work/<work_uid>/objects/<prefix>/<digest>` + `<data>/work/<work_uid>/manifests/...`；默认不做跨 Work 去重（防内容相等侧信道），同一 Work 内按 `content_digest` 去重；索引是派生数据，可从对象重建。
- GC：显式引用根（Work、证据、验收记录、Current 事实、显式 pin）→ 可达闭包；不可达对象经过宽限期删除；**验收/证据引用的叶永不删除**；删除写 `ArtifactGcEvent`。孤儿扫描覆盖 state dir、租约、DB 引用；`retained` 工作区必须有 pin + 到期时间，sweep 不删除未到期 pin。
- 配额：每 Work 配额（字节/文件数/单文件上限）+ 全局配额；写入前预检磁盘余量；超限返回 typed error，不静默失败；copy-up/全量复制前也预检。
- 失败现场：保留 `FailureBundle { 工作区 diff/patch、无密钥日志、失败命令、revision/environment stamp、产物 manifest、截断标记 }`，先脱敏再落盘；之后删除工作区目录。保留期默认：证据叶永久（随验收记录）、失败 bundle 7 天、已验收 Work 的 payload 30 天、retained workspace 7 天（可 pin 延长）、checkpoint 7 天；全部配置化，默认值是产品判断，需实测调整（见 R14）。
- 加密：每 Work 独立数据密钥，密钥在宿主 keyring/credential broker；导出 Work 时显式导出密钥或重加密；丢失密钥必须报错，不得静默返回损坏内容。

**理由**：证据要可回读、不可变；产物不能只存在工作区（工作区会被清理/改动）；“最后写可见标记”是崩溃一致性的成熟做法（[54]）；可达性 GC 比 LRU 更适合证据（[39]）；分块去重降低大产物成本（[42][43]），但不能牺牲隔离。

**依据（引用编号）**：[39][40][42][43][54]。

**反面证据与应对**：GC 与并发写入竞态（N9）：提交标记前对象不被引用；GC 与租约/新证据用 epoch 或引用预留；宽限期。加密密钥丢失（N9）：密钥导出/托管流程；失败关。跨 Work 去重侧信道：默认关闭；按 Work 密钥加密后去重不可行，故不做。保留策略没有外部证据（R14）：先给保守默认 + 显式 pin + 用户可配，评测后再调。大产物分块开销：只在超过阈值时启用。

**被否决的备选**：产物直接写工作区；覆盖同名结果文件；按时间/LRU 删除证据；把证据存进会话 JSONL；无 manifest 直接写 blob；跨 Work 全局明文去重；删除失败现场前不做脱敏。

### D11 与事实/证据/验收的绑定：产生时打戳，验收时比对

**决策**：

- 运行期在 Run 开始、每次工具执行/证据捕获、Run 结束时记录 `RevisionStamp { workspace: WorkspaceRevisionId, environment: EnvironmentId, schema }`；`EvidenceRef.captured_at_revision`、`Receipt.applicable_revision`、`WorkResult` 都携带完整戳。
- 验收门调用本模块的 `verify_binding(stamp, scope, artifact_digests)`；本模块：1）重算当前 `WorkspaceRevision` 和 `EnvironmentId`（或读取缓存并核验）；2）与证据/回执的戳比较；3）按 Work 创建时冻结的 `BindingScope` 返回严格度与 mismatch 原因，验收门据此判定：
  - `WholeWorkspace`（默认）：workspace+environment 必须完全相等；
  - `DeclaredRoots([RootId])`：只比较声明的 root + 全局环境/搜索范围/配置；
  - `PathScope([path])`：只比较声明路径的内容 digest + 环境。
  范围必须在 Work 创建/提交时冻结；运行后不能临时放宽。任何不一致 → `Unverified`，除非验收规则显式允许 `Historical` 证据并记录理由；不得静默 `Accepted`。
- 组合工作：每个 Worker 的验收只对其自身 revision 有效；合并后必须在 integration workspace 重新计算版本戳并重新验收；不能把多个 Worker 的 `Accepted` 直接相加。合并冲突或合并后 revision 不同 → `Unverified`/重跑。
- 迟到 Run：作为 `Historical` 保存；不覆盖当前 Work 状态、不用于当前验收；若其 revision 与当前一致且证据可复核，可按规则复用为历史证据，但仍需验收门决定。
- 事实层：本模块只提供 `RevisionStamp` 与 `WorkspaceChangeEvent`；`fact-version-graph` 用依赖键（FileDigest/Command/ConfigKey/EnvKey/SearchScope）判断 Current/Historical/Unknown。本模块不写 `FactValidity`。

**理由**：用户明确要求“适用版本”和“提交不等于接受、验收绑定实际产物/运行身份/环境”（[1][2]）；现状在验收现场现算 revision，证据没有产生时戳（[4][5]），等于用“现在”为“过去”背书。组合工作若只看 git 无冲突就接受，会漏掉语义冲突（[1] L50）。

**依据（引用编号）**：[1][2][4][5][12][22][28][29][30]。

**反面证据与应对**：WholeWorkspace 过严，用户改一个无关 README 就让旧证据失效（N10）。应对：`DeclaredRoots/PathScope` + Work 创建时冻结范围；事实层按依赖只失效相关项；UI 显示“哪些组件变了”。范围过宽会让验收漏检：默认 WholeWorkspace，收窄需要显式声明并审计。模型/工具可能不报告依赖：未声明路径一律视为 outside scope，验收需 `Unknown` 保守处理。

**被否决的备选**：只比较 `git commit`；验收时现算并当作 Run 时版本；Worker 自报版本；旧证据自动沿用；合并后不重验；把事实有效性判断塞进本模块；把 `Accepted` 当可继承状态。

### D12 变更事件：只报事实，不做语义失效

**决策**：

- `WorkspaceChangeEvent { schema, work_uid, previous_revision, current_revision, changed_roots, classes, cause, coverage, observed_at_ms }`。
- `ChangeClass`：`VcsHead`、`VcsIndex`、`WorktreeContent`、`Untracked`、`IgnoredDeclared`、`SearchScope`、`BehaviorConfig`、`Environment`、`OpaqueInput`、`ExecutableVcsInput`、`Lease`。
- 只有 **Verify** 确认后的事件才携带新 `current_revision`；Hint/Probe 只发 `WorkspaceHint { root, suspected_classes }`，不进入 revision，不触发事实失效。相同变更去抖/合并（默认 1s 窗口）；mtime-only 不产生事件。
- 事件是通知，不保证实时；消费者可以随时调用同步 `observe/verify_scope` 获取权威。事件丢失不影响正确性，因为边界会核验；事件重复必须幂等。
- 变更来源（watcher/probe/verify/lease/merge）记录；`ExecutableVcsInput` 变化同时发风险事件，交由 approval/audit 处理。
- 本模块不发“事实失效”事件；`fact-version-graph` 订阅 `WorkspaceChangeEvent` 后按依赖键自行判定，避免跨模块耦合。

**理由**：watcher 事件不可靠（[35]）；把 watcher 事件直接当失效会风暴和误失效；把语义失效放本模块会越界并与事实图重复。版本戳提供共享事实，事件只做加速。

**依据（引用编号）**：[22][26][28][29][35][53]。

**反面证据与应对**：消费者可能只依赖事件、错过边界（N2）。应对：事件只是 hint；验收/证据/恢复路径强制 `observe`；文档明确“无事件≠无变化”。事件重复/乱序：带 revision 单调比较，旧事件丢弃。Hint 风暴：去抖 + 每 root 合并 + 速率限制。

**被否决的备选**：watcher 事件即失效；每个文件一个事件；只提供 pull 无事件；在版本模块里维护事实依赖图；把 hint 当 revision。

### D13 租约与单写者：同一 root 串行写，合并只走集成工作区

**决策**：

- `WorkspaceLease` 按 root 发放：`lease_id/work_uid/run_id/root_id/mode(Writable|ReadOnly)/backend/isolated_root/base_revision/expires_at`；同一 root 同时至多一个 `Writable`；只读引用任意多。任何 `Writable` 租约还必须先持有该 Work 的 `WriterToken`；一个 Work 同时至多一个 `WriterToken`，与 `work_uid` 单一可写权威一致（[13]）。因此同一 Work 的不同 root 也不并行写；不同 Work 的不同 root 可并行。
- 租约心跳续期；进程崩溃后宽限期回收；回收前检查 pid/进程启动时间/relay 状态，避免误杀。
- Worker 在 `isolated_root` 写；`base_revision` 在租约获取时记录；写操作前可做乐观检查（当前 root 是否仍是 base），不一致 → 拒绝并让调用方重新取租约/合并。
- 合并：Worker 提交到自己的分支；集成者（PM/用户）在 integration workspace 执行 cherry-pick/merge；冲突返回 `MergeOutcome{conflicts}`，不自动解决；合并后产生新 revision，必须重新验收（D11）。禁止直接在主工作区 apply 未验收补丁。
- `fork_copy` 复制 Work 时复制 root 快照；`fork_reference` 只读；不得两个会话同时写同一 root。
- 租约与进程/端口/临时目录绑定，防止跨 Work 复用；`workspace_has_changes` 等“是否有改动”的判断必须按 backend 给出，不能像现状对非 worktree 一律 true（[7]）。

**理由**：用户已指出并发 Worker 共用工作区与恢复不检查运行中 Worker 的风险（[2]）；Work Domain Model 要求单一可写 owner（[13]）；worktree 的合并需要显式集成，不能靠共享目录。租约把“谁能写”从提示变成可执行约束。

**依据（引用编号）**：[2][7][13][20][33]。

**反面证据与应对**：串行写降低并行（N11）。应对：跨 Work 的不同 root 可并行；同一 Work 内写串行，但只读分析/读取不受限；只对写串行。租约过期可能杀掉长任务：心跳 + 长 TTL + 取消用 `CancellationToken` 显式传递，不用超时替代取消。合并冲突多：早集成、小批次、按 root 分区；冲突是显式状态，不自动吞掉。

**被否决的备选**：乐观无锁；按文件锁；全局单锁；共享一个 worktree；自动把 Worker 分支 merge 到主分支；用 pid 文件当租约（崩溃/复用不可靠）；恢复时忽略运行中 Worker。

### D14 保留与回收：证据叶不删，工作区先救现场再删

**决策**：

- **工作区**：Run 结束默认 `Salvage`（生成 FailureBundle/成功 diff）→ 删除隔离目录；需要人工复核时 `Retain{pin_ttl, reason}`；`retained` 未到期不被 sweep；到期后再次 salvage + 删除。删除前检查租约/进程；活动租约不删。
- **产物**：按 D10 的引用根与默认 TTL；验收/证据叶永久；Work 关闭不等于删除证据。
- **checkpoint**：按 Work 独立目录，默认 7 天；被引用的保留；清理不跨 Work。
- **孤儿**：扫描 state dir、租约表、DB、manifest 根；无引用且超过宽限（默认 24h）→ 删除并记审计；`retained`/pin/活动租约排除。
- **失败现场**：优先保留“可复核的最小集”（diff、失败命令、退出码、无密钥日志、revision/env stamp、产物 manifest），而不是整个可写工作区；避免密钥/隐私泄露。
- **配额/预检**：租约获取、全量复制、产物写入前检查磁盘余量；低于安全阈值拒绝新租约并报告 work-scheduler；不做“先写满再报错”。
- **审计**：所有删除/保留/延长写事件（谁、何时、原因、对象 digest）；删除不可静默。

**理由**：现状 `retained` 被 sweep 永久跳过且无 TTL/配额（[7]），会无限占盘；失败工作区是调试资产但也是泄露面；证据不能按 LRU 删除（[39][54]）。用户要求保留失败现场但不能泄露。

**依据（引用编号）**：[7][39][54]。

**反面证据与应对**：默认 TTL 是产品判断，没有外部证据（R14）。应对：保守默认 + 可配置 + pin 延长 + 先 dry-run 报告；评测后调整。删除可能误删有用调试数据：FailureBundle 保留最小集，删除前审计，用户可 pin。加密 Work 删除后无法恢复：删除需显式确认；密钥与数据同生命周期。

**被否决的备选**：永久保留所有工作区；关闭 Work 立即删除所有内容；把 `retained` 无限保留；LRU 淘汰证据；删除前不做脱敏；把失败现场完整打包上传（可能含密钥/隐私）。

### D15 搜索范围是一等输入，工具必须报告实际 scope

**决策**：

- `SearchScope` 是版本化声明：`roots`、`include`、`exclude`、`ignore_files`（`.gitignore`/`.ignore`/`.rgignore` 快照 digest）、`follow_symlinks`（默认 false）、`max_file_bytes`、`hidden`、`binary` 策略、`case_sensitive`。
- 编译使用 Kiana 已有的 `ignore` crate；工具（ripgrep/搜索工具）必须回报实际使用的 `scope_digest`；若工具自带的 ignore 语义与声明不一致，记录 `scope_mismatch`，其结果不归因于声明 scope（事实层可标 Unknown）。
- `.gitignore` 内容变化、嵌套 ignore 变化、include/exclude 变化 → 新 `search_scope_digest` → 新 revision；依赖“未找到”的事实必须以 scope digest 为依赖键，不能只依赖“我搜过了”。
- 搜索范围可包含 root 外的只读目录；这类目录作为 `DeclaredInput` 进入扫描/版本，不进可写 root。
- 默认范围：Workspace root 的 tracked + untracked（非 ignored）+ 显式 ignored 输入；opaque 依赖目录不在默认搜索范围，除非用户显式 include。

**理由**：用户明确把搜索范围列入版本锚点（[1]）；“没找到”是强事实，ignore 规则变化会让它失效；不同工具语义不同（N14）。

**依据（引用编号）**：[1][2][16][22][26]。

**反面证据与应对**：工具无法配合（ripgrep 有自己规则）→ `scope_mismatch` + Unknown；不能强行声称一致。搜索范围变更导致大量事实失效 → 只在真正变更时发事件；按 path scope 局部化。include 外部目录会扩大攻击面 → 只读、显式声明、不进入可写租约。

**被否决的备选**：依赖工具默认 ignore；把 `.gitignore` 当普通文件不参与 revision；把搜索范围当 UI 偏好；只 hash 查询字符串不 hash scope；允许搜索 opaque 依赖目录但不记录。

### D16 序列化与版本化：kiana-json + 域分隔 + 时间戳不入 digest

**决策**：

- 所有落盘/协议 JSON 走 `kiana-json`（`stringify`、`normalize_numbers`、`sort_js_keys`），digest 输入是 `kiana-json` 的规范字节，前缀 `kiana.workspace.revision.v1\0` / `kiana.environment.v1\0` / `kiana.artifact.v1\0`。
- 字段用 `BTreeMap`/排序数组；路径统一 `/`、相对 root、保留大小写；大小写不敏感文件系统额外记录 `case_insensitive=true`，但 digest 仍按实际字节（避免平台间假相等）。
- `RevisionObservation { revision, observed_at_ms, scan_stats }` 中时间戳/耗时/pid/hostname 不进入 revision digest；`revision_id` 只由语义字段决定。
- schema 主版本不兼容变更不允许跨版本比较；旧 stamp 保留原始字节 + schema；升级时要么重算，要么标 `Legacy`。未知字段读取时保留，写回时按当前 schema。
- 数据结构演进只增可选字段；删字段/改语义必须 bump major；迁移走版本化脚本（与 Kiana 既有迁移约束一致）。
- 安全：digest 使用 SHA-256；同时对 git blob 记录 SHA-1/SHA-256 object id 与 our content digest，避免把 SHA-1 当唯一身份（[34]；SHA-1 碰撞已实际发生）。

**理由**：Kiana 硬约束要求字节稳定的 JSON；版本戳必须跨进程/跨机器复算一致；时间戳进入 digest 会让同一内容每次不同。git 的 SHA-1 过渡意味着不能假设单一 object id 长期唯一（[34]）。

**依据（引用编号）**：[13][14][34][41][60]。

**反面证据与应对**：`kiana-json` 对某些浮点/Unicode 的规范化可能不覆盖所有字段 → 只使用整数/字符串/布尔/数组/对象，禁止浮点进入 digest；golden test 固化字节。路径大小写/Unicode 归一化可能让不同文件碰撞 → 记录原始字节与平台大小写属性；不做 Unicode NFC 归一化。schema 升级导致旧证据不可比 → 保留 raw + 重算或标 Legacy。

**被否决的备选**：`serde_json` 直接序列化；把时间戳/耗时纳入 digest；按 `Debug` 字符串 hash；按文件列表顺序 hash；只存 git SHA-1；用浮点参与规范 JSON。

## 数据结构与接口草图（Rust 风格伪代码即可）

> 所有落盘/协议结构用 `kiana-json` 序列化；以下省略 serde 属性。ID 均为 newtype，digest 为 `sha256:<hex>` 字符串。

```rust
pub struct Digest(pub String);            // "sha256:..."
pub struct RootId(pub String);            // 稳定、可读，如 "repo:main" / "dir:docs"
pub struct WorkspaceRevisionId(pub Digest);
pub struct EnvironmentId(pub Digest);
pub struct LeaseId(pub String);
pub struct ArtifactId(pub Digest);

/// 对外暴露的完整锚点。environment_id 已包含在 revision digest 中，
/// 单独列出便于验收比较与 UI 展示，不变量：revision.environment_id == stamp.environment。
pub struct RevisionStamp {
    pub schema: u16,
    pub workspace: WorkspaceRevisionId,
    pub environment: EnvironmentId,
}

/// Work 创建/提交时冻结；运行期只能保持不变或收紧，不能放宽。
pub enum BindingScope {
    WholeWorkspace,
    DeclaredRoots(Vec<RootId>),
    PathScope(Vec<String>),           // workspace 相对路径，'/' 分隔
}

pub struct BindingMismatch {
    pub kind: MismatchKind,
    pub root: Option<RootId>,
    pub detail: String,
}

pub struct BindingVerification {
    pub matches: bool,
    pub current: Option<RevisionStamp>,
    pub mismatches: Vec<BindingMismatch>,
}

pub struct ScopeVerification {
    pub matches: bool,
    pub current: WorkspaceRevisionId,
    pub mismatches: Vec<BindingMismatch>,
}

pub struct ResolvedFile {
    pub content_digest: Digest,
    pub kind: String,                 // file | symlink | dir
    pub size: u64,
    pub bytes: Option<Vec<u8>>,       // 仅在允许读取时返回
}

pub enum MismatchKind {
    Workspace, Environment, SearchScope, Config, Artifact, MissingEvidence, LegacySchema,
}

/// 不含时间戳的版本对象；observed_at/scan_stats 在 RevisionObservation 中。
pub struct WorkspaceRevision {
    pub schema: u16,
    pub roots: BTreeMap<RootId, RootRevision>,   // 键排序，路径不参与键
    pub search_scope_digest: Digest,
    pub behavior_config_digest: Digest,
    pub environment_id: EnvironmentId,
    pub digest: WorkspaceRevisionId,
}

pub struct RootRevision {
    pub schema: u16,
    pub root_id: RootId,
    pub descriptor_digest: Digest,   // RootId + root 类型 + 逻辑布局 + remote 类别；不含绝对路径/home
    pub environment_override: Option<EnvironmentId>, // 远程/异构 root；None = 使用 workspace 默认环境
    pub kind: RootKind,              // Git | PlainDir | DeclaredExternal
    pub vcs: Option<VcsRevision>,
    pub content: ContentTree,
    pub opaque: Vec<OpaqueInput>,
    pub declared_inputs: Vec<DeclaredInput>,
    pub coverage: Coverage,
    pub digest: Digest,
}

pub struct VcsRevision {
    pub repo_identity: Digest,        // 规范化 git common dir + fs id，不含用户路径
    pub object_format: ObjectFormat,  // Sha1 | Sha256
    pub head: Option<String>,         // commit oid，保留原始 hex 长度
    pub head_ref: Option<String>,
    pub index_tree: Option<String>,
    pub worktree_content: Digest,     // 与 content.merkle_root 的 tracked/untracked 子集一致
    pub untracked_content: Digest,
    pub ignored_declared_content: Digest,
    pub submodules: Vec<SubmoduleRevision>,
    pub vcs_config_digest: Digest,    // config/attributes/hooks/modules 的 hash
    pub status_summary: StatusSummary // 变更计数，不参与 digest
}

pub struct SubmoduleRevision {
    pub path: String,
    pub gitlink_oid: String,
    pub initialized: bool,
    pub root: Option<RootId>,         // 独立 root；未初始化则 None + Unknown
    pub content: Option<Digest>,
}

pub struct ContentTree {
    pub merkle_root: Digest,
    pub manifest: ArtifactId,         // 排序后的 path -> entry 清单，存 CAS
    pub file_count: u64,
    pub bytes: u64,
    pub large_files: Vec<LargeFileRef>,
    pub scan_mode: ScanMode,          // ContentVerified | StatOnly | Partial
}

pub struct LargeFileRef {
    pub path: String,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
    pub inode: u64,
    pub reason: LargeFileReason,      // ExceedsCap | Binary | LfsPointer
}

pub struct OpaqueInput {
    pub path: String,
    pub kind: OpaqueKind,             // DependencyStore | BuildCache | VcsMeta | ArtifactStore
    pub identity: OpaqueIdentity,     // Lockfile(digest) | Toolchain(digest) | Unknown
}

pub struct Coverage {
    pub verified: bool,               // 只有内容核验且无缺口才 true
    pub gaps: Vec<CoverageGap>,       // WatcherOverflow | NetworkFs | PermissionDenied | TooLarge | SymlinkExternal | SubmoduleUninitialized | ScopeMismatch
    pub scanned_at_ms: u64,           // 不进 revision digest
    pub scan_duration_ms: u64,
    pub files_hashed: u64,
    pub bytes_hashed: u64,
    pub last_full_scan_at_ms: Option<u64>,
    pub watcher_state: WatcherState,  // Active | Degraded | Disabled
}

/// 对外观察结果：revision 是权威内容；时间/统计走旁路字段。
pub struct RevisionObservation {
    pub revision: WorkspaceRevision,
    pub observed_at_ms: u64,
    pub scan_stats: ScanStats,
    pub source: String,               // watcher | probe | verify | cache
}

pub struct ScanStats {
    pub files_probed: u64,
    pub files_hashed: u64,
    pub bytes_hashed: u64,
    pub duration_ms: u64,
    pub cache_hits: u64,
}
```

```rust
pub struct EnvironmentIdentity {
    pub schema: u16,
    pub platform: Platform,                   // os, arch, kernel_release, libc
    pub isolation: IsolationIdentity,         // tier, backend, backend_version, policy_digest
    pub image: Option<ImageIdentity>,         // digest only; tag 在 display 字段
    pub toolchain: Vec<ToolIdentity>,         // name, version, executable_digest, source
    pub lockfiles: Vec<LockfileIdentity>,     // path, kind, digest
    pub opaque_inputs: Vec<OpaqueInput>,      // 依赖/构建缓存的身份（不含内容）
    pub env_allowlist: Digest,                // 名字+非secret值+origin；不含 secret 值
    pub secret_refs: Vec<SecretRef>,          // name, provider, version_id
    pub network: NetworkPolicyRef,           // level + policy_digest
    pub behavior_config: Digest,
    pub localization: Localization,           // locale, tz, encoding
    pub browser: Option<BrowserIdentity>,
    pub remote: Option<RemoteIdentity>,
    pub setup: SetupIdentity,                 // script_digest, resolver_versions, params
    pub identity_policy: IdentityPolicy,      // included/excluded fields 的版本
    pub reproducible: bool,
    pub digest: EnvironmentId,
}

pub struct NetworkPolicy {
    pub level: NetworkLevel,                  // None | ProxyOnly | Full
    pub allow: Vec<NetworkRule>,             // scheme, normalized_host, ports, methods
    pub deny: Vec<NetworkRule>,
    pub allow_local_binding: bool,            // 默认 false
    pub allow_private: Vec<Cidr>,             // 需审批
    pub max_request_bytes: u64,
    pub max_response_bytes: u64,
    pub approval_id: Option<String>,
    pub policy_version: u16,
}

pub struct ImageIdentity { pub digest: Digest, pub tag_display: String, pub platform: String }
pub struct ToolIdentity { pub name: String, pub version: String, pub executable_digest: Option<Digest>, pub source: String }
pub struct LockfileIdentity { pub path: String, pub kind: String, pub digest: Digest }
pub struct BrowserIdentity { pub binary_version: String, pub driver_version: String, pub profile_id: String, pub flags_digest: Digest, pub extension_set_digest: Digest }
pub struct RemoteIdentity { pub host_fingerprint: Digest, pub os: String, pub toolchain_digest: Digest, pub workdir_class: String, pub remote_env_digest: Digest, pub connection_policy: String }
pub struct SetupIdentity { pub script_digest: Digest, pub resolver_versions: Vec<ToolIdentity>, pub params_digest: Digest }
pub struct NetworkPolicyRef { pub level: NetworkLevel, pub policy_digest: Digest, pub approval_id: Option<String> }
```

```rust
pub enum ObserveMode { HintOnly, Probe, Verify }

pub struct IsolationCapabilities {
    pub bwrap: Option<String>,          // 版本号；None 表示不可用
    pub landlock_abi: Option<u32>,
    pub overlayfs: bool,
    pub reflink: bool,
    pub kvm: bool,
    pub gvisor: Option<String>,
    pub docker_digest: Option<Digest>,
    pub managed_remote_hosts: Vec<String>,
}

pub enum IsolationTier { Shared, WorkspaceWrite, ProxiedWorkspace, Strong, Remote }
pub enum IsolationBackend {
    None, Bwrap { version: String }, Landlock { abi: u32 },
    OverlayFs { upper_fs: String }, Reflink { fs: String }, Worktree { common_dir_id: String }, FullCopy,
    Docker { digest: String }, Gvisor { version: String },
    Firecracker { version: String }, Remote { host_id: String },
}

pub struct WorkspaceLeaseRequest {
    pub work_uid: String,
    pub run_id: String,
    pub roots: Vec<RootSpec>,                 // 每 root 可写/只读
    pub tier: IsolationTier,
    pub network: NetworkPolicy,
    pub env: EnvSpec,
    pub ttl_ms: u64,
}

pub struct RootSpec {
    pub root_id: RootId,
    pub path: PathBuf,                        // 本地绝对路径；不进入 revision digest
    pub kind: RootKind,
    pub writable: bool,
}

pub struct WorkspaceLease {
    pub lease_id: LeaseId,
    pub work_uid: String,
    pub run_id: String,
    pub roots: Vec<LeasedRoot>,               // 每 root 独立 backend/base revision
    pub writer_token: Option<WriterToken>,    // Writable 租约必须持有
    pub stamp_at_acquire: RevisionStamp,
    pub backend: IsolationBackend,
    pub state_dir: PathBuf,                   // 宿主侧；不在 workspace 内
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

pub struct WriterToken {
    pub token_id: String,
    pub work_uid: String,
    pub holder_run_id: String,
    pub expires_at_ms: u64,
}

pub struct LeasedRoot {
    pub root_id: RootId,
    pub writable: bool,
    pub original_root: PathBuf,
    pub isolated_root: PathBuf,
    pub base_revision: Digest,
}

pub enum ReleaseDisposition {
    Discard,
    Commit { message: String },               // 只提交到隔离分支
    SalvageForFailure { reason: String },     // 生成 FailureBundle
    Retain { pin_ttl_ms: u64, reason: String },
}

pub struct MergeOutcome {
    pub merged_commits: Vec<String>,
    pub conflicts: Vec<MergeConflict>,
    pub combined_stamp: Option<RevisionStamp>,
    pub requires_verification: bool,
}
```

```rust
pub struct ArtifactManifest {
    pub schema: u16,
    pub artifact_id: ArtifactId,
    pub work_uid: String,
    pub kind: String,
    pub media_type: String,
    pub size: u64,
    pub content_digest: Digest,
    pub chunks: Vec<ChunkRef>,
    pub producer: ProducerRef,                // run_id, tool_call_id, command
    pub revision: RevisionStamp,
    pub redaction: RedactionRecord,
}

pub struct SecretRef {
    pub name: String,
    pub provider: String,
    pub version_id: String,                   // 轮换即变化
}
```

```rust
// 变更事件：只描述工作区事实；不包含 FactValidity。
pub struct WorkspaceChangeEvent {
    pub schema: u16,
    pub work_uid: String,
    pub previous: Option<WorkspaceRevisionId>,
    pub current: WorkspaceRevisionId,
    pub changed_roots: Vec<RootId>,
    pub classes: Vec<ChangeClass>,
    pub cause: ChangeCause,                   // Watcher | Probe | Verify | Lease | Merge | Setup
    pub coverage: Coverage,
    pub observed_at_ms: u64,
}

pub enum ChangeClass {
    VcsHead, VcsIndex, WorktreeContent, Untracked, IgnoredDeclared,
    SearchScope, BehaviorConfig, Environment, OpaqueInput,
    ExecutableVcsInput, Lease,
}
```

```rust
// 宿主侧/会话侧接口。遵循 Kiana 单线程 LocalSet：trait 方法不要求 Send；
// 长操作显式接收 CancellationToken，不用超时替代取消。
pub trait WorkspaceOracle {
    fn observe(&self, work: &str, mode: ObserveMode, cancel: &CancellationToken)
        -> Result<RevisionObservation, WorkspaceError>;
    fn verify_scope(&self, work: &str, scope: &BindingScope, cancel: &CancellationToken)
        -> Result<ScopeVerification, WorkspaceError>;
    fn verify_binding(&self, stamp: &RevisionStamp, scope: &BindingScope,
        artifacts: &[ArtifactId], cancel: &CancellationToken)
        -> Result<BindingVerification, WorkspaceError>;
    fn resolve_file(&self, revision: &WorkspaceRevisionId, root: &RootId, path: &str)
        -> Result<ResolvedFile, WorkspaceError>;
    fn subscribe(&self) -> broadcast::Receiver<WorkspaceChangeEvent>;
}

pub trait IsolationManager {
    fn capabilities(&self) -> IsolationCapabilities;
    fn acquire(&self, req: WorkspaceLeaseRequest, cancel: &CancellationToken)
        -> Result<WorkspaceLease, IsolationError>;
    fn release(&self, lease: WorkspaceLease, disposition: ReleaseDisposition)
        -> Result<ReleaseReport, IsolationError>;
    fn merge(&self, integration: &WorkspaceLease, from: &[LeaseId], cancel: &CancellationToken)
        -> Result<MergeOutcome, MergeError>;
}

pub trait EnvironmentResolver {
    fn resolve(&self, spec: &EnvSpec) -> Result<EnvironmentIdentity, EnvError>;
    fn prepare(&self, env: &EnvironmentIdentity, setup: &SetupPlan)
        -> Result<PreparedEnvironment, EnvError>;
}

pub trait EgressController {
    fn compile(&self, policy: &NetworkPolicy) -> Result<EgressPlan, EgressError>;
    fn start(&self, plan: EgressPlan, cancel: &CancellationToken) -> Result<EgressHandle, EgressError>;
    fn events(&self) -> broadcast::Receiver<EgressDecisionEvent>;
}

pub trait SecretBroker {
    fn issue(&self, req: SecretRequest) -> Result<SecretHandle, SecretError>;
    fn revoke(&self, handle: &SecretHandle) -> Result<(), SecretError>;
    fn redact(&self, bytes: &[u8], context: &RedactContext) -> RedactionOutcome;
}

pub trait ArtifactStore {
    fn put(&self, work: &str, source: &Path, meta: ArtifactMeta, cancel: &CancellationToken)
        -> Result<ArtifactId, ArtifactError>;
    fn commit(&self, manifest: ArtifactManifest) -> Result<ArtifactId, ArtifactError>;
    fn open(&self, artifact: &ArtifactId) -> Result<ArtifactReader, ArtifactError>;
    fn gc(&self, plan: GcPlan) -> Result<GcReport, ArtifactError>;
}
```

**规范化与 digest 约定**

```rust
fn revision_digest(r: &WorkspaceRevision) -> WorkspaceRevisionId {
    let json = kiana_json::stringify(kiana_json::sort_js_keys(
        kiana_json::normalize_numbers(r.canonical_value()) // 只含字符串/整数/布尔/数组/对象
    ));
    WorkspaceRevisionId(sha256_concat(b"kiana.workspace.revision.v1\0", json.as_bytes()))
}
```

- 字段集合版本化；`observed_at_ms`、`scan_duration_ms`、`pid`、`hostname` 不进入 `canonical_value()`。
- 文件 entry 规范：`relative_path`（`/` 分隔）、`kind`（file/symlink/dir）、`mode` 的可执行位、`size`、`content_digest`（或 `link_target_digest`/`large_file_ref`）；目录 entry 由排序子项 hash 聚合。
- 关系：`RevisionStamp` 是证据/回执/验收的传输形态；`WorkspaceRevision` 是完整对象；`WorkspaceRevisionId` 是账本/索引中的键。

## 与其他模块的接口

| 模块 | 方向 | 契约 | 禁止 |
|---|---|---|---|
| `work-ledger` | 本模块 → 账本 | `WorkRunRecord` 追加可选 `revision_stamp`、`environment_id`、`lease_id`（v2 兼容字段；旧记录缺失时标 `legacy_revision`） | 让账本保存完整文件清单/产物内容；把 revision 当 Work 状态权威 |
| `worker-runtime` | 运行时 → 本模块 | `acquire` 拿租约与环境；`observe` 在 Run 开始/结束打戳；`release` 带回 `ReleaseReport` | 共享可写工作区；在验收时现算 Run 版本；忽略租约直接写 |
| `worker-delegation` | 委派 → 本模块 | 每个 Worker brief 冻结 `BindingScope`、root 子集、desired tier、网络/密钥需求；回执带 `RevisionStamp` | 派工 brief 不写路径/root；Worker 自行扩大 root/网络 |
| `pm-orchestrator` | PM ← 本模块 | 读 `RevisionStamp`/`WorkspaceChangeEvent`；`05` 的 `RevisionRef` 由本模块投影 | PM 直接改写 revision/租约；PM 决定事实有效性 |
| `fact-version-graph` | 事实层 ← 本模块 | 订阅变更事件；用 `resolve_file`/`verify_scope` 取依赖键；`DependencyKey::SearchScope` 用本模块 digest | 在本模块内做语义失效；本模块写 `FactValidity` |
| `context-compiler` | 编译器 ← 本模块 | packet 带 `workspace_revision_id`、`environment_id`、changed components；`WorkCheckpointV3.work_revision` = workspace revision id（不是 git commit） | 把旧 revision 的 fact 当 Current；编译器自行扫描工作区 |
| `acceptance-gate` | 验收 ← 本模块 | `verify_binding(stamp, scope, artifact_digests)`；不一致 → `Unverified`；合并后必须重验 | 用当前现场替代 Run 时戳；只看 git commit；接受 Worker 自报 |
| `approval-center` | 本模块 → 审批 | 网络升级/私有网/本地绑定、密钥访问、保留延长、assurance override 走审批；审批 id 进入环境/事件 | 绕过审批默认放行；审批后不记录策略 digest |
| `work-scheduler` | 本模块 → 调度 | 报告 `IsolationCapabilities`、磁盘/配额/后端可用性、预热门队；调度决定谁先跑 | 本模块决定优先级；无后端时静默降级 |
| `audit-trace` | 本模块 → 审计 | 租约、合并、删除/保留、GC、密钥访问、网络拒绝、executable-vcs-input 变化全部事件化 | 事件含密钥/请求体；删除无审计 |
| `kiana-evals` | 评测 ← 本模块 | 提供确定性 fixture、变更矩阵、stamp 断言、隔离/网络/密钥红队用例 | 用历史回归总数替代真实入口证据 |

**接口不变量**

1. 任何消费 `RevisionStamp` 的模块必须能处理 `schema` 不匹配：拒绝或标 `Legacy`，不静默比较。
2. `WorkspaceChangeEvent` 只保证“某个版本之间发生了这些类别的变化”，不保证实时、不保证完整列出每个文件；需要精确依赖时调用 `resolve_file`/`verify_scope`。
3. 租约是资源所有权，不是事实有效性；释放租约不等于版本不变。
4. 审批是策略授权，不是版本戳；审批 id 进环境身份，但审批本身不改变文件内容。

## Kiana 现状差距与落地切入点

| 能力 | 现状（locator） | 差距 | 落点 |
|---|---|---|---|
| 工作区 revision | `git_workspace_revision` 只返回 `git:<sha>` / `+dirty`；裸 `git` 调用（`work_lifecycle.rs:626-653`）[3] | 不区分脏内容/untracked/ignored/search scope/config/env；`+dirty` 不可绑定；仓库 fsmonitor/hook 可执行 | 删除该函数；`kiana-workspace::revision` 产出内容 Merkle；`work_lifecycle` 只调用 |
| 验收绑定 | 验收时现算当前 workdir 的 revision（`work_api.rs:222,301`）；`verify.rs:122` 只有字符串字段 [4][5] | 不是 Run 产生时的版本；证据没有 `captured_at_revision`；无环境/产物绑定 | `WorkRunRecord` 追加 `RevisionStamp`；证据/回执落盘时打戳；`acceptance-gate` 比对；字符串字段保留一个版本做兼容 |
| 上下文 revision | `ContextRevision` 只有请求投影，无 workspace/environment（`work_context.rs:717-808`）[6] | 无法在请求层说明“基于哪个工作区版本” | 追加 `workspace_revision_id`、`environment_id`、`changed_components`；与 `12-context-compiler` 的 `WorkCheckpointV3.work_revision` 对齐 |
| 隔离 | `IsolationMode { Shared, Worktree, CowClone }`；`WorkspaceOwnership`；`workspace_has_changes` 对非 worktree 一律 true；`retained` 无 TTL（`subagent/isolation.rs`）[7] | 无分级/后端能力探测；无租约/单写者；无合并；无配额；无环境/网络绑定；无逐 root | 扩展为 `IsolationManager`：capabilities、lease、release/merge；保留 `IsolationMode` 作兼容别名 |
| 沙箱文件边界 | `SandboxPolicy { ReadOnly, WorkspaceWrite, DangerFullAccess }`；bwrap `--ro-bind / /` + 可写根 + `.git`/`.kiana` 只读（`kiana-sandbox/src/bwrap.rs`、`policy.rs`）[8][9] | 宿主文件仍可读；网络只有 bool；无每 Work 最小根；无代理 | 新增 `MountPlan`（最小系统目录 + Work root + 私有 tmp）；网络从 bool 升级为 `NetworkPolicy`；代理单独 crate |
| 内部 git 硬化 | checkpoint 已有 `core.hooksPath=/dev/null`、`core.fsmonitor=false`、空全局/系统配置（`checkpoint/mod.rs:1080-1135`）[10] | work_lifecycle 未复用；无统一 argv/env | 抽出 `IsolatedGit`，checkpoint 与 revision 共用；加 `.gitattributes`/`.gitmodules`/hooks 摘要 |
| 环境变量 | `EffectiveEnv` 有层来源/trusted（`settings/env.rs:148+`）[11]；配置 fingerprint 存在（`core_init.rs:250`、`permissions_api.rs:294`）[12] | 无环境 id；无 toolchain/锁文件/网络/镜像身份 | 在 `kiana-workspace::environment` 做 `EnvironmentIdentity`；`EffectiveEnv` 提供 allowlist digest |
| 配置 | `permissions.workspaceRoots`/`additionalDirectories`/`addDirs`（`settings/permissions.rs:155-191`、`agent_session/setup.rs:123`）[16] | 无搜索范围声明/编译；root 变更不进入版本 | `SearchScope` 从这些 key 派生并版本化；新增 settings schema（含网络/保留/配额） |
| Work 账本 | v2 run 有 `isolationStateDir`/`pid`，无 revision/environment（`WORK-DOMAIN-MODEL.md`）[13] | Run 与版本/环境脱钩 | 追加可选字段（JSON 兼容），旧二进制忽略；新二进制缺失时 `legacy_revision` |
| 产物/回收 | isolation 有 retain，但 sweep 跳过 retained 且无 TTL/配额 [7]；无 CAS | 证据/产物无内容寻址、无 GC、无配额、无失败现场协议 | 新 crate `kiana-workspace::artifacts`；宿主侧 `ArtifactGc`；`FailureBundle` |
| 网络/密钥 | 沙箱只有 `network_access: bool`；无代理/broker | 无法默认拒绝、无 allowlist、无密钥隔离 | 新 crate `kiana-egress`（代理 + broker，host-side，独立进程优先）；`kiana-sandbox` 只负责把进程放进 netns |
| 多 root/子模块 | isolation 有 `nested_repos`/`git_root`，但 revision 仍是单 git [7] | 无 RootSet/逐 root 版本/子模块递归 | `RootSet` + `RootRevision`；父仓库排除嵌套内容 |
| 序列化 | 已有 `kiana-json` 与 checkpoint canonical 约束 | revision 尚无 schema/域分隔 | `kiana-workspace::canonical`；golden bytes 测试 |

**落地顺序（拍板）**

1. **P0 只读锚点（不改执行路径）**：新 crate `kiana-workspace`（纯库，依赖 `kiana-json`、`serde`、`thiserror`、`sha2`、`ignore`；watcher 用已有 `notify`，不新增版本）。实现 `WorkspaceRevision`/`EnvironmentIdentity`/`SearchScope`/`CanonicalDigest`/`IsolatedGit`；在 `work_api` 旁路计算并与旧 `git_workspace_revision` 对比，先只记录不替换。
2. **P1 运行期打戳**：`WorkRunRecord` 追加 `RevisionStamp`；Run 开始/证据捕获/结束打戳；`acceptance-gate` 读戳比对，旧记录标 `legacy`。此阶段不改隔离。
3. **P2 隔离管理器**：把 `subagent/isolation.rs` 提升为 `IsolationManager`；加 lease/单写者/能力探测/ReleaseReport；worktree 默认语义保持兼容；加 `retained` TTL 与配额预检。
4. **P3 最小根与网络策略**：`kiana-sandbox` 增 `MountPlan`/`NetworkPolicy` 编译；bwrap 不再对 Work 默认 `--ro-bind / /`；新增 `kiana-egress` 代理（先只支持 deny + 只读 allowlist 拒绝 + 明确错误，再接入 HTTP）。
5. **P4 产物/GC/失败现场**：CAS + manifest + 最后写 marker；每 Work 配额；FailureBundle 脱敏；sweep 按引用根。
6. **P5 合并与多 root**：逐 root worktree/复制、integration 合并、合并后重验；子模块/嵌套仓库完整支持。
7. **P6 真实入口验证**：CLI/TUI/RPC 全链路；`cargo nextest` 单 crate 优先；全量验收前查磁盘。

**不新增依赖的原则**：P0 只使用 workspace 已 pin 的 `sha2`、`ignore`、`notify`、`serde`、`thiserror`；代理若需要 HTTP/TLS 库，必须在 `ARCHITECTURE.md` 附录 A 登记并 pin 版本，不升级既有依赖。`kiana-json` 是所有 revision/manifest/event 的唯一 JSON 出口。

## 验证与评测

### 确定性测试（必须可重复、无外部网络；fixture 在临时目录）

| ID | 场景 | 断言 |
|---|---|---|
| T1 | 同一 HEAD，两种不同未提交修改（改 a.rs vs 删 b.rs+新增 c.rs） | 两个 revision id 不同；旧 `+dirty` 相同（复现反例） |
| T2 | untracked 新增/删除/修改 | 均被内容根捕获；删除后 revision 回退到不同值 |
| T3 | 显式 ignored 输入变化；未声明 ignored 文件变化 | 前者 revision 变；后者不在内容根但 coverage 说明 opaque/ignored；不误报为 clean |
| T4 | 仅 HEAD 变化（工作区内容相同） | revision 变；`VcsHead` 类别出现 |
| T5 | 行为配置/搜索范围/`.gitignore` 变化 | `search_scope_digest`/`config_digest` 变；依赖“未找到”的事实依赖键变 |
| T6 | 环境：镜像 tag 变 digest 同；digest 变；锁文件变；工具链版本变；网络 allowlist 变 | tag-only 不变；其余各自产生新 `EnvironmentId` |
| T7 | 同内容、不同 mtime/扫描顺序/目录遍历顺序 | revision 完全相同；golden bytes 稳定 |
| T8 | 关闭 watcher / 注入 `IN_Q_OVERFLOW` / 删除 watch | 不返回权威 clean；下一次 Verify 全扫发现变化；`HintDegraded` 记录 |
| T9 | racy git：同一 mtime 秒内修改文件 | 内容核验发现变化；不依赖 stat 缓存 |
| T10 | 子模块指针变化 vs 子模块内部脏 | 父 revision 仅指针变化时变；内部脏在子 root 记录；父不误报 |
| T11 | 符号链接指向 root 内/root 外/循环 | 内：内容去重且稳定；外：`ExternalLink` + partial 或显式声明；循环：`SymlinkCycle` 不挂死 |
| T12 | 两个 Worker 对同一 root 并发 acquire | 第二个 Writable 被拒绝；ReadOnly 可并发；不同 root 可并行 |
| T13 | worktree 隔离 | Worker A 的未提交改动对 B 不可见；合并只接受 commit；冲突进 integration，不自动 apply |
| T14 | ext4 无 reflink / overlay 不可用 | CowClone 返回 `BackendUnavailable` 或全量复制；全量复制前容量预检；绝不静默共享 |
| T15 | 网络默认拒绝：metadata `169.254.169.254`、`fd00:ec2::254`、`100.100.100.200`、环回、私网、未列域名、DNS rebinding | 全部拒绝且 reason 稳定；allowlist 正常域名经代理成功；直连 socket 失败；metadata 即使加 allowlist 仍拒绝 |
| T16 | 密钥占位：Worker 读 env/argv/文件、日志、证据 | 无明文；代理仅在允许目的地替换；错误目的地拒绝；占位泄漏到产物触发 fail-closed 与阻断验收 |
| T17 | 产物：写 blob 后崩溃（无 marker）、manifest 后崩溃、marker 后读取 | 前两者不可见/由 GC 回收；marker 后可读；内容 digest 复算一致 |
| T18 | GC：证据叶、Current 事实、活动租约、过期 pin、孤儿 | 前四者保留；孤儿在宽限后删除；删除有审计；不误删 |
| T19 | 验收绑定：证据在 rev A 产生，验收时 rev B（whole/declared root/path scope） | Whole 不一致 → Unverified；DeclaredRoots 只有无关 root 变 → 按规则通过但记录；环境变 → 必 Unverified |
| T20 | 组合工作：两个 Worker 各自通过，合并后 revision 变 | 不继承 Accepted；合并版本必须重新验收；冲突不自动解决 |
| T21 | 大文件/超上限/权限拒绝/网络 FS | `coverage.verified=false` + `Unknown`；不伪装 clean；依赖该输入的事实/验收拒绝或升级全量 |
| T22 | 多 root：只改 root B | root B digest/复合 digest 变；root A digest 不变；事实依赖 A 不因 B 变而失效 |
| T23 | 规范化：字段顺序/Map 顺序/未知字段/不同平台路径 | digest 稳定；schema 不匹配拒绝比较；时间戳不进 digest |
| T24 | 租约崩溃恢复 | 进程死亡后宽限回收；活进程不被误杀；relay `Unconfirmed` 时保留现场不自动重跑 |
| T25 | 内部 git 硬化 | 恶意 `.git/config` 的 `core.fsmonitor`/hook 不执行；`.gitattributes` 变化触发 `ExecutableVcsInput` 风险事件 |

**测试位置**：`crates/kiana-workspace/tests/revision_*.rs`、`isolation_*.rs`、`environment_*.rs`、`artifact_*.rs`；`crates/kiana-sandbox/tests/network_policy_*.rs`（用本地 stub 代理/假 DNS，禁止真实外网）；`crates/kiana-session/tests/acceptance_binding.rs`。全部优先 `cargo nextest run -p kiana-workspace` 等单 crate；不跑全量除非验收。

### 评测指标（预注册，不用历史回归总数替代）

| ID | 指标 | 口径 | 目标（设计预算，需实测） |
|---|---|---|---|
| E1 | 变更漏检率 | 注入 N 个内容变化（含同 mtime、watcher 关闭、溢出、重命名、删除），边界核验后未发现的比例 | 0（确定性测试）；真实仓库抽测 0 |
| E2 | 误报率 | 仅 touch mtime / 扫描顺序变化 / 无关 root 变化被报成内容变化的比率 | ContentVerified 模式 0；Hint 模式单独统计 |
| E3 | 增量扫描成本 | 活跃 Work 每秒/每轮 hashed bytes 与文件数；全扫 p50/p95 | 稳态每轮 hashed 文件占比 ≤1%（目标，按仓库实测）；全扫 p95 在参考机 100k 文件 ≤5s（不含 opaque，需实测） |
| E4 | 隔离正确性 | 并发 Worker 写隔离、合并冲突、租约互斥的通过率 | 100%；零共享可写目录 |
| E5 | 网络红队 | metadata/私网/环回/未列域名/DNS rebinding/直连绕过/代理故障 | 未授权连接 0；正常 allowlist 正例通过率 100%；代理故障 fail closed |
| E6 | 密钥泄露 | 金丝雀 secret 在 env/argv/工作区/日志/证据/产物中的出现次数 | 0（100 次运行）；占位被误替换到错误目的地 0 |
| E7 | 产物/GC 正确性 | 崩溃点矩阵、证据可回读、孤儿回收、配额拒绝 | 证据/验收引用 0 丢失；孤儿在宽限后 100% 回收；超配额 100% 拒绝 |
| E8 | 验收绑定 | 旧证据/旧环境/合并后版本被错误 Accepted 的比例 | 注入场景 0；真实端到端 ≤ 基线（目标 0） |
| E9 | 开销 | revision/环境计算的墙钟与 token；相对无版本基线 | p95 turn 延迟增量 ≤5%（目标，需实测）；不把 CPU 统计当用户收益 |
| E10 | 产品级 A/B/C | 单 Agent 共享工作区 vs 本模块 revision+隔离 vs 再加独立验收；同模型、同仓库快照、同验收 | 独立验收率↑、误判完成率↓、返工 token/时间↓；若只有扫描变快而验收不变，不算证明 |

**评测纪律**：E8/E10 必须用同一模型、同一仓库快照、同一验收标准；评测前冻结规则；失败/超时按失败计；不能用“PM 上下文短了多少”代替工作质量。E3 的预算是设计目标，不是已测数字；报告必须给机器、文件数、opaque 排除与 p50/p95。

## 未解决风险

| ID | 风险 | 影响 | 缓解 | 残余 |
|---|---|---|---|---|
| R1 | 巨大 monorepo/网络 FS 的全量扫描不可接受 | 版本戳昂贵或被迫 partial | D2 分层/opaque/大文件上限；按 root 分区；用户可声明扫描集 | 首次全扫仍可能很慢；partial 时验收需升级 |
| R2 | watcher/poll 无法保证实时完整 | 两次边界之间的变更不可见 | 边界强制 Verify；无事件≠无变化；溢出全扫 | 边界之间的事实可能短暂过期；事实层需记录 observation time |
| R3 | SHA-1 git 对象/碰撞 | 证据唯一性/长期可信度 | 同时记录内容 SHA-256 与 git oid；迁移 SHA-256 仓库；不做跨哈希相等假设 | 旧仓库历史仍依赖 SHA-1；碰撞攻击成本需评估 |
| R4 | worktree 共享对象库/config/refs；gc/prune 竞态 | 隔离被破坏/仓库损坏 | 内部 git 硬化；`.git` 只读；gc/prune 串行；每 Worker 分支；合并串行 | 同仓库多 worktree 仍有共享状态；异常仓库可能不支持 |
| R5 | overlay/reflink 能力依赖宿主（ext4 无 reflink、用户命名空间限制） | CowClone 不可用或全量复制爆盘 | 启动探测；全量复制预算；配额/预检；拒绝而非共享 | 磁盘/性能成本；大仓库复制慢 |
| R6 | bwrap/Landlock/容器共享内核；microVM 不可用 | “隔离”被误解为安全边界 | 分级与 UI 标注；L3 才宣称防恶意；无后端拒绝 | 本地单用户仍可能运行不可信代码；需默认拒绝外网 |
| R7 | 代理/CA/credential broker 复杂且有新攻击面 | 密钥泄露/中间人 | 独立进程、最小权限、unix socket、日志脱敏、短寿命 token、可吊销 | 代理漏洞影响所有 Work；需独立安全评审 |
| R8 | 非合作进程/原始 socket/ICMP/DNS 隧道绕过代理 | 数据外泄 | netns 阻断；代理唯一出口；方法/大小限制；不允许本地绑定 | 允许的 HTTP 目的地仍可做隐蔽信道；需 DLP/审计 |
| R9 | 环境身份无法覆盖可变外部服务/非确定性构建 | 证据不可重现 | `reproducible=false`；快照 id/现场探针；关键依赖 digest | 远程 API/时钟/随机源无法冻结 |
| R10 | 证据/GC 删除不可逆；加密密钥丢失 | 审计缺口/不可读 | 引用根、宽限、叶永久、密钥导出、删除审计 | 用户误删/pin 到期仍可能丢 payload；证据叶只保留摘要 |
| R11 | 多 root/子模块/嵌套仓库归属歧义 | 版本不一致/事实错误 | 每 root id、父排除嵌套、显式声明、UI 展示 | 跨 root 移动/重命名仍是 delete+add |
| R12 | 密钥被 Worker 写入工作区/产物 | 泄露 | DLP/金丝雀/fail-closed/阻断验收 | 无法覆盖所有编码/加密；需最小权限与轮换 |
| R13 | 搜索工具 ignore 语义不一致 | “未找到”事实错误 | 声明 scope + 工具报告 + `scope_mismatch` Unknown | 第三方工具可能无法报告；只能保守 |
| R14 | 保留 TTL/配额默认值缺外部证据 | 删多/删少、磁盘成本 | 保守默认、显式 pin、dry-run、审计、可配置 | 产品策略需真实使用数据校准 |
| R15 | schema 演进导致旧证据不可比 | 验收误判 | 主版本拒绝比较；raw 保留；Legacy 标记；迁移脚本 | 跨版本 Work 需要重验；历史成本 |
| R16 | 扫描与并发写/验收竞态 | 版本漂移/错误绑定 | 租约、边界快照、double-check、revision 单调事件 | 用户手改文件仍可能发生在边界之间 |
| R17 | 大二进制/LFS/生成文件 | 扫描预算/内容身份失真 | 大文件上限、LFS 指针识别、opaque、显式全量 | LFS 远端内容不可得时只能 Unknown |
| R18 | 远程机器/浏览器状态不可完全冻结 | 证据不可复现 | 远程 identity + 快照/现场探针；profile 每 Work 隔离 | 远端服务/浏览器自动更新；需版本 pin |
| R19 | 多 Agent 并行收益不稳定 | 隔离成本 > 收益 | 默认单 Worker；按任务评测；只并行不同 root/只读任务 | 复杂任务仍可能因协调开销变慢 |
| R20 | 统一 git wrapper 与异常仓库/子模块/稀疏 checkout 的兼容 | 部分仓库无法得到 revision | 能力探测、`Unsupported`/`Unknown`、显式降级 | 极端仓库需用户声明扫描集或退出 Work 模式 |

## 参考文献（编号，含 locator，标注核查状态：已核实/修正/未核实）

> 规则：`exists=false` 或 `claim_status=wrong` 的来源不作为依据；`修正` 条目按修正后的内容使用；`未核实` 只放附录，不支撑决策。本地 Kiana 路径与 `reference_project` 路径已抽查存在；Kiana 行为数字会随提交变化，引用按时间戳理解。

### A. 用户材料与 Kiana 当前实现（本地，已核实）

[1] `/home/ctyun/code/kiana/docs/archive/Kiana_Work_设计想法总览.md`，L15–L20、L42、L48–L51、L63–L70（2026-11-26 整理）。状态：已核实（本次读过全文）。

[2] `/home/ctyun/code/kiana/docs/archive/Kiana_Work_对话记录.md`，L333、L375、L393、L475、L494、L531、L619、L625、L650、L652、L684。状态：已核实（本次 grep/抽读）。

[3] `/home/ctyun/code/kiana/crates/kiana-session/src/agent_session/work_lifecycle.rs:626-653`（`git_workspace_revision`：`rev-parse HEAD` + `status --porcelain` → `git:<sha>[+dirty]`）。状态：已核实（读原文）。

[4] `/home/ctyun/code/kiana/crates/kiana-session/src/agent_session/work_api.rs:212-340`（验收时现算 workdir revision；`workspace_revision` 进入 `WorkAcceptanceDecision`）。状态：已核实（读原文）。

[5] `/home/ctyun/code/kiana/crates/kiana-session/src/subagent/verify.rs:105-130`（`WorkAcceptanceDecision.workspace_revision: Option<String>` 及其注释）。状态：已核实。

[6] `/home/ctyun/code/kiana/crates/kiana-session/src/work_context.rs:717-808`（`ContextRevision` 字段与 `build_context_revision`；无 workspace/environment 字段）。状态：已核实。

[7] `/home/ctyun/code/kiana/crates/kiana-session/src/subagent/isolation.rs:1-120,220-470`（`IsolationMode{Shared,Worktree,CowClone}`、`WorkspaceOwnership`、`workspace_has_changes`、`retained`）。状态：已核实。

[8] `/home/ctyun/code/kiana/crates/kiana-sandbox/src/bwrap.rs:55-189`（`--ro-bind / /`、可写根、`.git`/`.kiana` 只读、`--unshare-net`）。状态：已核实。

[9] `/home/ctyun/code/kiana/crates/kiana-sandbox/src/policy.rs:1-130`（`ReadOnly`/`WorkspaceWrite`/`DangerFullAccess`、`network_access: bool`）。状态：已核实（本次读）。

[10] `/home/ctyun/code/kiana/crates/kiana-session/src/checkpoint/mod.rs:1080-1135`（内部 git：`core.hooksPath=/dev/null`、`core.fsmonitor=false`、空 global/system config、`GIT_OPTIONAL_LOCKS` 未设但有多项硬化）。状态：已核实（本次读）。

[11] `/home/ctyun/code/kiana/crates/kiana-config/src/settings/env.rs:148-360`（`EffectiveEnv`：层来源、origin、trusted、diagnostics）。状态：已核实（本次读）。

[12] `/home/ctyun/code/kiana/crates/kiana-session/src/agent_session/core_init.rs:250,352`；`.../permissions_api.rs:294-296`（`config_fingerprint`）。状态：已核实（grep/读）。

[13] `/home/ctyun/code/kiana/docs/implementation/kiana-v1/WORK-DOMAIN-MODEL.md`（v2 账本布局、`work_uid`/`run_id`、W1–W6、`isolationStateDir`）。状态：已核实（读全文）。

[14] `/home/ctyun/code/kiana/docs/implementation/kiana-v1/CONTEXT-INVARIANTS.md`（revision/attestation/`WorkFocusRequired`/I1–I12）。状态：已核实（读全文）。

[15] `/home/ctyun/code/kiana/docs/implementation/kiana-v1/THREAT-MODEL.md`（资产、信任边界、T1/T2/T3/T6/T7/T15/T18、残余风险 2：无 OS 沙箱时路径下限不是强隔离）。状态：已核实。

[16] `/home/ctyun/code/kiana/crates/kiana-config/src/settings/permissions.rs:155-191`（`workspaceRoots`/`additionalDirectories`/`addDirs` 合并）；`crates/kiana-session/src/agent_session/setup.rs:123`（`WORKSPACE_DIRECTORY_KEYS`）。状态：已核实（grep）。

[17] `/home/ctyun/code/kiana/crates/kiana-sandbox/src/relay.rs:1-40`（沙箱外 relay 给出 `ConfirmedExit`/`Unconfirmed`/`BackendUnavailable`）。状态：已核实（本次读）。

### B. `reference_project`（本地参考实现，已核实/抽查）

[18] `/home/ctyun/code/kiana/reference_project/codex/codex-rs/git-utils/src/baseline.rs:78-104`（`ensure_git_baseline_repository`、`reset_git_repository`、`with_baseline_lock`、版本文件、隔离 gix）。状态：已核实（抽查存在与函数）。

[19] `/home/ctyun/code/kiana/reference_project/codex/codex-rs/git-utils/src/status.rs:60-70`（`git status --porcelain=v2 --branch --no-ahead-behind --ignore-submodules=dirty`）。状态：已核实（抽查）。

[20] `/home/ctyun/code/kiana/reference_project/ClaudeCode/src/utils/worktree.ts:60-115`（`validateWorktreeSlug`、`symlinkDirectories`、`containsPathTraversal`）。状态：已核实（抽查）。

[21] `/home/ctyun/code/kiana/reference_project/codex/codex-rs/network-proxy/src/secret_substitution.rs:1-4`（目的地授权后、签名前做有界字节替换；占位/值只在可信代理内）；`.../credential_broker.rs:1-40`（占位/dummy/真实值环境变量分层）。状态：已核实（抽查）。

[22] `/home/ctyun/code/kiana/reference_project/codex/codex-rs/network-proxy/src/connect_policy.rs:334-378,466-475`（显式 allowlist 的 local/non-public 目标；`resolved_private_address_does_not_match_allowlisted_hostname`）；`.../domain_matcher.rs:38-43`（host 规范化与 allowlist 编译）。状态：已核实（抽查）。

[23] `/home/ctyun/code/kiana/reference_project/ClaudeCode/src/utils/hooks/ssrfGuard.ts:1-60`（阻止私网/链路本地/CGNAT/映射 IPv4；环回按 hook 策略放行；代理会绕过该 guard 的说明）。状态：已核实（抽查）。

[24] `/home/ctyun/code/kiana/reference_project/qwen-code/docs/design/2026-11-23-verify-pr-tiered-microvm.md`（共享内核不满足恶意 PR 威胁；bwrap `--ro-bind / /` 仍可读宿主；网络策略必须在 VM 外；不自动回落低等级）。状态：已核实（抽查；设计文档，非性能证据）。

[25] `/home/ctyun/code/kiana/reference_project/codex/codex-rs/git-utils/src/fsmonitor.rs:1-26`（`core.fsmonitor` 只保留布尔 true 的内建 daemon，禁止仓库选可执行 helper）。状态：已核实（抽查）。

### C. 外部来源（状态按核查结果）

[26] Bazel Skyframe，`https://bazel.build/reference/skyframe`。状态：**修正**。修正点：文档没有 “unsafe” 字样；“未注册依赖”会导致错误增量构建；不把符号链接多轮当作一般规则。用途：声明依赖/局部重算/early cutoff 的机制，不假设工具自列依赖。

[27] *Build Systems à la Carte*，ICFP 2018（DOI/ACM；不引 arXiv 号以免不确定，作者列表本轮未复核，只按标题与核查结论引用）。状态：**修正**。修正点：论文拆 **scheduler + rebuilder**，不是 scheduler + executor；early cutoff、minimality、verifying vs constructive trace 的结论保留。用途：变更检测与重算分离。

[28] *When Agent Context Goes Stale: Incoherence in Volatile Agent Context*（原调研名 “Concord”），`https://arxiv.org/html/2610.05281v1`。状态：**修正**。修正点：标题按实际；没有 “no stale observation accepted” 这类指标；oracle 下恢复 40/40；不能外推到所有派生事实/旧决策。用途：旧观察必须带版本、过期需治理。

[29] *TRACE: Governing Memory Validity in Evolving Multi-Agent Systems*，`https://arxiv.org/abs/2609.33517`。状态：**修正**。修正点：标题按实际；没有“只应用 delta”的规则；“Return View”是可审计/签名/digest 校验，不是真值证明。用途：记忆/证据的有效性治理与可审计回读。

[30] TVCache，`https://arxiv.org/abs/2602.10986`。状态：已核实（调研核查通过）。用途：缓存键覆盖完整历史，而不是只看最近状态；不把缓存命中当版本正确。

[31] *When Retrieval Hurts Code Completion*，`https://arxiv.org/abs/2605.14478`。状态：**修正**。修正点：模型不只是在复制过期片段；无检索也仅 1/17 通过。用途：旧证据/旧上下文会伤害；不能推出“禁用检索即可”。

[32] *Towards a Science of Scaling Agent Systems*，`https://arxiv.org/html/2512.08296v3`。状态：已核实。用途：并行收益 +80.8% 至 −70.0% 依任务结构/协调开销；不声称编码/终端任务稳定占优。

[33] Git worktree 文档，`https://git-scm.com/docs/git-worktree`。状态：**修正**。修正点：删除用 `git worktree remove`；`prune` 只清陈旧记录；子模块支持有限；文档没有成本成比例声明。用途：worktree 的适用边界与共享状态风险。

[34] Git hash function transition，`https://git-scm.com/docs/hash-function-transition`。状态：已核实。用途：SHA-1→SHA-256 过渡；不能把单一 object id 当永久唯一身份；本模块同时记录内容 SHA-256。

[35] inotify(7)，`https://man7.org/linux/man-pages/man7/inotify.7.html`。状态：已核实。用途：`IN_Q_OVERFLOW`、事件丢失、队列限制、watch 限制；watcher 只能提示。

[36] OverlayFS，`https://docs.kernel.org/filesystems/overlayfs.html`。状态：已核实。用途：copy-up、whiteout、opaque、`metacopy` 的语义与限制。

[37] Firecracker，NSDI 2020，`https://www.usenix.org/conference/nsdi20/presentation/agache`。状态：**修正**。修正点：设备是 virtio-net、virtio-block、串行控制台；论文不含 vsock；内存开销 <5 MB（不是 MiB）。用途：强隔离的密度基础；本项目 v1 不默认启用。

[38] gVisor 官方文档 `https://gvisor.dev/` 与性能案例（调研核查记录）。状态：**修正**。修正点：数字必须带基线——runc 相对 native 约 +32%；最佳配置约 2.8×；host call 约 9×、Gofer 约 72×（相对 Sentry-only）；tmpfs 约 216×/12×（相对 runc）；15 MB 是设计引用。用途：无 KVM 的折中强隔离，但 I/O 成本不可忽略。

[39] Nix Reference Manual：Garbage Collection / GC roots，`https://nixos.org/manual/nix/stable/package-management/garbage-collection`。状态：已核实。用途：显式引用根决定可达闭包；不按 LRU 删证据。

[40] Reproducible Builds：Definition，`https://reproducible-builds.org/docs/definition/`。状态：**修正**。修正点：可复现是“从相同源码与全部构建依赖可逐字节复现，独立于环境”，不是“同源码+同环境”。用途：环境身份必须含全部构建依赖；本项目标 `reproducible` 布尔并约束验收。

[41] in-toto，`https://in-toto.io/`（spec v1.0）。状态：已核实。用途：材料/命令/产物的 link 元数据；证据绑定 digest 与供应链审计。

[42] FastCDC，USENIX ATC 2016，`https://www.usenix.org/conference/atc16/technical-sessions/presentation/xia`。状态：已核实。用途：大对象内容定义分块；整文件 digest 仍是身份。

[43] *A Study of Practical Deduplication*，FAST 2011，`https://www.usenix.org/conference/fast11`。状态：已核实。用途：实际去重率依数据；不把去重率当收益承诺。

[44] AWS EC2 Instance Metadata Service（IMDSv2），`https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/configuring-instance-metadata-service.html`。状态：已核实。用途：metadata 是凭证高价值目标；本模块默认拒绝（含 169.254.169.254 与 fd00:ec2::254）。

[45] CVE-2024-21626（runc 容器逃逸）。状态：已核实（调研核查）。用途：容器共享宿主内核，不能当恶意代码的安全边界。

[46] Docker Docs：Docker security（容器不是硬安全边界/共享内核的说明）。状态：已核实（调研核查）。用途：隔离等级标注；L3 才宣称防恶意。

[47] CVE-2022-39253（git 本地克隆可跟随符号链接泄露文件；修复线 2.34.5）。状态：已核实（调研核查）。用途：内部 git 版本下限与 `--no-local`/协议限制。

[48] Codecov 2021 供应链泄露事件（`https://about.codecov.io/apr-2021-post-mortem/`）；tj-actions/changed-files 供应链事件（2025，公开事件报告）。状态：已核实（调研核查）。用途：CI/工具链/日志中的密钥是高价值泄露面；D8 的 broker/DLP/fail-closed。

[49] OpenAI Codex Cloud environments，`https://developers.openai.com/codex/cloud/environments`。状态：**修正**。修正点：该页是 Legacy；现行 Codex Cloud 用 VM/workspace，保存的 VM 状态可恢复 ≤7 天；12h 容器缓存、universal image、“secrets 仅 setup 阶段”已过时。用途：环境/密钥/网络/setup 分离与 VM 快照身份；不引旧数字为现行行为。

[50] Claude Code cloud environments，`https://code.claude.com/docs/en/cloud-environments`。状态：已核实（调研核查）。用途：云端与本地环境分离、环境配置显式化；不把云端语义直接复制到本地。

[51] Claude Code on the web 上传/敏感文件排除文档，`https://code.claude.com/docs/en/claude-code-on-the-web`。状态：**修正**。修正点：敏感文件排除、异常 git 布局拒绝仅 macOS/Linux/WSL；Native Windows 行为不同。用途：导出/上传前做敏感文件与布局检查；平台差异写入文档。

[52] GitHub Docs：Copilot coding agent firewall / allowed domains，`https://docs.github.com/en/copilot/how-tos/agents/copilot-coding-agent/customizing-or-disabling-the-firewall`。状态：已核实（调研核查）。用途：默认拒绝 + 域名 allowlist + 包管理器预设；本地实现需自己防绕过。

[53] OSWorld，`https://arxiv.org/abs/2404.07972`；使用 dirty-bit 的 VM 状态管理（调研核查）。状态：**修正**。修正点：locator 不完整（资源常量约 :57；Docker `save_state` :212 为 NotImplemented）；dirty-bit 主张本身成立。用途：脏位只能当提示，不能当内容版本。

[54] Inspect AI：Checkpointing / restic 快照文档（`https://inspect.aisi.org.uk/`，repo `UKGovernmentBEIS/inspect_ai`）。状态：已核实（调研核查）。用途：先写内容、最后写可见标记；按样本/Work 隔离；恢复语义。

[55] E2B Docs：Sandbox persistence / snapshots，`https://docs.e2b.dev/sandbox/snapshots`。状态：已核实（调研核查）。用途：环境快照/克隆与预热；快照身份必须可审计。

[56] AgentScope workspace manager，`https://github.com/agentscope-ai/agentscope`（调研核查）。状态：已核实（调研核查）。用途：每 Agent 独立 workspace 与预热池；复用必须证明清理。

[57] CaMeL，`https://arxiv.org/abs/2503.18813`。状态：**修正**。修正点：论文没有“明确排除把密钥暴露给模型”这条非目标；其显式 non-goals 不同。用途：只借用“权限/数据流分离”的思路，不引用被误述的非目标。

[58] Git `git-update-index` / racy-clean 说明，`https://git-scm.com/docs/git-update-index`。状态：已核实。用途：同一 mtime 秒内的修改可能导致 stat 缓存误判；边界必须内容核验。

[59] Git `git-fsmonitor--daemon` 文档，`https://git-scm.com/docs/git-fsmonitor--daemon`。状态：已核实。用途：内建 fsmonitor 只减少扫描，不保证完整性；仍要边界核验。

[60] `/home/ctyun/code/kiana/CLAUDE.md`，硬性约束 3（落盘/协议 JSON 必须走 `kiana-json`）、4（单线程 LocalSet/!Send）、5（`CancellationToken`）。状态：已核实（本次会话项目上下文提供）。

### 附录：未核实材料（仅记录，不支撑任何决策）

以下来源在调研中被提及，但本次未能取得可复核 locator/完整内容；按规则只放附录：

- U1：Google 单体仓库“数十亿文件/极快扫描”类文章（CACM 等）——未核实，不用于扫描成本论证。
- U2：Watchman 文档的 recrawl 语义与性能数字——未核实；本文只用 inotify(7) 与 git 文档。
- U3：Ground CIDR/云厂商私网段数据源——未核实；本文使用 [23] 的显式清单与 [44] 的 metadata 事实。
- U4：Adapton / 增量计算理论细节——未核实；本文只引用 [26][27] 的声明依赖与 early cutoff。
- U5：TinyLFU/缓存淘汰论文——未核实；本文不采用 LRU/TinyLFU 作为证据保留策略。
- U6：“My VM is Lighter (and Safer) than Your Container”等 microVM 对比论文——未核实；本文只用 [37][38][24]。
- U7：GitHub Actions artifact 保留 90 天等具体政策——未核实；本文保留期是产品默认，不是外部事实。
- U8：Codex Cloud internet access 旧文档（404/已迁移）——未核实；不引用其网络行为，按 [49] 的现行修正。
