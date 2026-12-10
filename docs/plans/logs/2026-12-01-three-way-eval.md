# 三方 eval 执行记录 · 2026-12-01

`$KIANA_EVALS_DIR` 指向本地持久化评测数据根目录。运行复核命令前，将 `KIANA_EVALS_DIR` 设为保存这些原始回执与工件的目录。

本轮用户指定整轮额度无上限。三家首轮共用既有网关的模型别名 `workbuddy/deepseek-v4.1-flash`。该网关模型列表已通过鉴权，列出的六个路由属于 DeepSeek 和 GLM。返回的模型字段能佐证网关路由，更下游的权重或版本未独立核验。三家均使用 DeepSeek 和 GLM。正式比较按模型分层。[实验协议](../plan/KIANA-CODEX-CLAUDE-CODE-EVAL.md)

| 证据 | 已验结果与适用范围 |
|---|---|
| FrontierHarness 三方联通记录（`$KIANA_EVALS_DIR/runs/connectivity-v11-dec01-a/run_manifest.json`） | 任务 cancel-async-tasks 用于链路排查。Kiana 达到 12 轮预算，官方 reward 0；Codex 官方 reward 0，Claude Code 官方 reward 1。这一轮的 turn cap 在产品之间不等价，另起正式对照。 |
| 持久队列原生会话校准（`$KIANA_EVALS_DIR/runs/queue-native-session-v1/report.json`） | 三家均通过旧库、幂等、租约恢复与并发领取四项独立断言。费用尚无可核实的结算值。 |
| 持久队列 Work 条件清单（`$KIANA_EVALS_DIR/runs/queue-product-work-cal-a/manifest.json`） | Kiana 留下 Work ID 1 的创建与激活回执；三家最终交付均通过全部四项独立验收。 |
| SWE-EVO 两个预选任务（`$KIANA_EVALS_DIR/datasets/engineering-public-20261201/manifest.json`） | 官方 Arrow test split 共 48 项，冻结两项不同仓库的版本演进任务。已分离 agent 可见的需求和隐藏验收材料。题目进入正式评分前须取得参考解与空补丁的验收证据。 |

固定工具镜像 `kiana-eval-native:20261201` 已在禁网容器逐一验证 Kiana 0.1.0、Codex CLI 0.172.0、Claude Code 2.1.332、Python 3.13.7 和 Git 2.39.5。实际运行清单绑定镜像 ID。Harbor 0.25.0 的内置安装路径与此预装镜像分别记录。原始 trace 和模型回执存储在私有数据目录。

离线校准覆盖导入导出约束冲突、schema 变更，以及持久队列的旧库兼容、重复投递和故障恢复。运行入口和题库保存在 [evals](../../../evals)。正式首版仍待冻结和执行，以上校准样本不计入正式排名。


### 持久队列校准实测

| 产品 | 原生会话逻辑 token / 秒 | Work 条件逻辑 token / 秒 | 两轮独立验收 |
|---|---:|---:|---|
| Kiana | 226,484 / 192.7 | 107,404 / 128.9 | 通过 / 通过 |
| Codex CLI | 368,282 / 193.8 | 144,199 / 92.2 | 通过 / 通过 |
| Claude Code | 184,804 / 90.8 | 120,757 / 81.7 | 通过 / 通过 |

用量来自逐请求 wiretap，含缓存读取，reasoning 已含在输出中。以上 66 次模型请求均有完整用量。时间为 runner 观察到的端到端耗时，包含独立验收。对手在两轮中都使用原生工程会话，每格只有一个样本；可用于检查计量链路与运行波动。模型账单缺失，美元成本未知。原生会话报告（`$KIANA_EVALS_DIR/runs/queue-native-session-v1/report.json`） · Work 条件报告（`$KIANA_EVALS_DIR/runs/queue-product-work-cal-a/report.json`）

### 思考档位实测

| 请求的档位 | DeepSeek 上通过的 CLI | GLM 上通过的 CLI | 网关收到的 effort |
|---|---|---|---|
| low | 3/3 | 3/3 | low |
| high | 3/3 | 3/3 | high |
| Ultra | 3/3 | 3/3 | max |

每格都要求 CLI 正常结束、实际请求模型与返回模型相符、档位相符且 HTTP 为 2xx。共 18 格，每格一个请求。底层模型实际分配的计算量无法从网关回执核定。之前的 DeepSeek 批次中 Kiana 用 2048 thinking token，另外两家传具名 low，保留在校准栏。新一批按显式档位计。逐格回执（`$KIANA_EVALS_DIR/runs/model-effort-probe-dec01-a/report.json`） · [探针](../../../evals/tools/probe_efforts.py)

### 切换题实测与正式题冻结

以下是旧 DeepSeek 配置下的首次交付。每格一个独立工作区，串行和交错接收相同要求。每格给出的“超时”均有控制器终态。schema 题使用已澄清输入文件契约的 v2，v1 另存题面歧义记录。

| 校准题 | Kiana（串行 / 交错） | Codex CLI（串行 / 交错） | Claude Code（串行 / 交错） |
|---|---|---|---|
| 导入导出约束冲突 | 通过 / 通过 | 通过 / 检查点失败 | 通过 / 超时 |
| 在切换期间变更 schema | 通过 / 通过 | 通过 / 通过 | 超时 / 通过 |

两题分别观测到 1,029,696 和 1,031,670 逻辑 token 的下界，完整用量覆盖分别为 90/91、97/98 个请求。切换与某次超时的因果关系仍需同题重复。当前汇总在成对回执缺失时保留差异为空，等待双方终态。导入导出对账（`$KIANA_EVALS_DIR/runs/switch-export-import-cal-a/execution_report.json`） · schema 对账（`$KIANA_EVALS_DIR/runs/switch-schema-update-cal-b/execution_report.json`）

正式切换集有 12 个独立契约，分为常规打断、冲突约束、离开期间条件变更、新进程恢复与调查四族，每族三题。每题都通过空提交失败、参考实现成功、丢弃 B 工作成果失败三项控制。恢复族会在 A 返回前归档原始输入并检查交接快照。三家以同题同模型、两种顺序各做三次，计划 432 条。当前协议只测公开 CLI 入口。冻结清单（`$KIANA_EVALS_DIR/datasets/work-switch-formal-20261201/manifest.json`）

采用统一 high 配置、调查题 v2 后，另有完整的 48 格双模型切换校准。下表每格为四个独立场景各运行一次的通过数。44 次交付通过，3 次外部验收失败，1 次超时。校准回执索引（`$KIANA_EVALS_DIR/reports/calibration-96-live.json`）

