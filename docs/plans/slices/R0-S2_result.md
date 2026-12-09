# R0-S2 Phase IV 执行证据对账

实盘日期为 **2026-12-04（北京时间）**。以[项目总计划 §7、§8.1–8.2](../PROJECT-MASTER-PLAN.md#当前执行证据与未收口范围)、[v1.0 施工切片总表](../plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md)、[Phase IV 原施工表](../plan/2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md)和[新 UI/UX 规格](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md)确定版本归属。文件身份与续接队列见[执行证据台账](../PROJECT-EXECUTION-LEDGER.md)。

## 1. 实盘口径与基线

- 初次实盘 `W20`–`W27` 有 **60 份任务书、33 份报告、27 份任务缺同名报告**。其中 3 项由 Batch 0 收口，另外 24 项含 2 份已移交的旧 UI 任务和 22 份待续接任务。复核时 Batch 0 新增三份同名报告，计 36 份报告、24 份缺同名结果，新增回执见 §2.1。`W22-S13`、`W24-S7` 是额外两项原计划身份，后者已有子片 `W24-S7a`。旧 Phase I 的 `W2-S*` 不计入本次盘点。
- 比较各任务书与相应 crate `src/**/*.rs` 现存文件的修改时间，再用源码内容核对行为。较新文件数仅反映实盘时间戳，预先存在的底层能力亦可复用。「部分已存在底层能力，待按新队列续接」反映可指认的源码，宿主接线、测试与产品验收需各队列留证。22 项均找到与任务目标直接相关的既有能力，均缺同名结果。全量报告行均记载原报告时点的证据。
- `kiana` 分支 `integration-hardening`，HEAD `f2831ea6a3ae868f52fd2492042db1c73f8825d8`。开始取样的工作区有 1,126 项已修改、72 项已删除、1,901 项未跟踪（取样排除本次两处输出，工作树有平行施工）。`../kiana-cloud` 分支指向 `main`，HEAD 尚未形成提交；只读状态列出 120 个未跟踪路径，未找到该仓 Cargo/JS 锁文件。
- 工具链实测为 Rust/Cargo `1.99.1`（Linux x86-64）、cargo-nextest `0.9.151`、Node `26.12.1`、npm `11.20.0`、Python `3.10.12`。当前文件 SHA-256 如下。

| 锁文件 | SHA-256 |
|---|---|
| `Cargo.lock` | `e4fd9de15c134793f66b32369359a698e5a43b1f5aa2987b85a5dc965ff29a21` |
| `desktop/Cargo.lock` | `d76c62b028abf4fc97916898767750e94496738f0879061fc8c94336ba45c0fa` |
| `desktop/ui/package-lock.json` | `5d19c6620f566bcc96cc17f8c044ef32221b858bd9eb90f7de3c0a08f028779d` |

## 2. 27 项缺结果任务及两项原计划移交

### 2.1 Batch 0 在途代码

| 任务 | 任务书 → 最新源码（北京时间） | 较新源码文件 | 源码和收口边界 | 归属 |
|---|---|---:|---|---|
| [W20-S15](W20-S15_task.md) | 12-03 13:22:00 → 12-04 13:19:07 | 19/152 | `JsonlStorageOptions::default` 已含 `fsync: true`，`read` 已声明 `ReplayPolicy::Safe`。按 Batch 0 校准 `PM-DUR-04/05/06` 的审计含义及文案，复跑并补报告。[持久化默认](../../../crates/kiana-durable/src/storage/jsonl/storage.rs#L293) · [read](../../../crates/kiana-durable/src/tools/read.rs#L809) | v1.0 `R0-S1`，在途代码收口中（已由 Batch 0 派发收口） |
| [W20-S16a](W20-S16a_task.md) | 12-03 13:22:02 → 12-04 13:22:34 | 14/67 | 已有 `KIANA_OFFLINE` 布尔解析、提示及 release notes SemVer 优先级排序。代理与诊断、残留文案及全组回归由 `R0-S1` 收口。[离线](../../../crates/kiana-core/src/config/env_bool.rs#L80) · [排序](../../../crates/kiana-core/src/release_notes.rs#L176) | v1.0 `R0-S1`，在途代码收口中（已由 Batch 0 派发收口） |
| [W23-S3](W23-S3_task.md) | 12-03 13:44:07 → 12-04 13:23:15 | 56/82 | 已见 `2024-11-05` HTTP+SSE transport 与 Elicitation/Sampling 等接口。`R0-S1` 复核在途改动、原计划记录的 10 处 MCP ratchet、宿主实网及回执。完整生态联动与真实注册归后续队列。[传输](../../../crates/kiana-mcp/src/transports/streamable_http/mod.rs#L348) · [交互接口](../../../crates/kiana-mcp/src/client/mod.rs#L154) | v1.0 `R0-S1`，在途代码收口中（已由 Batch 0 派发收口）；完整生态为 v1.1 `R3a` |

原计划中的 45/14/52 是其编制快照，本表统一按 12 月 4 日 13:23 复核时的 `src/**/*.rs` 统计。其余 24 份任务的对应 crate 在本次取样下均无晚于任务书的 `src/**/*.rs` 文件。

**13:26 回执复核**。三份报告来自并行 `R0-S1`，均登记为有报告、验收待收口。

| 新回执 | 已记录证据 | 待收口 |
|---|---|---|
| [W20-S15](W20-S15_result.md) | 单 crate Clippy、四个定向回归、当次全仓架构/Serde 通过。全仓 CPO strict 退出 1，另有 101 项片外存量。 | `R0-S1` 补完整 nextest 退出码；`R1b/REL-S1` 核当前全仓 CPO strict。 |
| [W20-S16a](W20-S16a_result.md) | 格式、当次架构/Serde 与 crate 内 CPO 通过。下游 `/release-notes all` 文本/JSON 快照仍为旧升序，参数提示仍旧。 | `R0-S1` 补 Clippy/nextest 退出码；v1.0 `R1b/U3` 核下游快照与提示。 |
| [W23-S3](W23-S3_result.md) | 报告记载当次全仓架构/Serde 与常规 CPO 检查通过。 | `R0-S1` 的 Clippy、nextest 因等待共享构建锁仍待定；按宿主实网可用性核对 TCP 结果。 |

### 2.2 旧 UI 规格移交

以下四项均**已转交 `U1–U3` 整体换壳重构，停止在旧裸壳上补丁**。保留 W22-S2、W22-S3、`kiana-theme` 和宿主现有底座供新壳使用。接管依据为[总计划 §8.1](../PROJECT-MASTER-PLAN.md#81-对外发布版本切分与总顺序)及[新 UI/UX 规格](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md)。

| 旧身份 | 文件实盘 | v1.0 接管 |
|---|---|---|
| [W21-S4](W21-S4_task.md) | 有任务书、缺同名结果 | `U1–U3`，桌面组件与终端同构交互 |
| [W21-S11](W21-S11_task.md) | 有任务书、缺同名结果 | `U3`，交互壳、首跑与统一输入槽 |
| `W22-S13` | 原计划身份 | `U3`，首跑交互和 TUI 驾驶舱 |
| `W24-S7` | 原计划父片，保留 [W24-S7a](W24-S7a_result.md) 子片报告 | `U1/U2` 接管 Desktop/Tauri 与 IDE；`REL-S3` 核验真机 |

### 2.3 其余 22 项的源码证据与队列

下表 22 行的统一状态为**部分已存在底层能力，待按新队列续接**。版本列以旧任务剩余范围为准，也指出已纳入近期切片的依赖。

时间列为 12 月 3 日北京时间，左为任务书 mtime，右为该 crate 最新 Rust 源码 mtime，精确到秒。

| 任务 | 任务书 → 最新源码 | 已见源码与续接项 | 版本与队列 |
|---|---|---|---|
| [W20-S16b](W20-S16b_task.md) | 13:23:37 → 01:44:45 | SSH 探测已将 host-key 失败单独返回，子进程已设 `kill_on_drop`。超时、鉴权和不可达仍可触发 Windows 回退，错误保留 Node 兼容形状，daemon 上传仍一次性写入，需接阶段/字节进度与主动取消。[探测](../../../crates/kiana-env-client/src/ssh/platform.rs#L212) · [进程](../../../crates/kiana-env-client/src/ssh/process.rs#L182) · [上传](../../../crates/kiana-env-client/src/ssh/daemon.rs#L185) | v1.0 `R1b` Stage 0；真实远端闭环归 v1.1 `R4b` |
| [W20-S17a](W20-S17a_task.md) | 13:23:39 → 02:03:18 | 已解析 `web_fetch` 的规范化主机，已有词法切分和少量安全环境前缀；审批摘要仍只写 `Network: yes`，开发变量覆盖有限，危险确认键和引用字面量回归待核实。[主机与摘要](../../../crates/kiana-permissions/src/request.rs#L193) · [前缀](../../../crates/kiana-permissions/src/command/matching.rs#L10) | v1.0 `R1b` 审批默认、`R1c` 安全回归，交互验收接 `U1/U3` |
| [W20-S17b](W20-S17b_task.md) | 13:23:41 → 08:07:48 | 已有只读 doctor、修复前备份和 `.trash` 清理/恢复。修复入口仍直接执行，统计仍按固定日长分桶且坏文件只计数，默认 `keep_named` 为空；补逐文件预览、完整诊断、本地时区和命名会话默认保护。[doctor/repair](../../../crates/kiana-session-core/src/session_manager/doctor.rs#L127) · [统计](../../../crates/kiana-session-core/src/stats.rs#L153) · [留存](../../../crates/kiana-session-core/src/session_retention.rs#L14) | v1.0 `R1b`，诊断接 `REL-S2` |
| [W20-S18a](W20-S18a_task.md) | 13:23:44 → 02:18:41 | 已有恢复附件、确定性 fallback、文件去重与部分 `file_path` 识别。Plan/Skills 仍在 `trust="untrusted"` 附件并按字符预算截断，fallback 仍取最后一条用户消息，主文件提取仍只读 `path`；补可信恢复和 token 预算、首尾工具禁令、路径字段和自救提示。[恢复](../../../crates/kiana-compaction/src/recovery.rs#L323) · [fallback](../../../crates/kiana-compaction/src/fallback.rs#L194) · [文件提取](../../../crates/kiana-compaction/src/utils.rs#L375) | v1.0 `R1b` 止血、`R2` 压缩/handoff 路径 |
| [W20-S18b](W20-S18b_task.md) | 14:09:28 → 05:01:58 | 已有 strict schema 诊断、键位迁移和 reload。坏 JSON 仍可用空绑定覆盖上次有效值，旧认证错误仍在；待接单键精确诊断、登录文案、键位保底、CPO 与 W22-S2 两个环境变量登记。[strict](../../../crates/kiana-config/src/settings/strict.rs#L739) · [键位重读](../../../crates/kiana-config/src/keybindings/mod.rs#L1106) · [认证错误](../../../crates/kiana-config/src/auth/storage.rs#L306) | v1.0 `R1b`，配置/交互接 `R2/U3` |
| [W20-S18c](W20-S18c_task.md) | 13:23:48 → 02:21:08 | HTTP Hook 已解析 `if`/`once`/`statusMessage`，`if` 有独立别名正规化。事件 matcher 的精确匹配仍区分大小写，正则按原样编译，HTTP 解析未显式处理 `async`；补统一匹配、校验、诊断与链接。[HTTP 配置](../../../crates/kiana-hooks/src/config/handlers.rs#L134) · [if](../../../crates/kiana-hooks/src/if_condition.rs#L32) · [matcher](../../../crates/kiana-hooks/src/matcher.rs#L95) | v1.0 `R1b` 止血；Hooks 2.0 宿主生态归 v1.1 `R3a` |
| [W21-S1](W21-S1_task.md) | 13:45:21 → 02:45:21 | Sidecar 稳定健康后已重置重试预算；用户取消仍映射 `Invalid`，相同版本仍判 Downgrade，需复核错误路径和更新反馈。[sidecar](../../../crates/kiana-desktop-core/src/sidecar.rs#L365) · [取消](../../../crates/kiana-desktop-core/src/host_link.rs#L80) · [更新策略](../../../crates/kiana-desktop-core/src/update_policy.rs#L159) | v1.0 `R1b`、`U1-S1` 宿主接线 |
| [W21-S2](W21-S2_task.md) | 13:45:24 → 02:48:04 | 主题目录已有排序与目录/单文件诊断；自定义主题仍从 dark 补齐缺失项，旧 schema 报错和失败回退/提示需核对。[主题目录](../../../crates/kiana-theme/src/theme.rs#L1295) · [回退](../../../crates/kiana-theme/src/theme.rs#L1588) · [旧报错](../../../crates/kiana-theme/src/theme_schema.rs#L625) | v1.0 `R1b`、`U3-S1` 主题兼容 |
| [W21-S3](W21-S3_task.md) | 13:45:26 → 02:58:36 | 危险审批已有 Reject-first，超时仍合并到取消且单一 scope 仍会弹选项；需补状态区分和审批交互。[审批卡](../../../crates/kiana-ext-api/src/ui/permission_card.rs#L38) | v1.0 `R1b`、`U1/U3` 审批交互 |
| [W21-S5](W21-S5_task.md) | 13:45:32 → 03:13:41 | HTML 已有思考块折叠与剪贴板函数；内存会话仍拒绝导出，现有目标会截断写入且工具预渲染仍有旧报错。[模板](../../../crates/kiana-export/src/assets/template.js#L2073) · [导出](../../../crates/kiana-export/src/index/session_export.rs#L155) · [写入](../../../crates/kiana-export/src/index/node_fs.rs#L44) · [渲染](../../../crates/kiana-export/src/index/tool_prerender.rs#L154) | v1.0 `R1b` Stage 0；完整生态导出归 v1.1 `R3a` |
| [W21-S6](W21-S6_task.md) | 13:45:35 → 04:58:31 | Notebook 已分离文本和 PNG，分页有条件生成续读提示，部分行号/预算边界仍无提示；单 edit 尚无 `replace_all`。[Notebook](../../../crates/kiana-tools/src/notebook.rs#L115) · [分页](../../../crates/kiana-tools/src/read/page.rs#L226) · [edit](../../../crates/kiana-tools/src/edit.rs) | v1.0 `R1b`、`R2` 日常工具 |
| [W21-S7](W21-S7_task.md) | 13:45:38 → 04:29:22 | `registerTool` 已对部分非法形状返回 JS 错误；扩展发现仍可静默回退、忽略 `.tsx`/`.mjs`，目录遍历未排序，仍有旧报错。待统一注册前验和冲突来源诊断。[注册](../../../crates/kiana-extensions/src/loader/host_registration.rs#L37) · [发现](../../../crates/kiana-extensions/src/loader/discovery.rs#L43) | v1.0 `R1b` Stage 0；生态宿主归 v1.1 `R3a` |
| [W21-S8](W21-S8_task.md) | 13:48:47 → 04:51:06 | 已有 CodeMode 脚本错误和 MCP 空状态；错误仍被截断，空状态无可复制配置命令，HF 下载源仍硬编码。[脚本错误](../../../crates/kiana-builtin-extensions/src/codemode/execute.rs#L1455) · [MCP](../../../crates/kiana-builtin-extensions/src/mcp/cli.rs#L1665) · [HF](../../../crates/kiana-builtin-extensions/src/llama/huggingface.rs#L56) | v1.0 `R1b` Stage 0；生态工具归 v1.1 `R3a` |
| [W21-S9](W21-S9_task.md) | 13:48:50 → 04:49:22 | Skill 缺 description 已有路径警告；加载和包设置仍有 TS 风格错误，宽松 YAML、坏 scope 隔离和提示待收口。[发现](../../../crates/kiana-resources/src/skills/discover.rs#L318) · [加载警告](../../../crates/kiana-resources/src/loader/warnings.rs#L148) · [包设置](../../../crates/kiana-resources/src/package/settings_io.rs#L51) | v1.0 `R1b`、`R2` 资源入口；AF 复用资源底座 |
| [W21-S10](W21-S10_task.md) | 13:48:52 → 05:52:47 | 会话已有 Work 创建和切换；创建后仍缺自动聚焦，入口仍有占位，最终请求仍可构造 dropped-thinking 提示，部分统计固定两位小数。[创建](../../../crates/kiana-session/src/agent_session/work_api.rs#L54) · [占位](../../../crates/kiana-session/src/panel_commands.rs#L478) · [请求](../../../crates/kiana-session/src/agent_session/request.rs#L458) · [格式](../../../crates/kiana-session/src/readonly_commands.rs#L156) | v1.0 `R1b`，完整 Work 入口接 `R4a` |
| [W21-S12a](W21-S12a_task.md) | 14:14:26 → 08:07:50 | 事件流已读 `Last-Event-ID`；SSE 响应未见关闭代理缓冲头，RPC 仍有旧 V8 文案，两个 `ResultObject` 字面量缺协议新增字段。[SSE](../../../crates/kiana-rpc-print/src/daemon/transport.rs#L148) · [V8 文案](../../../crates/kiana-rpc-print/src/rpc_mode/js_values.rs#L35) · [ResultObject](../../../crates/kiana-rpc-print/src/print_mode.rs#L1489) | v1.0 `R1a-S1` 编译/wire、`R1b` 默认态、`U1` 实时接线 |
| [W21-S12b](W21-S12b_task.md) | 13:49:01 → 07:57:46 | CLI 支持部分 `--flag=value` 并有参数缺值分支；`--model` 仍走分离参数，图像自动缩放被强制关闭，帮助仍有 WP21 文案。[参数](../../../crates/kiana-coding-agent/src/cli/args.rs#L741) · [图像](../../../crates/kiana-coding-agent/src/app/modes.rs#L552) · [帮助](../../../crates/kiana-coding-agent/src/cli/args/help.rs#L130) | v1.0 `R1b`，诊断接 `REL-S2` |
| [W21-S13a](W21-S13a_task.md) | 13:49:03 → 07:57:53 | 宿主已有时间/等级/PID 日志；文件发送失败仍未反馈，启动可静默生成 token，帮助和版本写 stderr；需接可读诊断与默认启动路径。[日志](../../../crates/kiana-host/src/logging.rs#L147) · [生命周期](../../../crates/kiana-host/src/lifecycle.rs#L35) · [CLI 输出](../../../crates/kiana-host/src/lib.rs#L28) | v1.0 `R1b`、`U1-S1` 宿主入口 |
| [W21-S13b](W21-S13b_task.md) | 13:49:06 → 07:52:30 | 原生评测已有结束后的通过率/成本摘要；仍要求显式 `--sandbox`，CLI 未输出实时逐题状态，libuv 兼容文案和输出注入待核对。[结束汇总](../../../crates/kiana-evals/src/native/cli.rs#L148) · [沙箱参数](../../../crates/kiana-evals/src/native.rs#L1131) · [文案](../../../crates/kiana-evals/src/cli.rs#L558) | v1.0 `R1b` Stage 0；评测产品化另归 v1.1 `R4b` |
| [W23-S1](W23-S1_task.md) | 13:54:58 → 13:38:41 | 已有进程内 Wasm 缓存、执行前编译与存储写入计数；磁盘缓存/冷编译预算缺证据，并发超过上限仍拒绝且声明有 `args: unknown` 兜底。[缓存](../../../crates/kiana-codemode/src/wasm.rs#L63) · [调度](../../../crates/kiana-codemode/src/runtime/execution/admission.rs#L17) · [声明](../../../crates/kiana-codemode/src/declarations.rs#L327) | v1.1 `R3a` PTC |
| [W23-S4a](W23-S4a_task.md) | 14:00:55 → 13:47:56 | 已有结构化 Schema 诊断、pending 与输出裁切基础；`WireError` 仍丢细节，pending 按操作数而非字节，裁切只保留首或尾，未见 `find_work_by_file`。原父片还需 session-core 子范围。[诊断](../../../crates/kiana-chord/src/schema/diagnostics.rs#L35) · [wire](../../../crates/kiana-chord/src/wire.rs#L86) · [pending](../../../crates/kiana-chord/src/delta/pending.rs#L154) · [输出](../../../crates/kiana-chord/src/output.rs#L599) | v1.1，按 W23 Stage 2 归入 `R3a` 协议/索引续接。总计划 §8.2 未单列 S4，此为对账归口 |
| [W25-S2](W25-S2_task.md) | 13:44:09 → 13:33:06 | 已有隐私分管道、采样基础、树形耗时以及日志/指标出口；请求头值仍未解码，缺有效配置摘要、OTLP preflight、Chrome Trace 和真后端矩阵证据。[隐私](../../../crates/kiana-telemetry/src/privacy_pipelines.rs#L14) · [采样](../../../crates/kiana-telemetry/src/w3c/sampler.rs#L10) · [请求头](../../../crates/kiana-telemetry/src/otel/settings.rs#L178) | v1.1 `R4b` OTLP/可观测性 |

## 3. 33 份原有 Phase IV 报告的遗留边界

「v1.0 必解」涵盖默认入口、基线兼容、强制门禁与 v1.0 产品路径。后续生态交付的报告若影响这些门禁，在原条目中记录交叉队列。历史全仓 ratchet/CPO 数字来自不同工作树快照，统一由 v1.0 `R0-S1`（在途 crate）、`R1b` 和 `REL-S1` 做对应复核。

### 3.1 v1.0 必解或须复核的边界（18 份）

| 报告 | 遗留边界与归属 |
|---|---|
| [W20-A1](W20-A1_result.md) | 14 份 ADR 和索引是设计证据。真实受管代理、耐久幂等与故障恢复归 `R1c`，主请求/验收贯通归 `R2/R4a`，平台专项验证归 `REL`。外部 ACP/PTC 归 v1.1，真实计费、完整 Wasm PM、P2P 等归 v2.0。 |
| [W20-A2](W20-A2_result.md) | CPO 守卫基线含 167 处存量，严格模式退出 1，静态模式覆盖不到运行时文案和 UI。`R1b/U3/REL-S1` 负责严格复核与运行路径验证。 |
| [W20-S1](W20-S1_result.md) | 131 项通过，原报告未列未闭环实现项。旧 `.message` 仍保留修复后文本偏移，结构化诊断采用原文坐标，错误 wire 兼容由 `R1a/REL` 保持。 |
| [W20-S2](W20-S2_result.md) | Linux smoke，Windows 交叉检查，原生 macOS Seatbelt 缺项；Landlock 只加不减，任意路径与运行期凭据规则存在边界。`R1c/W22-S1` 核对真实 denyRead、受管代理、接线及平台降级。 |
| [W20-S3](W20-S3_result.md) | 221 项通过，报表最终 ratchet 通过；Windows 只做 MSVC 交叉检查。v1.0 `R2/REL` 复核本地 env 与原生平台路径，真实远端另归 v1.1 `R4b`。 |
| [W20-S4](W20-S4_result.md) | Windows 只有交叉检查，6 个既有手工 demo/bench ignored。输入、剪贴板/可访问性与真实终端矩阵归 `U3/REL-S3`。 |
| [W20-S6](W20-S6_result.md) | 回环 TCP EPERM 导致 63 项失败（47 常规、16 OAuth），过滤后 410 项通过；下游 ENOENT/Invalid URL 快照需更新核对。`R0-S1/R1b/R1c` 复跑在途 MCP 和 v1.0 默认/安全接口，真实认证与生态注册整体归 v1.1 `R3a`。 |
| [W20-S7](W20-S7_result.md) | 默认 47 项通过，真实 rust-analyzer 单独复跑通过；默认发现、无 `command` 的 `disabled: true` 及工具层文案归宿主适配。`R2` 核对 tools、env 和编辑后诊断；`U2-S1/S2` 验共享 LSP 桥。 |
| [W20-S9](W20-S9_result.md) | 协议库 39 项通过，下游 10/12；两处旧断言分别要求未脱敏 stderr、拒绝省略 `updatedInput`。`R1a-S1` 核定旧客户端约定及 golden，复跑 headless/rpc/SDK。 |
| [W20-S11](W20-S11_result.md) | 150 项回环受限失败（142 常规、8 OAuth），另有 341 项原有 ignored，过滤后 2,035 项通过。Windows 原生控制台、真实 ADC/Ctrl+C 需宿主验证，估算尚未按 provider 校准。历史共享 ratchet 13 和 CPO 115 由 `R1b/REL` 复核；`M0/R2` 核对模型和请求路径。 |
| [W20-S12](W20-S12_result.md) | Chord 默认 259 项、sqlite-node 295 项，均 0 跳过。报告未列 crate 内功能缺项；全仓 ratchet（sandbox/TUI）和 CPO strict 115 导致退出 1，由 `R1b/REL-S1` 统一复核。 |
| [W20-S13](W20-S13_result.md) | 59 项加 doctest 主要覆盖 Linux JSONL 测试替身，Windows 只有交叉编译，共享 ratchet 当时未通过。`R1a/REL` 复跑兼容基线；真实子进程与 SDK 跨语言互通归 v1.1 `R4b`。 |
| [W20-S14](W20-S14_result.md) | 288 项通过、crate CPO 为 0。全仓 ratchet 当时 10 项（MCP 9、SDK 1），CPO 有 103 项存量而无新增。`R0-S1/R1b/REL-S1` 核当前修订。 |
| [W22-S1](W22-S1_result.md) | 默认 180 通过、3 跳过；强制运行 3 项均在 `TcpListener::bind` 遇 EPERM，未执行转发断言。`R1c/REL-S3` 实网验证隔离、监听清理、HTTP/CONNECT/SOCKS 与 407 拒绝转发，并通过真实 CLI/TLS/企业代理、MCP、包管理器及原生 Win/macOS 路径核验 SEC-01/03。 |
| [W22-S2](W22-S2_result.md) | 有 6 个默认跳过。配置需登记 `KIANA_REDUCED_MOTION`、`KIANA_NOTIFICATIONS`；宿主硬件光标默认仍为 false，OSC 52 回调还使用旧成功语义。`U3-S2/S3` 核验七类终端、CJK/IME 与真实剪贴板及通知效果。 |
| [W22-S3](W22-S3_result.md) | Linux 真实 rust-analyzer 单独运行通过。`R2/W22-S10` 与 `U2-S1/S2` 接默认发现、env/disabled 和 edit/write/apply_patch 回喂，再跨语言验收。版本号缺失时的 Push 关联、64 文件 LRU、WorkspaceEdit 限现有文件的文本修改和中断回滚仍有边界。当时全仓 ratchet 13 条片外超限归 `REL-S1`。 |
| [W24-S1](W24-S1_result.md) | 库 54 项通过；报告的 `E0063` 来自两个宿主字面量，当次静态查看二者仍缺新增字段。`R1a-S1` 负责编译和旧 wire/golden，`REL-S1` 复核片外 ratchet。CLI 注册、Initialize、取消/过滤、图片关联、权限归因和授权设置、顶层数组及宿主退出码的真实 11/11 贯通归 v1.1 `R3b/R4b`。[构造 1](../../../crates/kiana-rpc-print/src/print_mode.rs#L1489) · [构造 2](../../../crates/kiana-rpc-print/src/print_mode.rs#L1550) |
| [W24-S7a](W24-S7a_result.md) | 74 项 UI 测试及构建是纯前端证据。`U1/U2/REL-S3` 须贯通真实 Tauri/宿主 Spaces、auxiliary、conversation/patches 投影，实测 sidecar 强杀、只读保活与 Resync、文件 Hunk 留拒/Undo、批注回传；完整 ACP 多 Space 归 v1.1 `R3b`。 |

### 3.2 v1.1 / v2.0 后续归属（15 份）

| 报告 | 遗留边界与归属 |
|---|---|
| [W20-S5](W20-S5_result.md) | v1.1 `R3a`。142 项库测试通过；交互式 memory 工具的成功/列表/审计/注入摘要与结构化脱敏回执仍需 `kiana-session` 接线。 |
| [W20-S8](W20-S8_result.md) | v1.1 `R3a`。QuickJS 原生顶层 `await` 路径缺专用漏 `await` 诊断，下游 `echo(args: …)` 精确快照未运行；该库 369 项通过。v1.0 `R1c/REL` 验旧运行指纹变更后的恢复拒绝和历史全仓 17 条 ratchet。 |
| [W20-S10](W20-S10_result.md) | v1.1 `R4b`。15 项 OTLP 回环 TCP EPERM，过滤后 208 项通过，需真实 collector/网络/重试复跑；v1.0 保持本地默认关闭与诊断隐私守卫。 |
| [W20-C1](W20-C1_result.md) | v2.0 `R5a`。模拟 `new-api`，待真开户、发 token、充值/扣费、共享事务试用额度与 Work 预算接线。报告中的少量 TCP 跳过涉及片外 fixture。 |
| [W20-C2](W20-C2_result.md) | v2.0 `R5a`。报告有 1 项回环 TCP EPERM；Docker 镜像/Compose/真实容器、双模实际部署与真实 `new-api` 鉴权额度需实测。 |
| [W20-C3](W20-C3_result.md) | v2.0 `R5b`。Hub 的真实身份/团队权限、Verified 来源、持久挂载和本机安装/信任需验。原 Worker 全量 TS 退出 2 已在后续 W26-C3 记录严格检查通过。 |
| [W20-C4](W20-C4_result.md) | v2.0 `R5a/R5b`。早期派工/推送为模拟，待生产跨实例、真实身份与设备唤醒推送、离线 seq 原子性、设备脱敏与解密 WIP 的哈希/基线核验；后续 C6/C3 已补部分路由和存储。 |
| [W20-C5](W20-C5_result.md) | v2.0 `R5b`。C6 后续挂载并构建 PWA；真实麦克风/触屏、扫码、P2P 和远程急停延迟需真机证据。 |
| [W20-C6](W20-C6_result.md) | v2.0 `R5a/R5b`。原静态产物及全量 TS 缺口、Plan 批注/验收/急停/回滚的云端接线已有 W26-C3 后续证据。剩余真实试用扣费、运行态 `CONTAINERS`/`EDGE_PUSH`、发送至回执之间的重复派工窗口、真设备 WIP/急停/回滚与生产部署。原报告的回环 EPERM 保留为历史环境记录。 |
| [W23-S2](W23-S2_result.md) | v1.1 `R3a`。163 项是 Memory 库证据；应用默认、`/dream`、TUI 徽标、Pending/Undo 持久性、浅克隆/缺 remote 的本地范围和身份重绑定需宿主验收。真实云同步归 v2.0 `R5a`。v1.0 `REL-S1` 复核快照中片外 ratchet。 |
| [W25-S1](W25-S1_result.md) | v1.1 `R4b`。Unix 本地 daemon 回连用例为 31.358 秒。客户端自动重连、真实 SSH/跳板/容器超过 60 秒、Windows 运行时和 env→env-client→CLI 仍需验证。片外历史 ratchet/CPO 归 v1.0 `REL-S1` 复核。 |
| [W25-S5](W25-S5_result.md) | v1.1 `R3b/R4b`。三套 SDK 和替身通过；宿主 Initialize、`call_host_tool`、真实 CLI+Rust/TS/Python 握手、自定义工具、顶层数组、取消及退出码与发包未闭环。v1.0 `R1a-S1` 保持旧协议，历史 MCP ratchet 归 `R0-S1`。 |
| [W26-C1](W26-C1_result.md) | v2.0 `R5a/R5b`。时间线及最小 Wasm 桥已有库证据。W26-C3 后续覆盖路由/DO/Node SQLite 与 PWA 交接；完整 Rust Wasm PM、生产双模、多端和执行机急停/回滚仍待验。 |
| [W26-C2](W26-C2_result.md) | v2.0 `R5b`。状态机、卡片、CAS 和一次性配对已有本地用例；路由/DO/SQLite/PWA 有 W26-C3 后续证据。三平台真实 IM 账号长连接、卡片回传、配对和控制端真机仍需验。 |
| [W26-C3](W26-C3_result.md) | v2.0 `R5a/R5b`。报告记载 Worker+Node SQLite 集成 E2E、229/229、重建 PWA 和严格 TS 通过。完整 Rust Wasm PM、真实双模部署/计费、多设备 P2P、执行机急停/回滚、PWA 真机与 IM 账号仍按总计划验收。 |

## 4. 登记与本切片验收

- [执行台账 §4.1](../PROJECT-EXECUTION-LEDGER.md#v1-execution-registry) 按 Batch 0/1/1B/2/2B/3/4 登记 **22 个**施工表身份，`REL-S3/S4` 兼记 `U4`。§2 维持全部 227 个历史身份及其任务、报告和基线引用。
- 切片任务书的台账标识和相对链接校验退出 `0`。复核通过 227 个历史身份、3 个新增报告链接、27 项初始缺口、33 份原有报告，以及 22 个登记项的顺序和依赖。源码检查为只读，库测试、宿主实网和产品门禁留给上表队列。
