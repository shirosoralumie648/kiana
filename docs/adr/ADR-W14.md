# ADR-W14 本地审计、用量留存与脱敏

> 当前模块归属。无头输出及 RPC 审批由 `kiana-server` 承载，文档事务归 `kiana-core::storage`。D4 审批对照实现与测试在 `kiana-evals`。

## 状态

已决策（PRD v2.2 强制前置，实施状态见正文）。对应 PRD §6.1、§8.2、§10.4、§11.3、§14.2。Work 状态提交、Context Compiler、人工验收特批和云侧导出边界见 [ADR-W01](ADR-W01.md)、[ADR-W03](ADR-W03.md)、[ADR-W08](ADR-W08.md)、[ADR-W13](ADR-W13.md)。[Master PRD v2.2](../specs/KIANA_MASTER_PRD_v2.md)

## 背景与约束

当前有 `ContextRevision`、Protocol v3 审批提交、与会话并列的权限拒绝日志、子代理工具证据以及独立的 Ed25519 签名收据类型。现有 `<session>.audit.jsonl` 使用短文件锁与尽力写入，观察流会在锁竞争时跳过一条。`ToolReceipt` 签名已有构造及验签函数，统一生产签发仍需接线。`--log-prompt-usage`、统一审计索引及以下配额是设计决定。目标产品默认关闭外部遥测，企业策略可进一步收紧。 [权限审计](../../crates/kiana-session/src/permission_audit.rs) · [签名收据](../../crates/kiana-session/src/receipt.rs) · [遥测配置适配](../../crates/kiana-session/src/agent_session/telemetry_settings.rs)

## 架构决策

1. **记录权威提交及其可重建投影。** Work 事件、审批授权与消费、证据收据首先由各自权威事务提交。按提交顺序从源事件投影到本地追加审计流，索引可重建且受账号、会话、Work 和设备的读权限约束。统一信封包含 `schema_version`、事件类型、来源、事件 ID、时间、所属范围、可用的权威序号以及因果引用。不同流的序号按来源解释，不比较不同流的本地时间以裁定冲突。投影以 `(source, source_event_id)` 去重，记录 checkpoint 和缺口，并从权威水位补投。敏感审批绑定必须先写入可恢复权威记录才能使用，查询端索引故障可补投，缺失权威提交则阻断本次能力授予或消费。
2. **相关联的证据只保存必需元数据。** `ContextRevision` 持有 revision ID、作用域、策略版本、来源引用和纳入/排除的原因码、Token 估算、最终请求摘要，并和 Provider 请求尝试 ID 关联。审批日志记录审批 ID、Work/Run/attempt、动作摘要、决定及 `decision_seq`、签发者和作用域、策略版本、有效期、原因及消费结果。工具执行完成由可信宿主产生签名 `ToolReceipt`，绑定参数摘要、输出摘要、决策摘要、会话与签发密钥 ID，Work/Run/attempt 和工具调用 ID 通过有权限的审计信封关联。签名针对固定的规范编码字段，投影保留完整签名字段以供本地验签，跨信任边界另产脱敏派生记录。签名只能证明宿主的记录来源，验收结论继续依赖独立机器证据。旧子代理证据保留原始类型和来源，缺少签发时显示未知，不补造签名。
3. **`--log-prompt-usage` 仅追加本地用量。** 目标入口为 CLI Headless 的 Print/JSON/RPC 共用配置解析。从 Provider 的真实请求尝试结束与用量归集边界取得模型/Provider 标识、请求尝试 ID、输入/输出/缓存 Token、延迟、货币、金额来源和数值。金额使用带货币的定点值，区分账单已报、按费率估算与未知。失败重试只有真实请求才独立记账，重复流事件按请求尝试与 usage 终态去重，避免累计流中间快照产生多计。缺真实返回值时显式标记未知。提供独立的本地只读耗时与成本摘要，按 Provider、模型和请求用途聚合，显示重试及缓存占比，并保留未知用量计数。其落盘不改变 stdout 机器协议，开启用量日志不会同时开启内容采集、OTLP 或错误上报。
4. **入队、落盘与导出均按字段白名单。** Prompt/系统指令、思考内容、原始命令/参数及输出、凭据和审批令牌、Cookie、私钥、文件正文、完整本机路径、项目私有地址不得进入审计或用量流。原因优先保存稳定枚举和授权范围内的脱敏短文本，拒绝原始请求头、环境及工具正文。留存前检查嵌套内容及字符串长度。对照用的规范摘要留在本机保护域，导出用按域键控的关联 ID 或聚合计数，避免低熵内容通过公开摘要被关联。明确开启的导出还需通过出站 ACL、遥测档位、相同字段红线和服务端二次校验，按管道最小披露。临时会话正文、关联 ID 和逐请求用量不写入持久审计或远程遥测。
5. **本地轮转、配额和丢失可观测。** 会话旁旧兼容读路径保留，新的查询流按类型落在用户受保护的状态目录，只允当前用户或授权服务访问。`ContextRevision` 投影和显式用量流各保留 **30 天 / 64 MiB**，审批与签名工具收据投影合计保留 **90 天 / 128 MiB**，每段 **8 MiB** 或 UTC 日期切换时轮转，先到即执行。单条记录上限 **64 KiB**，超限时只保存必需字段及截断原因，不允许用原始文本回填。锁内轮转、落盘已封段序号区间与校验摘要，清理最旧封段并标记保留水位，崩溃重启时校验尾段恢复完整记录。策略按企业留存、合法保留和已批准例外处理锁定证据，滚动预算只淘汰查询投影，不删除仍被运行中 Work、待验收或法规保留引用的权威记录。磁盘满或队列背压须有脱敏诊断和丢失计数，导出失败不阻塞正常生成。安全授权仍按第一项的权威提交门槛执行。