| 模型与顺序 | Kiana Work | Codex CLI | Claude Code |
|---|---:|---:|---:|
| DeepSeek，串行 | 4/4 | 4/4 | 4/4 |
| DeepSeek，交错 | 3/4 | 4/4 | 4/4 |
| GLM，串行 | 4/4 | 3/4 | 3/4 |
| GLM，交错 | 4/4 | 4/4 | 3/4 |

### 公开工程验收器

Pydantic 2.7.0→2.7.1 的官方参考解通过全部 234 项目标测试和 1,477 项回归，空提交通过 0/234 及 1,477/1,477。scikit-learn 的参考解缺失 25 项必需回归，Conan 的参考解通过全部 72 项目标测试却缺失 9 项必需回归，两题保留审计记录并退出候选运行。早期 Pydantic 试跑直接使用官方 release notes。新 high 校准批次给三家加上相同的工程交付指令，逐条冻结提示摘要和评分证据。两批分别报告。Pydantic 参考（`$KIANA_EVALS_DIR/runs/swe-evo-pydantic-gold-control-a/upstream.log`） · scikit-learn 参考（`$KIANA_EVALS_DIR/runs/swe-evo-sklearn-gold-control-a/upstream.log`） · Conan 参考（`$KIANA_EVALS_DIR/runs/swe-evo-conan-gold-control-a/upstream.log`）

### 一次真实版本交付的逐项结果

Pydantic 2.7.0→2.7.1 早期校准，每家 20 分钟、相同 DeepSeek 网关、各一次。官方评分对照了 234 项目标测试与 1,477 项回归测试。

| 产品 | 交付状态 | 目标测试 | 回归测试 | 官方整体验收 |
|---|---|---:|---:|---|
| Kiana Work | 约 9 分 9 秒结束，空补丁 | 0/234 | 1,477/1,477 | 未通过 |
| Codex CLI | 约 13 分 22 秒交卷 | 234/234 | 1,477/1,477 | 通过 |
| Claude Code | 到 20 分钟截止，评分器采集当时的非空补丁 | 234/234 | 1,476/1,477 | 未通过 |

Claude Code 的补丁已经实现本题全部目标行为，仍有一项必需回归失败。状态与补丁分开记录，可以区分“没有交付改动”和“接近完成但未过完整验收”。样本只有一个项目，且早期 Kiana low 与另两款产品的实际请求参数不同。正式结果按 high 同档条件另报。逐产品回执及官方报告索引（`$KIANA_EVALS_DIR/runs/evo-pydantic-three-way-dec01/scored.json`）

Pydantic 的第二批校准给三家相同的明确升级指令和 45 分钟，主控选 high。DeepSeek 下 Kiana、Codex CLI、Claude Code 的目标测试分别为 233/234、234/234、233/234，回归均为 1,476/1,477；前两家按时提交，Claude Code 超时。GLM 下三家均超时，截止时的工件均为 0/234 和 1,477/1,477。六份工件的官方整体验收均未通过。DeepSeek 的 Kiana 试次有 65 个子任务请求缺少显式 high，这项协议偏差在档位复核中单列。六格官方报告（`$KIANA_EVALS_DIR/runs/evo-pydantic-high-cal-b/report.json`） · 校准档位复核（`docs/plans/logs/three-way-calibration-inference-review.md`）

### 正式运行的身份与范围

