# 三方评测的配置与可比性

`$KIANA_EVALS_DIR` 指向本地持久化评测数据根目录。运行复核命令前，将 `KIANA_EVALS_DIR` 设为保存这些原始回执与工件的目录。

已在断网、只读的正式工具镜像中核对 Kiana、Codex、Claude 与 Codex code-mode host 四个二进制的 SHA-256。Kiana 的摘要为 `5831252c38bbb261a8b1a7160a6157f8ba3914d3a0a59da0ec51403754402290`。该镜像没有记录源代码修订号的 OCI 标签，复现时应使用实测镜像或二进制摘要定位版本。[四个二进制与正式镜像的绑定](evidence/three-way-native-binaries.json)

北京时间 13:47 首次冻结两模型的网关元数据。16:11 再次请求同一网关，两模型的 ID、上下文上限、输出上限、原生端点、价格和思考档位六个字段均相同。此后每 30 分钟留一份相同字段的观测。该接口能揭示公开配置变化，后端权重修订仍需服务商提供独立版本号。冻结配置（`$KIANA_EVALS_DIR/runs/model-effort-probe-dec01-a/gateway-models.json`） · 历次核对（`$KIANA_EVALS_DIR/reports/gateway-metadata-observations.jsonl`）

正式切换轨与私有工程轨冻结了同一原生工具镜像 `sha256:a65a82addfe04a95aa0b6c75197c3d517b77356a1a3c46c9b8a547308a38b648`。在该镜像内关闭网络执行三个客户端的 `--version`，得到下表版本。独立 Harbor 连通性探针中的 Kiana 和 Codex 版本相同，Claude Code 为 **2.1.333**。公开工程与 SWE 的任务镜像另有自己的冻结记录。正式切换冻结计划（`$KIANA_EVALS_DIR/runs/work-switch-formal-high-dec01-a/plan.json`） · 私有工程冻结计划（`$KIANA_EVALS_DIR/runs/heldout-engineering-high-a/plan.json`） · Harbor 版本回执（`$KIANA_EVALS_DIR/runs/frozen-harbor-probe-dec01-a/jobs/claude-code/8f9e2050f1f00e292889379be9354457a5fe20edf77db788e030d1e9c7160b51/2026-12-01__13-33-15/write-probe__xP4P4M9/result.json`）

| 客户端 | 模型协议 | 客户端上下文证据（token） | 样本中单次请求的输出额度 |
|---|---|---|---|
| Kiana 0.1.0 | Messages | 两模型的原生 provider 配置均载入 1,000,000，实际溢出边界未测 | DeepSeek 38,400，GLM 39,321 |
| Codex CLI 0.172.0 | Responses | 两模型的原生 `token_count.info.model_context_window` 均为 **258,400** | 请求省略输出上限字段，有效输出上限未知 |
| Claude Code 2.1.332 | Messages | 两模型的原生结果 `modelUsage.contextWindow` 均为 **1,000,000** | 请求和 CLI 的 `maxOutputTokens` 均为 32,000 |

网关模型配置给 DeepSeek V4.1 Flash 和 GLM 5.3 Flash 均登记 1,000,000 上下文，分别登记 128,000 和 131,072 最大输出。表中数据来自正式 `calendar-capacity` 的两模型、三产品、串行与切换共 12 个完成试次。三方首个请求都传入 `high`，其中 Messages 使用 `output_config.effort`，Responses 使用 `reasoning.effort`。没有进行窗口边界压测，客户端对历史内容的压缩时点也可能不同。[网关配置](../../../evals/adapters/harbor/gateway_models.json) · DeepSeek 试次目录（`$KIANA_EVALS_DIR/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__calendar-capacity__m1__r1`） · GLM 试次目录（`$KIANA_EVALS_DIR/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__calendar-capacity__m2__r1`）

**会话恢复。** 串行顺序为 A/A/B，切换顺序为 A/B/A。每个试次的三个阶段共享同一工作目录。Kiana 在一个原生会话中创建两个 Work，每阶段执行 `/work use` 和 `/work focus`，运行器核对返回的 Work 身份。Codex 和 Claude Code 分别以 `codex exec resume` 和 `claude --resume` 回到 A 的原生会话，B 使用第二个会话。12 份回执全部确认两次 A 的会话身份一致，4 个 Kiana 试次还确认两次 A 的 Work 身份一致。得分衡量这些真实恢复机制下完成工作的表现。[原生恢复实现](../../../evals/tools/native_work.py) · [切换与文件检查点实现](../../../evals/tools/run_native_switch.py) · Kiana 切换回执（`$KIANA_EVALS_DIR/runs/work-switch-formal-high-dec01-a/work-switch-formal-high-dec01-a__calendar-capacity__m1__r1/kiana/switch/receipt.json`）