## 备选方案与权衡

| 方案 | 取舍 |
| --- | --- |
| 直接把有界工具参数和 Prompt 全量导入一个远程表 | 复盘方便，但给每次读取扩大凭据与多 Work 数据的暴露面。以原因码、版本和关联 ID 支持查询，在已授权的本地证据库复核。 |
| 任意审计写入都阻塞主线，或所有记录都只尽力写 | 前者把审计检索的可用性耦合到生成，后者让敏感授权无法追溯。权限证明必须先提交，查询与遥测投影有界并可补投。 |
| 用 `/stats` 的分支汇总代替逐请求用量 | 可展示会话总量，但不能核对失败尝试、缓存或切换 Provider 后的成本。按尝试 ID 归集，再以会话或 Work 聚合。 |

## 代码落位与不变量

| 所有者 | 现有落位和实施责任 |
| --- | --- |
| `kiana-session` | `work_context::ContextRevision` 与 `last_context_revision` 提供编译元数据，`work_d4::approval_v3::{ApprovalStoreV3,DecisionReceipt}` 提供批准及消费 CAS，`permission_audit::append` 保留历史拒绝日志的兼容入口。统一投影由这些带类型的来源接线，批准令牌始终留在宿主。 [上下文](../../crates/kiana-session/src/work_context.rs) · [审批](../../crates/kiana-evals/src/work_d4/approval_v3.rs) |
| `kiana-session`、`kiana-core::storage`、`kiana-core` | `receipt::{ToolReceipt,sign_tool_receipt,verify_tool_receipt}` 是 Ed25519 签名边界，`subagent::result::ToolReceipt` 是独立的执行证据类型。查询流只使用批准摘要与签名元数据，禁止拷入证据类型的 `arguments` / `output`。用 durable 提交水位补投并复用 `kiana-core` 现有脱敏和锁原语。 [签名](../../crates/kiana-session/src/receipt.rs) · [执行证据](../../crates/kiana-session/src/subagent/result.rs) · [Durable ADR](durable.md) · [脱敏原语](../../crates/kiana-core/src/artifact_store.rs) |
| `kiana-coding-agent`、`kiana-server`、`kiana-agent-core`、`kiana-ai` | 从 `cli::args` 向 `print_mode::PrintModeOptions` 与同一 Headless 宿主传递目标选项。`kiana-agent-core::session_telemetry::SessionTelemetry` 与 `kiana-ai::types::{Usage,UsageCost}` 是来源，输出在审计旁路完成，保留 stdout 的 JSONL framing。 [CLI](../../crates/kiana-coding-agent/src/cli/args.rs) · [Print](../../crates/kiana-server/src/print_mode.rs) · [用量](../../crates/kiana-ai/src/types.rs) |
| `kiana-telemetry`、独立云 Worker | `privacy_pipelines::{PrivacyRedactor,TelemetryPipeline}` 和 OTLP exporter 的隐私过滤是导出边界，`telemetry_ingest.ts` 对准入和字段进行服务端复检。保持本地 ACL、导出权限和企业上限，即便档位为 `Full` 仍执行红线脱敏。 [隐私管道](../../crates/kiana-telemetry/src/privacy_pipelines.rs) · [OTLP 隐私](../../crates/kiana-telemetry/src/otel/exporter/privacy.rs) · [云端接收](../../../kiana-cloud/worker/src/telemetry_ingest.ts) |

导出、崩溃报告、诊断重试、索引重建和本地轮转共用同一套准入字段，脱敏操作先于持久化和任何跨设备动作。权威审计保留必要访问控制，签名标识和时间字段不会被遥测开关赋予自动出网权限。

## 兼容性与回滚

历史 JSONL、Protocol v3 和签名载荷均保持原版本规范，新投影以版本字段做可加性迁移。`decision_seq`、64 位序号等跨 JavaScript 边界按对应 wire 契约保精度。旧记录缺失的字段以未知处理。切回时关闭新视图、用量写入或导出，保留源记录和最后成功水位，必要时以只读方式重建。签名公钥保留到引用它的最后一条审计记录到期，旧 writer 无法理解新增安全记录时先冻结相关写入，避免漏记授权。配额或存储故障不得通过扩大采集、开启明文日志或外发日志绕过。

## 可执行验证门禁

现有源码回归入口覆盖分流、脱敏、上下文与审批证据。这些用例可作为实现起点。

```bash
cargo test --locked -p kiana-telemetry --test privacy_pipelines --test otlp_privacy --test memory_bounds
cargo test --locked -p kiana-session --test signed_tool_receipt --test work_context_projection
cargo test --locked -p kiana-evals --test work_d4_trust_approval
cargo test --locked -p kiana-server --test work_d4_rpc_approval --test stdout_cleanliness
```

目标入口接通后，从 Print/JSON/RPC 各执行一次同一受控 Provider fixture，比较使用与不使用 `--log-prompt-usage` 的 stdout，断言协议结构一致且只有显式开启产生本地记录。对成功、重复流、失败重试、取消及无 usage 返回验证每个尝试最多一次、缺数据标记未知，并按不重复的尝试记录核对本地摘要。以缩小配额和控制时钟触发轮转与清理，以注入磁盘满及重启验证读者仅见已封段或完整尾段、投影可回补、没有权威记录的敏感动作无法执行。捕获本地文件、诊断包、OTLP 和云接收器，用经授权的测试秘密标记检查原文出现次数为零。验证锁竞争、乱序重放、签名篡改、跨 Work 查询与临时访客均有预期拒绝或缺口结果。上述产品验证留待功能实施执行。