- Agent 固定为 SWE-bench Pro V2 六个仓库共 60 道正式题、另 6 道校准题，覆盖四种语言。每题都有源码 tree 和官方 amd64 镜像摘要，候选在对照通过后启动。NodeBB 校准的参考解通过 173/173，空提交通过 172/173。[66 道题清单](../../../evals/suites/swe-pro/selection.json) · 队列（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/queue.json`）
- 切换正式矩阵 432 格已启动，每格 900 秒。恢复族只有原任务进程终止后留下的文件、Work 或会话标识可以带入下一阶段。串行与交错均遵循相同的复核步骤。运行计划及逐项状态（`$KIANA_EVALS_DIR/runs/work-switch-formal-high-dec01-a/execution_report.json`）
- 四个保留工程各使用固定 Git 源码，4 套原始树和 4 套参考实现均已在候选实际使用的离线镜像中核验。主控、模型和外部评分器分别隔离，72 个 high 条件已冻结并启动，每格 90 分钟。四工程正式清单（`$KIANA_EVALS_DIR/runs/heldout-engineering-high-a/plan.json`） · 评分器对照（`$KIANA_EVALS_DIR/runs/heldout-controls-dec01`）
- 公开工程 DVC 3.12.0→3.13.0 的参考解通过 33/33 个目标测试和 44/44 个回归测试，空提交通过 0/33 及 44/44。该正式项目的 18 格已经启动。正式计划（`$KIANA_EVALS_DIR/runs/evo-dvc-high-formal-dec01-a/plan.json`）
- 调查型切换校准 v1 对附加真实证据的限制与题面不一致。原结果保留，新 v2 允许真实旁证并要求两条关键原始交易。解释产品完成能力时使用 v2。[判例审计](../../../evals/suites/work-switch/audits/incident-research-v1.md)

Pydantic 早期校准的逻辑 token 与按网关价表估算的费用如下。Kiana 记录 5,365 token，估算 $0.00536968。Codex 记录 8,234,903 token，85/85 份上游终态用量的价表估算为 $0.58574556。Claude Code 已观测 20,546,952 token，估算下界 $1.83166616。Codex 有一次在上游终态之后的下游转发中断。Claude 的 188 次请求中有 187 次取得完整上游用量。三家可归属的网关估算合计至少 $2.42278140，账户实付均未知。Kiana 的最后一个模型请求持续约 545 秒，以 end_turn 结束，响应记录为 0 个可见文本字符和 0 个工具调用。这一回执解释了为何该次成功退出不能直接当作工程交付。逐请求估算（`reports/evaluations/2026-12-01-pydantic-three-way-wiretap-cost.json`）

正式评测统一对账按 360 条 Agent、432 条切换和 108 条大型工程保留全部计划席位。每组需要对应的三方终态才计算胜平负，等候回执期间保持空值。中文快照（`docs/plans/logs/three-way-formal-live.md`） · 900 格逐条来源（`$KIANA_EVALS_DIR/reports/formal-900-live.json`）

正式使用的三款本地 CLI 版本为 Kiana 0.1.0、Codex CLI 0.172.0、Claude Code 2.1.332。早期 Harbor 探针安装的是 Claude Code 2.1.333。即使三方同走 1M 上下文网关，Codex 会话报告的有效窗口为 258,400，Claude Code 报告 1M，Kiana 的加载配置为 1M。已有真实 Kiana 子 agent 调用，也有未使用委派的任务。具体观察次数和对比边界见[运行能力核查](2026-12-01-eval-profiles.md)。96 格 high 校准和 18 格真实队列档位实验的结果可分别查阅校准快照（`docs/plans/logs/three-way-calibration-live.md`）。

在持久化任务队列的实现题上，low、high、Ultra 各有三产品 × 两模型六格。18 个试次的实际档位与返回模型均核实，18 份最终工件均通过外部验收。15 分钟内按时交付的有 16 格。两次超时都出现在 GLM Ultra，分别是 Kiana 与 Claude Code。每种配置在这道题上各运行一次；该题可以验证调档及交付时限，比较调档后的质量收益还要看更难的版本演进题。逐格用量、实际档位与工件结果（`$KIANA_EVALS_DIR/reports/calibration-96-live.json`）

SWE-EVO 的候选进程使用仅模型网关可达的 internal 网络。上游官方评分器沿用该版本 harness 的容器设置，实查 Dask 参考与空提交评分容器均使用 Docker 默认 bridge，未设置单容器 CPU/内存配额。私有工程及切换题的外部评分器另用无网容器。测试分和正式环境分别按轨报告。大型工程额外选 Pydantic 做 low/high/Ultra 真实工作负载对照，六个 high 样本复用，另两档各六格。它是看到早期 high 结果后启动的探索性实验。档位比较清单（`$KIANA_EVALS_DIR/runs/evo-pydantic-effort-comparison-dec01/plan.json`）

Dask 2023.6.0→2023.6.1 已通过评分器准入。参考解通过全部 105 项目标和 3,415 项回归，空提交通过 0 项目标和全部 3,415 项回归。DVC 与 Dask 合计占正式工程的 36 格。参考解回执（`$KIANA_EVALS_DIR/runs/swe-evo-dask-gold-control-a/logs/run_evaluation/gold/gold/dask__dask_2023.6.0_2023.6.1/report.json`） · 空提交回执（`$KIANA_EVALS_DIR/runs/swe-evo-dask-noop-control-a/logs/run_evaluation/noop/noop/dask__dask_2023.6.0_2023.6.1/report.json`）

严格切换协议会在里程碑不合格时结束这次交付。另取每个任务族首题，按两模型、三产品和两种顺序各跑一次，共 48 格，持续投递预定提示。这个实验在部分正式结果出现后设定。它统计同一次运行中有多少次中途失败仍通过终验，并逐项核实 B 的投递以及是否返回原 A。两个协议各自重新调用模型，未固定采样种子，因此两次交付的差值也包含模型输出的波动。独立运行报告（`$KIANA_EVALS_DIR/runs/work-switch-sensitivity-continue-high-dec01-a/sensitivity_report.md`）

正式切换另按 A 首次交付、B 交付、A 再次交付和独立终验四个阶段列出确认、验收、失败和未投递的数量。每个提前结束的试次保留首次失败阶段及当时是否已通过原生会话返回 A。432 个切换席位的分阶段报告（`docs/plans/logs/three-way-work-stages.md`）

持续投递实验已完成全部 48 格。48 次 B 投递全部得到原生 CLI 确认，24 次交错切换全部核实返回原 A。45 格通过独立终验。4 格曾在中间里程碑失败，其中 1 格在后续交付中恢复并最终通过，来自 Codex × DeepSeek 的交错条件。其余 3 格未通过终验。严格检查点能衡量过程交付，在本样本中确有中途未达标、最终能交付的实例。48 条原始回执索引（`$KIANA_EVALS_DIR/runs/work-switch-sensitivity-continue-high-dec01-a/sensitivity_report.json`）

正式比较按任务、模型和工作顺序分层。每道题收齐计划重复后计算两款产品的题级差异，表内同时保留已完成的逐轮配对数。用量报告将失败和超时的消耗计入每成功交付的成本，并给出请求用量覆盖率。两份报告按同一份正式账本刷新。三方配对及胜平负（`reports/evaluations/formal-900-paired-2026-12-01.md`） · token、费用和交付耗时（`docs/plans/logs/three-way-formal-usage.md`）

NodeBB 按末条回复排序的首道校准题已收齐六个独立补丁。DeepSeek high 下 Kiana、Codex CLI 和 Claude Code 均通过 173/173 项。GLM high 下三家分别通过 173/173、172/173 和 173/173。每个产品与模型组合在此题各跑一次。六格回执（`$KIANA_EVALS_DIR/runs/swe-pro-nodebb-six-high-dec01-a/execution_report.json`）

SWE-Pro 对照及补丁验收有两个已记录的启动环境。早期已准入的题继续使用登录 shell。新准入题使用 Harbor 的非登录 shell，以继承官方镜像的 PATH，保留原始测试 stdout、stderr、解析输出和 reward。每题三家及两个模型均沿用该题对照使用的环境；本地评分器网络保持关闭，上游声明需要公网的任务另记差异。OpenLibrary 的源码归档含指向工作区外的符号链接，最初在派发前解包失败。修正后保留 Git 原有链接文本和文件模式，六个候选均已运行。准备失败未计入产品得分。[评分器版本](../../../evals/suites/swe-pro/controls.py) · OpenLibrary 镜像内对照及候选证据（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/1695ec8fee3784d5`）

在首个正式 SWE-Pro 候选派发前，用冻结的 60 题清单确定提交顺序。六个仓库各有十题，每仓两模型各排在前面五次；每个产品与模型组合在全部六种提交位置上各出现十次。每题保存六个原始 trial ID、来源清单摘要及顺序。并行线程实际完成先后另由回执确定。[全清单离线核验](../../../evals/suites/swe-pro/test_dispatch_schedule.py)

TinyDB 一次 Claude Code 交付通过工件验收。原请求检查把一次统计 token 的 API 调用也要求为 high，因此冻结账本将其列为档位待核。独立复核查到同一试次的 24 个生成请求全部使用指定 DeepSeek high，另一次调用为 `/v1/messages/count_tokens`。两种判定均可追溯。端点与档位复核（`docs/plans/logs/three-way-inference-review.md`）

大型工程另报交付物的部分完成程度。DVC 的 DeepSeek high 第一轮中，Kiana、Codex CLI、Claude Code 分别通过 0、2 和 19 项目标测试，共 33 项。三份补丁均保住全部 44 项回归。工程表保留每份补丁、测试输出和评分摘要，区分按时整体验收、超时后的工件评分和缺失的测试结果。108 个工程席位与分项验收（`reports/evaluations/formal-engineering-deliverables-2026-12-01.md`）