**工具与并发。** 12 个试次的 196 个响应中，Kiana 有 70 个，调用过 `bash/read/edit/write/ls/find`。Codex 有 60 个，工具调用为 `exec_command`。Claude Code 有 66 个，调用过 `Bash/Read/Edit/Write`。三者的请求也分别向模型提供了 `task`、`multi_agent_v1.spawn_agent`、`Agent`，这个样本里没有委派调用。Codex 每个请求均允许 `parallel_tool_calls`。按这 12 份回执的起止时间，调度器实际最多同时运行 4 个独立试次，单个模型区块最多 2 个。该并发数描述独立试次的重叠，单次试验内部的工具调用与子 agent 单独计数。[录制器摘要字段](../../../evals/tools/wiretap_proxy.py) · [正式调度器](../../../evals/suites/work-switch/formal/run_matrix.py)

Pydantic 的 DeepSeek 高思考校准提供了一例真实委派。Kiana 第 147 个模型响应调用 `task` 并选择 `explore`，随后第 148–212 个请求只提供 `find/grep/ls/read`，共 65 次。原生工具回执记录子任务耗时 168.439 秒，终态为 `failed`。这组调用计入该试次的请求记录，与父任务共用一个计时区间。单个案例无法估计各产品的委派成功率。Pydantic 校准冻结计划（`$KIANA_EVALS_DIR/runs/evo-pydantic-high-cal-b/plan.json`） · 该试次回执（`$KIANA_EVALS_DIR/runs/evo-pydantic-high-cal-b/evo-pydantic-high-cal-b__deepseek-v4.1-flash__kiana__r1/receipt.json`）

正式大型工程的 108 席现按原生会话逐席核对。观察表给出三家的工具可用性、模型请求创建的次数、原生工具返回、已知启动数，以及能够通过子会话身份核实的请求或并发。表中另列客户端明确报告零启动的试次，供区分实际观测的零值与缺证。正式大型工程委派观察（`docs/plans/logs/three-way-engineering-delegation.md`）

**TinyDB 正式工程，Claude Code × DeepSeek，第 1 次。** 25 个 HTTP 请求中，24 个调用 `POST /v1/messages`，全部声明 `high` 并返回 200。唯一缺少 effort 的第 4 个请求调用 `POST /v1/messages/count_tokens`，返回 200，记录的生成文本、推理字符和工具调用数均为 0。该端点用于计数，Claude 的原生终态也记录了 0 个子 agent。仅凭这些元数据无法确定客户端为何在此时估算长度。独立工程验收通过，冻结协议要求每个请求都能确认档位，因此主结果仍为 `unverified`。[脱敏路由与来源哈希](evidence/tinydb-905f3021-request-routes.json) · 逐请求档位（`$KIANA_EVALS_DIR/runs/heldout-engineering-high-a/trials/905f3021dbd2eac93d3a76fc8c48bef0f8fed3486bbc76a533591807106696fc/requests.json`） · 试次回执（`$KIANA_EVALS_DIR/runs/heldout-engineering-high-a/trials/905f3021dbd2eac93d3a76fc8c48bef0f8fed3486bbc76a533591807106696fc/receipt.json`）

三方统一的独立复核逐条检查生成端点、请求与返回的模型别名、实际 effort 和上游终态。上述 TinyDB 试次的 24 个生成请求计得 1,449,199 个逻辑 token，按冻结网关费率合计 0.3476044 美元。计数端点的用量与费用未知。另一种现象出现在 Codex 的 Responses 流。上游已返回匹配模型、成功终态和完整用量后，写回客户端仍可能遇到断连。复核保留这项连接诊断，产品交付继续依原生回执与外部验收判定。[独立复核入口](../../../evals/tools/review_inference.py)

**Pydantic 和 durable queue 的档位对照。** Pydantic 的 high 与 ultra 冻结清单中，五项工具文件只有 `native_work.py` 的 SHA 不同。找到与两套 SHA 分别完全吻合的归档源码后，逐行比较只有一处变化，工作区复制由跟随符号链接改为保留符号链接。Pydantic 的同一份 base archive 有 489 个普通文件、60 个目录，符号链接与硬链接均为零。实际按两种方式复制的目录摘要相同，12 个真实 actor 工作区的初始 Git tree 也全部为 `85ee862301d0cfdf3c1bc968bad88277dae8ad6e`。因此可以保留原始文件 SHA 差异，同时把这 12 格用于工作区等价的配对分析，无需为这行复制逻辑复跑。另一项会影响“所有生成请求都使用指定档位”的解释。Kiana 的 DeepSeek high 试次含 65 次未声明 effort 的子 agent 生成请求。分析端到端产品表现应保留这项行为，分析严格推理档位时应单列。[归档源码、输入与 12 个工作区的核验记录](evidence/effort-profile-native-source-drift.json)

durable queue 的两模型、三产品、三档共 18 格使用同一任务树与客户端镜像。六份 manifest 和总调度计划均未登记宿主 `native_work.py` 的文件 SHA，无法逐格证明加载的源码版本。冻结种子只含 `SPEC.md` 与 `queue_cli.py` 两个普通文件，切换复制方式得到同一目录摘要。因此已发现的符号链接改动同样无需另作复跑。报告应保留宿主工具版本的证据缺口。[六份 manifest 与种子核验](evidence/effort-profile-native-source-drift.json) · durable queue 调度计划（`$KIANA_EVALS_DIR/runs/work-calibration-dispatch-dec01/plan.json`）