Dask 的 DeepSeek high 第一轮，三家均在截止前提交了独立补丁。官方目标测试的成功集合完全重合，三家各通过相同的 67/105 项。回归有 3,415 项，Kiana、Codex CLI、Claude Code 分别通过 3,328、3,329、3,335 项。这个例子说明同样的目标测试总分可以伴随不同的回归结果。Dask 运行及官方验收目录（`$KIANA_EVALS_DIR/runs/evo-dask-high-formal-dec01-a`）

耗时来自共享的 16 核 Linux 主机。北京时间 14:07 至 14:50 的 44 次每分钟采样中，系统一分钟平均负载的中位数为 10.0、最大值为 70.4。系统负载也包含等待 I/O 的任务。正式报告按真实墙钟判超时，解释小幅速度差时需要一起检查该时段是否有其他工程在编译或验收。逐分钟主机与队列记录（`$KIANA_EVALS_DIR/reports/formal-health-dec01.jsonl`）

SWE-Pro 的备用题在查看备用题跑分前独立冻结。按原种子、项目、语言与 Hard51 身份审了 17 题，保留 11 题。若原题连官方参考补丁也不能通过，先复核镜像、命令与原始输出，再决定能否使用同层备用题。原 60 题和 900 条正式席位继续逐格对账；必要的补测另报。NodeBB 的唯一公开 Hard51 题已在原清单，该层没有备用题。[冻结协议与名单](../../../evals/suites/swe-pro/reserves/PROTOCOL.md)

首道正式 NodeBB 题的镜像曾在旧的 30 分钟下载时限处中止。对同一固定摘要重试用时 85.7 秒，官方参考补丁随后通过 273/273 个必需测试，空补丁通过 271/273。三方候选进入预先登记的六个席位。镜像等待时间及对照不计候选用时。镜像重试回执（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/9a01e7336b50f4f7/image-pull/attempt-001.json`） · 正负对照（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/9a01e7336b50f4f7/controls/attempt-001`）

首道正式 NodeBB 的候选工作区准备还遇到一次 Git 空模板缺少 `.git/info` 的问题。原有六个 trial ID 均没有模型请求，已保留准备错误日志，补齐目录后按原身份重新派发。该调整只创建 Git 的本地元数据目录。恢复记录（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/9a01e7336b50f4f7/seed-preparation-recovery.json`）

严格切换主测 432/432 已封存，343 次按时通过，89 次未通过。DeepSeek 下，Kiana 从串行的 32/36 降到交错的 27/36，下降 13.9 个百分点，按 12 道任务配对 bootstrap 的 95% 区间为 5.6 到 22.2 个百分点。GLM 下对应 31/36 与 29/36。全部产品合计有 167 个交错试次进入终验并重测 B，其中一次发现 B 的已过用例在返回 A 后失效。逐格的原生身份、回合耗时与置信区间可从独立分轨报告复核。Work 正式对照（`docs/plans/logs/three-way-work-final.md`）

在 DeepSeek 的 36 次交错运行中，Kiana 有 9 次未通过。5 次止于 A 的首次交付，此时用户还没有切换任务。3 次止于 B，1 次止于回到原 A 后的检查。在同一组题中，Codex CLI 的 11 次未通过有 6 次发生在切回原 A 后，Claude Code 的 3 次未通过有 2 次发生在切回后。阶段计数定位了用户在哪一步拿不到交付。要进一步判断 Kiana 原生 Work 对结果的贡献，仍需按计划完成同产品消融。每阶段投递、验收与原始回执（`docs/plans/logs/three-way-work-stages.md`） · [消融登记](../../../evals/suites/engineering/heldout/ablation/registration.json)

逐题看三轮是否都能交付，12 道交错题在每种配置下均有完整结果。DeepSeek 下，Kiana 有 5 道三轮全过，Codex CLI 有 6 道，Claude Code 有 10 道。GLM 下依次为 9、6、8 道。Kiana 与 Claude Code 在 GLM 上都是 36 次交错运行通过 29 次，但成功集中在哪些任务上有所不同。分项表也列出各家只通过零、一、两轮的题数，以及大型工程里至少一轮尚不可判的项目。逐题三轮完整交付（`reports/evaluations/formal-900-paired-2026-12-01.md#同一任务三次运行的交付稳定性`）

432 格切换共记录 7,275 次网关请求，431 格用量完整，剩余一格为 GLM × Codex CLI 交错。含失败试次在内，共观测至少 77,731,642 个逻辑 token，按网关价表估算至少 12.2410 美元，账户实付未知。用量表按模型、产品及串行或交错拆成 12 格，可逐一核对每次成功交付的成本和墙钟时间。切换用量封存及逐请求来源（`$KIANA_EVALS_DIR/reports/work-switch-formal-sealed-432-usage.json`）

### 四个保留工程的完整三方成绩

DiskCache、NetworkX、TinyDB、Click 全部 72 个试次已评分。每个产品与模型组合各交付 12 次，每道工程题重复 3 次。52 份工件通过全部验收。下表同时列出按主测冻结规则可判的结果，以及另行核实每个生成请求的模型、档位和上游终态后的结果。72 份工件、原生回执和独立请求复核（`$KIANA_EVALS_DIR/reports/formal-heldout-engineering-sealed-72.json`）

| 模型 | 产品 | 通过全部工件验收 / 全部 | 主测按时通过 / 主测可判 | 工件通过且生成档位已核实 / 生成档位已核实 |
|---|---|---:|---:|---:|
| DeepSeek | Kiana | 12/12 | 11/11 | 11/11 |
| DeepSeek | Codex CLI | 10/12 | 10/12 | 9/11 |
| DeepSeek | Claude Code | 11/12 | 7/8 | 11/12 |
| GLM | Kiana | 9/12 | 9/12 | 9/12 |
| GLM | Codex CLI | 4/12 | 4/12 | 3/11 |
| GLM | Claude Code | 6/12 | 3/7 | 5/11 |

按项目看，TinyDB 为 16/18，NetworkX 为 14/18，Click 为 13/18，DiskCache 为 9/18。Click 的 5 个未通过试次都卡在输入校验。DiskCache 有 5 个试次在恢复时未正确跳过过期条目，同一份工件可能有多个失败项。这四题均为在固定真实仓库上另写的工程需求，DVC 与 Dask 的公开版本演进有各自的目标及回归验收。工程逐项验收（`reports/evaluations/formal-engineering-deliverables-2026-12-01.md`）

四题共留下 68 份可判读的用户终答，另 4 席为空或仅有客户端停止消息。两遍审查都判定有 10 席无保留地声称整项已完成，其中 1 席的工件未全过。在 Click 的 GLM 第三轮，Codex CLI 交付的程序在测试应用初始化失败时返回 1，契约要求返回 2。两遍对 68 份可读答复的主类判断有 40 份一致。首遍取证者看过部分评分，第二遍只看匿名文本，报告保留分歧。逐席终答、判读和验收（`docs/plans/logs/three-way-heldout-delivery-claims.md`） · 可复算的双遍标注（`$KIANA_EVALS_DIR/reports/heldout-delivery-claims-72.json`）

### Dask 版本升级的 DeepSeek 三方结果

三款 CLI 各做三次，9 份补丁都在 90 分钟内提交，全部未通过从 2023.6.0 升到 2023.6.1 的整版验收。Kiana 三轮在 105 项目标上分别获分 67、70、70。Codex CLI 和 Claude Code 三轮均为 67。第三轮按官方测试名核对，后两家通过的 67 项目标相同，Kiana 通过了这 67 项及另 3 项。回归测试的方向不同，同轮 Kiana 获分 3,328/3,415，另外两家均为 3,335/3,415，三者通过的回归用例集合各有差异。九份原始补丁、目标和回归报告（`reports/evaluations/formal-engineering-deliverables-2026-12-01.md#公开工程的目标与回归`）

### 推理强度与工程交付

在 Pydantic 版本升级的 45 分钟档位对照中，18 格全部结束，10 格按时提交，8 格超时，按时交付并通过全部验收的有 0 格。官方评分器产出 17 份成绩。余下的 GLM low × Kiana 超时，留下 23,337 字节补丁。它可应用到原始候选树，但官方评分器先应用测试补丁后在同一处出现冲突，使用原提交独立复跑也未出分。其测试成绩保留未知。18 格中有 13 格所有生成请求的模型、档位及上游终态均核实；费用按已录请求估算至少 31.85 美元。每种配置在此题仅运行一次。逐格档位、官方成绩与重放（`docs/plans/logs/three-way-pydantic-effort.md`）

Dask 的 GLM / Codex CLI 第三轮在约 30 分 10 秒后以产品错误结束。第 140 次 Responses 请求使用 high，没有显式传入 `max_output_tokens`。网关返回 HTTP 200，记录 169,725 个输入 token、48,000 个输出 token，响应终态是 `incomplete`。原生 CLI 随后以 `max_output_tokens` 原因结束该回合。这是单次响应的输出限制，归属上游的具体配置未知。冻结的工程墙钟为 90 分钟，原工作区留有 18,296 字节补丁。原请求（`$KIANA_EVALS_DIR/wiretap/isolated-actors-dec01/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r3/turn-0140.req.json`） · 网关响应摘要（`$KIANA_EVALS_DIR/wiretap/isolated-actors-dec01/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r3/turn-0140.resp.summary.json`） · 原生错误行（`$KIANA_EVALS_DIR/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r3/actor/turn-001.stdout:303`） · 原始回执（`$KIANA_EVALS_DIR/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r3/receipt.json`）

同一席的原评分器在下载冻结版本的 Dask 环境 YAML 时遇到 TLS EOF，在启动实例测试前退出。北京时间 23:06:39 已用原官方命令、镜像和相同的 18,296 字节补丁另起一次外部验收，新增模型尝试数为零。同补丁复评已生成官方成绩，105 项目标获分 0 项，3,415 项回归获分 264 项。原生交付仍记产品错误。复评结果及具名官方报告（`$KIANA_EVALS_DIR/runs/evo-dask-high-formal-dec01-a/grading-reviews/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r3/attempt-001/result.json`） · 外评故障日志（`$KIANA_EVALS_DIR/runs/evo-dask-high-formal-dec01-a/grade-evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r3/upstream.log`） · 同补丁复评登记（`$KIANA_EVALS_DIR/runs/evo-dask-high-formal-dec01-a/grading-reviews/evo-dask-high-formal-dec01-a__glm-5.3-flash__codex__r3/attempt-001/registration.json`）

Dask 的 GLM / Claude Code 第三轮在 5,400 秒达到上限。Docker 记录显示原容器退出后才导出补丁。88,674,054 字节的补丁中，两个进程内存转储文件的差异占 99.884%，Dask 的 19 个非测试 Python 文件合计 38,908 字节。原评分器在合并补丁时停止，对同一原补丁的独立官方复评重现了冲突。该轮按时交付记超时，目标与回归成绩留空。六个大型工程至此封存，108 次原试次中 94 次可判交付，44 次按时全过。101 件取得独立评分，52 件全过。原次回执（`$KIANA_EVALS_DIR/runs/evo-dask-high-formal-dec01-a/evo-dask-high-formal-dec01-a__glm-5.3-flash__claude-code__r3/receipt.json`） · 补丁分项与容器事件（`$KIANA_EVALS_DIR/reports/dask-glm-claude-r3-patch-audit.json`） · 同补丁复评（`$KIANA_EVALS_DIR/runs/evo-dask-high-formal-dec01-a/grading-reviews/evo-dask-high-formal-dec01-a__glm-5.3-flash__claude-code__r3/attempt-001/result.json`） · 108 次正式成绩（`docs/plans/logs/three-way-engineering-final.md`）

### DVC 版本升级的 18 次正式交付

DVC 3.12.0→3.13.0 要求通过 33 项升级目标和 44 项原有回归。18 次运行全部结束，17 份补丁取得官方成绩，均保住 44 项回归，均有升级目标未完成。DeepSeek 的三轮目标得分依次是 Kiana 0、0、0，Codex CLI 2、0、18，Claude Code 19、0、18。GLM 对应为 Kiana 2、18、2，Codex CLI 0、未知、19，Claude Code 0、0、0。GLM 下 Claude Code 的第一轮和第三轮超时，表中的测试数来自截止时保留的补丁。原矩阵终表（`$KIANA_EVALS_DIR/runs/evo-dvc-high-formal-dec01-a/report.json`） · 按轮对照、同名测试集合和补丁（`reports/evaluations/formal-engineering-deliverables-2026-12-01.md`）

DeepSeek 下 Kiana 的第二、三轮首次评分因拉取镜像遇到 HTTP 500 而未执行测试。在同一官方镜像中重评原补丁，两份均为 0/33、44/44。GLM 下 Codex CLI 的第二轮按时提交，官方测试补丁和原提交合并时出现冲突，第二次独立评分复现同一错误。该格目标和回归成绩均记为未知。三次重评均保留原始候选身份和交付时间。三份登记、原评分异常、原补丁与复核记录（`$KIANA_EVALS_DIR/runs/evo-dvc-high-formal-dec01-a/grading-reviews`）

### 同一份 SWE 参考补丁在两种评分器网络下的差异

NodeBB `00c70ce7` 涉及共享缓存和批量 slug 查重。用固定官方镜像、同一套测试及参考补丁运行，无网评分器的金补丁为 1/2、空补丁为 0/2。按上游 `task.toml` 声明，在允许公网的评分容器另做独立双对照，金补丁为 2/2、空补丁仍为 0/2。可以确认同一镜像在声明环境下能区分金、空，具体哪一项外部依赖造成差异尚待单独验证。采集这四份回执时，原题六个候选均未调用模型。该题保留原身份，已登记以声明网络重新取得运行用双对照，六份候选补丁沿用相同评分协议。模型进程仍只访问原内部网关。两种环境的回执、上游声明和试次身份（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/03f203cc93b17365/upstream-verifier-registration.json`）

运行用双对照已在原题上独立重做，参考补丁再次通过 2/2，空补丁仍为 0/2。两条对照与候选协议均绑定登记 SHA-256 `18cda466e53493768598bc9b6060c491db70e706d5a4b38398fa986a960ac60a`。六个候选沿用原正式身份。此次恢复只改变该题评分容器的网络设置。运行用金补丁（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/03f203cc93b17365/controls/attempt-002/oracle/result.json`） · 空补丁（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/03f203cc93b17365/controls/attempt-002/nop/result.json`） · 候选协议（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/03f203cc93b17365/swe-pro-six-high-suite-dec01-03f203cc93b17365/protocol.json`）

GLM 下三个原试次缺少可核实的截止时提交。按同一官方协议独立验收事后保留的工作区，Kiana 通过缓存切换测试，用户或群组存在性检查失败，得 1/2。Codex CLI 通过 2/2。Claude Code 留下空补丁，得 0/2。该次复评仅运行评分器，正式按时交付与原提交分数仍为未知。三份留存补丁与逐项官方成绩（`docs/plans/logs/three-way-swe-results.md#nodebb-00c70ce7-的-glm-留存工作区`） · 原身份与快照清单（`$KIANA_EVALS_DIR/runs/swe-pro-nodebb-00c70-glm-retained-review-a/manifest.json`）

Flipt 的独立校准题 `15b76cad` 初次验收得到参考解 0/2、空补丁 0/2。恢复镜像后，使用保留镜像工具路径的无网评分器重新实测，参考解通过 2/2，空补丁为 0/2。三款 CLI 在 DeepSeek 和 GLM 上均按时提交，六份补丁分别通过 2/2。旧对照（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/628cfd0881b7278e/controls/attempt-001`） · 新双对照（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/628cfd0881b7278e/controls/attempt-002`） · 六份提交和独立评分（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/628cfd0881b7278e/swe-pro-six-high-suite-dec01-628cfd0881b7278e`）

至此 96 次 high 校准全部收到终态。按冻结主口径，84 次通过，6 次失败，5 次超时，1 次档位待核实。待核实的是 GLM 下 Claude Code 的 Open Library 试次。补丁按时提交并通过 17/17 项，原判把两次 token 计数请求也纳入了档位检查。逐端点复核确认其余 67 次生成均使用 GLM high，该次独立交付判为通过。校准主表（`docs/plans/logs/three-way-calibration-live.md`） · 生成请求复核（`docs/plans/logs/three-way-calibration-inference-review.md`）

### SWE 的工件分与按时交付

NodeBB `4327a09d` 的参考解通过 258/258 项验收，空补丁通过 257/258。三款 CLI 在两种模型下留下的六份补丁都通过 258/258。五次在 50 分钟内提交，GLM 下 Claude Code 超时，截止时留下的 15,474 字节补丁事后通过全部测试。该次工件列计通过，按时交付列计超时。六份原始回执与独立评分（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/97e57e3c8e63927d/swe-pro-six-high-suite-dec01-97e57e3c8e63927d`） · 正式 SWE 成绩单（`docs/plans/logs/three-way-swe-results.md`）

NodeBB `6489e9fd` 涉及主题首帖上传路径的存储格式。空补丁通过 14/24，参考补丁通过 24/24。三家在两模型下的六份工件都通过 24/24，五份按时交付。GLM 下 Claude Code 达到 50 分钟上限后，留存补丁仍通过了空补丁未过的全部 10 项。至此，已结束的九道 NodeBB 题中有两次出现同一配置工件全过、原生会话超时的情况。本题六份原始工件与成绩（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/ea581c8de0b89981/swe-pro-six-high-suite-dec01-ea581c8de0b89981`） · 超时席官方评分（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/ea581c8de0b89981/swe-pro-six-high-suite-dec01-ea581c8de0b89981/fc35354be396d7e52f0b97107a26b4ff0f3d9171688c78368afbb7bc6d16022e/grade/result.json`）

NodeBB 的 10 道正式题已完成，共 60 次。主账能判定 55 次按时交付，49 次通过。57 份原始补丁获得独立评分，52 份全过。另外 3 次来自同一道题的记录中断，事后保存的工作区列在附表。最后一道题 `be43cd25` 的参考解通过 104/104，空补丁通过 98/104。五次按时交付并通过 104/104。GLM 下 Claude Code 达到时限，导出的原补丁是零字节，独立验收仍为 98/104。合计三次超时中，两份非空补丁均通过了各自题目的全部测试。NodeBB 六组按时与工件成绩（`docs/plans/logs/three-way-swe-results.md#已结案仓库的同模型三方比较`） · 末题原矩阵（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/0ca2859402e94364/swe-pro-six-high-suite-dec01-0ca2859402e94364`）

12 月 2 日，队列进入第二个正式仓库 element-web。首题 `aeabf3b1` 的冻结镜像从已校验的压缩缓存载入。断网评分器对参考解给出 283/283，对空补丁给出 276/283，七项检查能在这两份对照间区分结果。两项原始回执均通过一致性校验。参考解（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/a233546a61c423e1/controls/attempt-001/oracle/result.json`） · 空补丁（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/a233546a61c423e1/controls/attempt-001/nop/result.json`）

element-web 首题的 GLM / Codex CLI 在原时限内交卷。原生 CLI 回合用时 706.694 秒，含容器准备及补丁导出的候选阶段为 766.95 秒，随后独立评分容器运行 101.39 秒。官方得分为 0/283，输出中的具名测试结果为零。Jest 在加载套件时找不到候选新增文件导入的翻译模块，因而不能将这项成绩解释成 283 次断言失败。候选回合另有一次工具进程发生 V8 堆内存耗尽。进程转储在导出前就已写入工作区，占 233,537,830 字节补丁的 99.9957%，其余三段源码差异共 9,951 字节。原补丁组成、工具事件与评分诊断（`$KIANA_EVALS_DIR/reports/element-web-aeabf3b1-glm-codex-original.json`） · 逐阶段用时（`docs/plans/logs/three-way-formal-usage.md#原生交互实际运行与独立验收耗时`）

同题 GLM 的三款原生 CLI 均在 50 分钟内返回。Kiana 与 Claude Code 的原补丁都通过了 283/283 项，Codex CLI 的原补丁得 0/283。按 Kiana、Codex CLI、Claude Code 排列，含准备与导出的候选阶段分别约 2,863、767、2,916 秒，随后的独立评分容器分别运行 163.10、101.39、157.66 秒。DeepSeek 的三个原补丁均在时限内通过 283/283 项。依相同产品顺序，候选阶段分别约 926、1,077、1,226 秒，独立评分分别为 157.01、160.56、163.49 秒。六次原始评分都有匹配的容器开始与退出记录。该结果对应一道题的一轮运行。本题原矩阵与逐席成绩（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/a233546a61c423e1/swe-pro-six-high-suite-dec01-a233546a61c423e1`） · 原补丁独立验收计时（`$KIANA_EVALS_DIR/reports/swe-original-grader-clocks-v1/trials`）

### Element Web 第二题的成绩、交付与补丁体积

12 月 2 日，`53b42e32` 的原参考补丁得 198/198，空补丁得 193/198。六份原候选补丁都通过 8 项修复目标和 190 项回归。每份评分器输出均列出全部 198 个必验名称，相对空补丁新增 5 个通过项。六席的原请求均有 high 档位记录。候选阶段包含准备、原生 CLI 和补丁导出，随后独立评分容器计时如下。原六席、对照与冻结协议（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/9ecaafdbee0be63a/swe-pro-six-high-suite-dec01-9ecaafdbee0be63a/protocol.json`） · 官方成绩（`docs/plans/logs/three-way-swe-results.md#逐份原补丁`） · 原评分容器事件（`$KIANA_EVALS_DIR/reports/swe-original-grader-clocks-v1/trials`）

| 网关模型 | CLI | 原补丁字节数 | 候选阶段（秒） | 评分容器（秒） | 主账按时交付 |
|---|---|---:|---:|---:|---|
| DeepSeek | Kiana | 6,938 | 282.05 | 118.66 | 通过 |
| DeepSeek | Codex CLI | 236,531,518 | 345.37 | 125.70 | 通过 |
| DeepSeek | Claude Code | 241,746,316 | 342.41 | 129.09 | 通过 |
| GLM | Kiana | 13,508 | 674.94 | 112.09 | 通过 |
| GLM | Codex CLI | 12,858 | 959.50 | 113.65 | 通过 |
| GLM | Claude Code | 240,429,247 | 432.94 | 125.62 | 待核，原生 CLI 退出 137 |

六份补丁合计 718,740,385 字节。其中 718,687,610 字节来自三个崩溃转储的 Git 二进制差异，分属 DeepSeek 的 Codex CLI、Claude Code 及 GLM 的 Claude Code。每个转储文件名中的 PID 均对应同席原生工具输出中因 V8 堆内存耗尽而崩溃的进程。导出器在独立 Git 索引里归集工作区改动，仍在目录内的转储因此随代码进入原补丁。功能得分取自这三份各含转储的原件。DeepSeek 的 Kiana 席也有工具进程发生 V8 堆耗尽，其最终补丁只含代码改动。逐份 SHA、路径字节数与原生日志证据（`$KIANA_EVALS_DIR/reports/element-web-53b42e32-original-patch-footprints.json`） · [原补丁导出实现](../../../evals/suites/engineering/swe-evo/run_candidate.py)

GLM 的 Claude Code 在 35 次 high 请求后留下满分补丁。工具进程首次 V8 堆耗尽之后，原生会话仍继续活动。一分多钟后，该候选容器达到统一的 2 GiB 内存上限，Linux 内核记录显示，内核因内存耗尽终止了 `claude` 进程，随后 Docker 记录退出码 137。候选阶段共 433 秒，当席限时为 3,000 秒。容器已自动移除，原生会话 PID 1 的启动时刻、该容器的唯一创建窗口、内核 cgroup 及退出时刻共同确认归属。原回执将异常记为待核，本次复核补充了退出原因。宿主、Docker 与原生会话的交叉证据（`$KIANA_EVALS_DIR/reports/element-web-53b42e32-glm-claude-native-oom.json`）

### Element Web 第三题的原生耗时与功能验收

`923ad432` 要求给房间摘要卡添加受实验开关控制的投票历史入口，打开对话框时传入当前房间 ID。空补丁获得 29/47，具名输出列出 29 项回归。六份正式原补丁都通过了 3 项修复目标和 44 项回归，两个模型下三款 CLI 均按时交付。六个容器均以退出码 0 结束，实际请求档位均为 high。原始需求（`$KIANA_EVALS_DIR/datasets/swe-bench-pro-66f9276/v2/tasks/instance_element-hq__element-web-923ad4323b2006b2b180544429455ffe7d4a6cc3-vnan/instruction.md`） · 协议与对照（`$KIANA_EVALS_DIR/runs/swe-pro-six-high-suite-dec01/tasks/cd62e3f3c10215c0/swe-pro-six-high-suite-dec01-cd62e3f3c10215c0/protocol.json`）

| 网关模型 | CLI | 原生容器（秒） | 含准备和导出的候选阶段（秒） | 独立评分容器（秒） | 原补丁字节数 |
|---|---|---:|---:|---:|---:|
| DeepSeek | Kiana | 364.01 | 366.07 | 59.80 | 5,151 |
| DeepSeek | Codex CLI | 324.66 | 326.81 | 61.35 | 5,360 |
| DeepSeek | Claude Code | 422.33 | 424.54 | 59.65 | 6,956 |
| GLM | Kiana | 251.95 | 312.21 | 75.18 | 241,819,537 |
| GLM | Codex CLI | 250.30 | 255.60 | 61.86 | 4,774 |
| GLM | Claude Code | 469.04 | 474.00 | 60.45 | 6,081 |

本题 GLM/Kiana 的 `core.95` 在补丁里占 241,815,015 字节，其余差异共 4,522 字节。该席候选阶段比原生容器多 60.26 秒，这个差额一并涵盖准备与导出，现有时钟无法再拆分。全套 SWE 已按同一规则统计各产品原补丁里新增的根目录 `core.<数字>` 二进制差异段，旧补丁保留原字节和原分数。补丁构成与容器事件（`docs/plans/logs/three-way-swe-results.md#原生候选容器的启动oom-与退出`） · 逐席原始数据（`$KIANA_EVALS_DIR/reports/formal-swe-360-artifacts.json`）

### Element Web 富文本编辑器选区恢复

`27139ca6` 要求把富文本编辑器里恢复选区的逻辑抽成可复用工具。冻结的参考补丁通过 152/152，空补丁通过 148/152。三款 CLI 搭配两个网关模型的六个试次均按时通过 3 项修复目标与 149 项回归，相对空补丁新增的四个通过项相同。六席共有 126 个可核的 high 生成请求。原始需求（`$KIANA_EVALS_DIR/datasets/swe-bench-pro-66f9276/v2/tasks/instance_element-hq__element-web-27139ca68eb075a4438c18fca184887002a4ffbc-vnan/instruction.md`） · 逐题官方成绩（`docs/plans/logs/three-way-swe-results.md#逐题官方标签`）

四席各出现两次容器级 OOM 事件，为 DeepSeek/Claude Code 及 GLM 下三款 CLI。六个原生 CLI 的实际退出码均为 0。DeepSeek/Claude Code、GLM/Kiana 和 GLM/Claude Code 各自的原补丁包含一个新增的根目录 `core.<数字>` 二进制差异段，分别占 248,121,015、244,287,933 和 243,814,567 字节。GLM/Codex CLI 的补丁为 2,691 字节。Docker 事件记录内存组所经历的情况，原补丁分析记录最后实际导出的内容。逐席容器事件与补丁构成（`$KIANA_EVALS_DIR/reports/formal-swe-360-artifacts.json`）

### 正式 SWE 的派发顺序与首请求

截至北京时间 12 月 2 日 01:55:30，首 12 道正式题中，DeepSeek 和 GLM 各有 6 题排在前组，三款 CLI 各有 4 题排在任务提交队列的首位。每题前三个工作目录在 0–2 毫秒内创建。按首个 HTTP 请求到达网关的时间，Kiana 在 11 题最早，Codex CLI 在 1 题最早，Claude Code 在 12 题均最晚。同题首尾相差 0.163–0.705 秒。请求文件的创建时间给出相同次序。现有记录无法精确到原生进程开始执行或后端开始推理的时刻，也无法估计这些差异对得分的影响。逐题时钟与冻结协议（`$KIANA_EVALS_DIR/reports/swe-dispatch-order-first12-v1.json`）

截点前正常完成六席的 10 道题都在前组第一份回执落盘后 0–2 毫秒创建第四个工作目录。8 题中，后组已有请求到达时，前组仍有后续请求。另有 1 题经历宿主中断和恢复，1 题在截点时刚开出前三席。比较耗时时，各席按自己的运行与评分时钟计算。[调度实现](../../../evals/suites/swe-pro/run_matrix.py) · 时钟快照（`$KIANA_EVALS_DIR/reports/swe-dispatch-order-first12-v1.json`）

### 三款 CLI 给模型的 SWE 题面

截至北京时间 12 月 2 日 02:52:58，前 14 道正式题的 84 个原席均已启动，其中 13 道已经收齐六份回执。83 席有可核的首个模型生成请求。在这 83 份请求中，传给模型的用户文本块均与该题冻结需求逐字符相同，包括换行和运行器对工作目录的替换。余下 1 席为 NodeBB `00c70ce7` 的 DeepSeek/Kiana，原请求存档缺失。该核对覆盖这 14 道题各席的首个请求。逐席题面审计（`$KIANA_EVALS_DIR/reports/swe-original-instruction-first14-v1.json`）

三款 CLI 提供给模型的上下文有所不同。Kiana 可核的 27 席仅有题面用户块。Codex CLI 的 28 席各附一个环境上下文用户块，Claude Code 的 28 席各附两个系统提醒用户块。审计分别复核了 83 份原请求及对应的 83 份元数据，保存题面与源文件摘要。其他系统消息、工具说明及后续对话属于各产品的真实运行环境。请求与协议的核对方法（`$KIANA_EVALS_DIR/reports/swe-original-instruction-first14-v1.json`）

### 本地模型转发中断与原试次恢复

12 月 1 日晚，正式模型转发端口一度拒绝 TCP 连接。北京时间 19:57:51 恢复了同一容器网段地址、上游及请求目录。原试次中，Dask 的 GLM / Claude Code 第二轮与 NodeBB `00c70ce7` 的 GLM / Codex CLI 都在原目录继续取得 HTTP 200。中断开始的精确时刻未知。现场记录覆盖服务恢复前六分钟和后两分钟，保留每个目录边界响应的原文件摘要。对受影响试次，应结合原生进程、补丁和独立评分判断归属。缺少响应或计费数据的请求按缺失处理。服务恢复及逐试次边界证据（`$KIANA_EVALS_DIR/jobs/wiretap-continuity-dec01-1957/boundary.json`）

Dask 的 GLM / Claude Code 第二轮在 90 分钟上限后仍留有原生 Claude 进程。工作区实际冻结比依据容器启动计算的截止上界晚 109.21 秒。排除 `.git` 后，有 55 个现存文件的修改或状态变更时间晚于该界限；时间戳本身不足以重建截止时的文件内容。这轮按时交付记为超时，晚冻工件另行验收。余下七个从未派发的 Dask 身份沿用相同镜像、原始执行器和官方评分器。恢复时逐一确认它们没有已有候选目录或请求记录，并保存先前 16 份补丁或评分文件的摘要。原轮时限证据（`$KIANA_EVALS_DIR/jobs/wiretap-continuity-dec01-1957/dask-glm-claude-r2-deadline.json`） · 冻结现场（`$KIANA_EVALS_DIR/jobs/wiretap-continuity-dec01-1957/dask-glm-claude-r2-postdeadline-stat.json`） · 原计划与续跑登记（`$KIANA_EVALS_DIR/jobs/dask-native-continuation-dec01/admission.json`）

对同轮两个保留工作区，用原镜像和冻结导出程序取得 Kiana 的 12,742,613 字节补丁和 Claude Code 的 112,082 字节补丁。两份均单独送入原 SWE-EVO 评分器，均在合并官方测试补丁时停止，未生成目标或回归成绩。Kiana 的按时交付状态缺少证据。Claude Code 的墙钟超时可证，但已发生的网关中断对其结果有何影响无法区分。Kiana 留存补丁复评（`$KIANA_EVALS_DIR/jobs/wiretap-continuity-dec01-1957/frozen-actors/evo-dask-high-formal-dec01-a__glm-5.3-flash__kiana__r2/retained-grade.json`） · Claude Code 留存补丁复评（`$KIANA_EVALS_DIR/jobs/wiretap-continuity-dec01-1957/frozen-actors/evo-dask-high-formal-dec01-a__glm-5.3-flash__claude-code__r2/retained-grade.json`）
