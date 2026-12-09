# Kiana 731项审计需求台账

> 盘点日期：2026-12-03。配套[统一总计划](PROJECT-MASTER-PLAN.md)及[切片证据台账](PROJECT-EXECUTION-LEDGER.md)。

## 1. 范围与证据边界

- **389项PM体验需求**：135 Must-Have、123 Quick-Win、94 Should-Have、37 Nice-to-Have；来源为[原始索引](../../reports/crate-pm-audit/_pm_audit_index.json)及[摘要](../../reports/crate-pm-audit/00-pm-summary.md)。
- **342项工程缺陷**：82 P0、167 P1、76 P2、17 P3；来源为[原始索引](../../reports/crate-gap-audit/_audit_index.json)及[摘要](../../reports/crate-gap-audit/00-summary.md)。Phase III总账历史报告收口，不等于本次逐项复核。
- 两组按 **`crate::原ID`** 登记，不同crate的`PM-01`不合并。保留原优先级和标题；完整场景/代码证据/建议回到对应crate源报告，不重复复制大段审计正文。
- “逐项证据”统一标**待回填**，只表示本次未建立到具体测试/受检版本的逐条映射，**不表示该能力未实现或旧缺陷仍存在**。已有结果是候选证据，不自动涂绿整个crate。
- 这是全部审计输入目录，不是产品全部需求的替代。旧709 AC、动态31模块、ADR、PRD门禁和云/P2P/Hub等新增条款由[总计划](PROJECT-MASTER-PLAN.md)和原规格覆盖；重叠项多来源关联，不重复开发。
- 源索引生成时间：PM `2026-12-02T17:31:49.347441+00:00`；工程 `2026-12-02T11:43:39.756758+00:00`。
- 源索引SHA-256：PM `70caa64199e5d8f43f0c0d0fc345ff92396e689d4a1bec0a2d07181ee229f399`；工程 `33e3d48d814e2d676838c2ff92cf8090b269deb05ed09078f26c1ff72b19c111`。

## 2. 37-crate覆盖索引

| crate | PM项数 | 工程项数 | Phase IV候选落位（不是验收状态） |
|---|---:|---:|---|
| [kiana-env](#kiana-env) | 12 | 10 | `W20-S3`、`W25-S1` |
| [kiana-json](#kiana-json) | 10 | 9 | `W20-S1` |
| [kiana-sandbox](#kiana-sandbox) | 11 | 9 | `W20-S2`、`W22-S1` |
| [kiana-codemode](#kiana-codemode) | 10 | 9 | `W20-S8`、`W23-S1` |
| [kiana-headless-protocol](#kiana-headless-protocol) | 11 | 9 | `W20-S9`、`W24-S1` |
| [kiana-lsp](#kiana-lsp) | 10 | 10 | `W20-S7`、`W22-S3` |
| [kiana-mcp](#kiana-mcp) | 10 | 10 | `W20-S6`、`W23-S3` |
| [kiana-memory](#kiana-memory) | 11 | 9 | `W20-S5`、`W23-S2`、`W26-S3` |
| [kiana-telemetry](#kiana-telemetry) | 10 | 9 | `W20-S10`、`W25-S2` |
| [kiana-tui](#kiana-tui) | 10 | 8 | `W20-S4`、`W22-S2` |
| [kiana-ai](#kiana-ai) | 11 | 9 | `W20-S11`、`W22-S4` |
| [kiana-chord](#kiana-chord) | 10 | 10 | `W20-S12`、`W23-S4a` |
| [kiana-sdk](#kiana-sdk) | 10 | 9 | `W20-S13`、`W25-S5` |
| [kiana-agent-core](#kiana-agent-core) | 12 | 10 | `W20-S14`、`W22-S5` |
| [kiana-durable](#kiana-durable) | 10 | 9 | `W20-S15`、`W25-S3` |
| [kiana-core](#kiana-core) | 10 | 9 | `W20-S16a`、`W22-S4` |
| [kiana-env-client](#kiana-env-client) | 10 | 10 | `W20-S16b`、`W25-S4` |
| [kiana-permissions](#kiana-permissions) | 11 | 9 | `W20-S17a`、`W22-S6` |
| [kiana-session-core](#kiana-session-core) | 10 | 9 | `W20-S17b`、`W23-S4` |
| [kiana-compaction](#kiana-compaction) | 11 | 10 | `W20-S18a`、`W22-S7` |
| [kiana-config](#kiana-config) | 10 | 8 | `W20-S18b`、`W22-S8`、`W26-S2` |
| [kiana-hooks](#kiana-hooks) | 11 | 10 | `W20-S18c`、`W23-S5` |
| [kiana-desktop-core](#kiana-desktop-core) | 11 | 9 | `W21-S1`、`W24-S2` |
| [kiana-theme](#kiana-theme) | 11 | 9 | `W21-S2`、`W22-S9` |
| [kiana-ext-api](#kiana-ext-api) | 11 | 9 | `W21-S3`、`W23-S6` |
| [kiana-ui-kit](#kiana-ui-kit) | 10 | 10 | `W21-S4`、`W22-S9` |
| [kiana-export](#kiana-export) | 10 | 9 | `W21-S5`、`W23-S7` |
| [kiana-tools](#kiana-tools) | 11 | 10 | `W21-S6`、`W22-S10` |
| [kiana-extensions](#kiana-extensions) | 11 | 10 | `W21-S7`、`W23-S8`、`W27-S3` |
| [kiana-builtin-extensions](#kiana-builtin-extensions) | 10 | 9 | `W21-S8`、`W23-S9` |
| [kiana-resources](#kiana-resources) | 10 | 8 | `W21-S9`、`W22-S11`、`W23-S10`、`W27-S3` |
| [kiana-session](#kiana-session) | 11 | 9 | `W21-S10`、`W22-S12`、`W24-S3`、`W25-S6`、`W26-S5` |
| [kiana-interactive](#kiana-interactive) | 11 | 10 | `W21-S11`、`W22-S13` |
| [kiana-rpc-print](#kiana-rpc-print) | 10 | 10 | `W21-S12a`、`W24-S4`、`W26-S4`、`W26-S5`、`W27-S2` |
| [kiana-coding-agent](#kiana-coding-agent) | 11 | 9 | `W21-S12b`、`W22-S14`、`W24-S5`、`W25-S7`、`W26-S4`、`W27-S2` |
| [kiana-evals](#kiana-evals) | 10 | 9 | `W21-S13b`、`W25-S8` |
| [kiana-host](#kiana-host) | 10 | 8 | `W21-S13a`、`W24-S6`、`W26-S4` |

Should/Nice有些只有波次级落位（如W23/W25），精确子片仍待补齐。上表从Phase IV详细目标列提取候选范围，不声称每条原ID已精确分派。

## 3. 完整条目清单

<a id="kiana-env"></a>
### kiana-env

- 原PM报告：[kiana-env](../../reports/crate-pm-audit/kiana-env.md)；原工程报告：[kiana-env](../../reports/crate-gap-audit/kiana-env.md)。
- Phase III历史结果候选：[W14-S3](slices/W14-S3_result.md)。
- Phase IV目标候选：`W20-S3`、`W25-S1`；已有结果：[W20-S3](slices/W20-S3_result.md)、[W25-S1](slices/W25-S1_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-env::PM-01` | Must-Have | 弱网/断网 30 秒即无差别强杀全部远端任务与 PTY，缺乏断线保活与会话续传机制 | 待回填 |
| `kiana-env::PM-02` | Must-Have | 大输出超过 256 MiB Spill 上限或写盘失败时，反客为主强杀用户命令并销毁全部日志 | 待回填 |
| `kiana-env::PM-03` | Must-Have | 取消、超时与清理一律直接 SIGKILL 粗暴终止，缺少 SIGINT/SIGTERM 优雅退出窗口与信号接口 | 待回填 |
| `kiana-env::PM-04` | Must-Have | 远端协议缺持久化状态 Shell 会话与非 PTY stdin，已实现的 BashSession 孤悬库侧未接通远端 | 待回填 |
| `kiana-env::PM-05` | Quick-Win | 高频报错缺乏“人话”与定位上下文（timeout、spawn_error、EBUSY、误报 bash、ENOTSUP 报 socket） | 待回填 |
| `kiana-env::PM-06` | Quick-Win | 30 秒心跳静默超时与收到宿主机终止信号时“静默 exit(0)”，stderr 零日志导致断线归因空白 | 待回填 |
| `kiana-env::PM-07` | Quick-Win | 输出窗口 skipped 混并 stdout/stderr 冲淡错误流高亮，且不完整 window/spill 配置静默失效 | 待回填 |
| `kiana-env::PM-08` | Quick-Win | 远端二进制 CLI 缺 --help/-h/-V 与 doctor 自检入口，错误 token 提示笼统 | 待回填 |
| `kiana-env::PM-09` | Should-Have | 交互式 PTY 缺 TERM 聪明默认值、无输出重放缓冲、大段粘贴遇 EAGAIN 易丢字且前台进程识别受限 | 待回填 |
| `kiana-env::PM-10` | Should-Have | 远端 exec 固定非登录 /bin/bash -c 且 hello 未上报 Shell，云主机 nvm/cargo/conda 开箱易报 command not found | 待回填 |
| `kiana-env::PM-11` | Should-Have | 大仓 listFiles 截断原因黑盒，且 watch 超目录预算重扫误报模糊错误码 "invalid" | 待回填 |
| `kiana-env::PM-12` | Nice-to-Have | 缺少远端守护进程运行态自省（status）与批量/就地文件原语（copy / lstatBatch） | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-env::ENV-001` | P0 | 大帧超限静默杀掉唯一 stdout 写线程，且未校验的时间/窗口参数可触发线程 Panic 与并发槽位永久泄漏 | 待回填 |
| `kiana-env::ENV-002` | P0 | Unix 进程生命周期存在信号清理缺失、PID 复用误杀、`openpty` FD 泄漏竞态与退出后无限阻塞四大缺陷 | 待回填 |
| `kiana-env::ENV-003` | P1 | Windows 平台严重断层：完全缺失 ConPTY、全局 Job Object 逃逸与 `taskkill` 竞态、以及 `no_follow` TOCTOU | 待回填 |
| `kiana-env::ENV-004` | P1 | 缺乏会话分离保留与断线续传/回放机制，短暂 SSH 抖动即杀光全部远端命令与 PTY | 待回填 |
| `kiana-env::ENV-005` | P1 | 内部通道无界且背压链路断裂：带窗口 `exec`、`ptyWrite`、`Output::control` 与无上限 `spill` 存在 OOM/写满磁盘风险 | 待回填 |
| `kiana-env::ENV-006` | P1 | 文件监视器在原生模式下每次防抖事件均触发 O(N) 全树重扫，且存在多 Target 祖先漏报与不可中断扫描问题 | 待回填 |
| `kiana-env::ENV-007` | P1 | 缺乏远端沙箱与资源配额、默认透传全量环境变量、命令行 `--token` 无校验且 Windows 临时目录无私有 ACL | 待回填 |
| `kiana-env::ENV-008` | P2 | 阻塞 FIFO 读可饿死 16-worker 文件线程池，且缺少 `pipeStdin`/优雅信号/批量元数据等核心原语与句柄预留检查 | 待回填 |
| `kiana-env::ENV-009` | P2 | 帧头半包 EOF 误判、整数静默截断、`ptyForeground` 漏报子作业与 `which bash` 重复派生等边界缺陷 | 待回填 |
| `kiana-env::ENV-010` | P2 | 运行期零诊断日志与遥测，关键降级/写错/清理失败全静默吞掉，且版本号硬编码历史 npm 字面量 | 待回填 |

<a id="kiana-json"></a>
### kiana-json

- 原PM报告：[kiana-json](../../reports/crate-pm-audit/kiana-json.md)；原工程报告：[kiana-json](../../reports/crate-gap-audit/kiana-json.md)。
- Phase III历史结果候选：[W14-S1](slices/W14-S1_result.md)。
- Phase IV目标候选：`W20-S1`；已有结果：[W20-S1](slices/W20-S1_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-json::KJ-PM-01` | Must-Have | 配置文件/CLI 解析报错只有生硬 V8 英文单行文本，高频语法错误丢失行列号且无法脱敏分级 | 待回填 |
| `kiana-json::KJ-PM-02` | Must-Have | 面向 LLM 畸形输出的修复宽容度偏窄，不支持 Markdown 围栏/JSON5/Python 字面量，连尾逗号修复也未接入主链路 | 待回填 |
| `kiana-json::KJ-PM-03` | Must-Have | 默认解析与修复/流式/Pretty 写出全面受限于 JS 53 位精度，大整数 ID 静默篡改且原生 64 位通路不完整 | 待回填 |
| `kiana-json::KJ-PM-04` | Quick-Win | UTF-8 BOM（\u{FEFF}）缺少统一零配置入口与可视化报错，Windows 用户易遇“看不见的非法字符”暗坑 | 待回填 |
| `kiana-json::KJ-PM-05` | Quick-Win | 修复失败时报错坐标错位到“修复后文本”，partial::parse 空输入报 " is empty" 且吞掉内层真正根因 | 待回填 |
| `kiana-json::KJ-PM-06` | Quick-Win | 多处 DX 小摩擦：stringify_pretty 不支持 Tab 缩进迫使下游写 hack、repair() 永返回 Some、is_array_index 未导出、to_radix_string 越界 panic | 待回填 |
| `kiana-json::KJ-PM-07` | Should-Have | 缺少统一 JSONC（注释 + 尾逗号）解析与保注释写回能力，导致不同配置文件规则割裂 | 待回填 |
| `kiana-json::KJ-PM-08` | Should-Have | parse_streaming 缺少闭合前快速跳过与几何节流机制，且与 kiana-ai 流式解析器双轨割裂 | 待回填 |
| `kiana-json::KJ-PM-09` | Should-Have | 根部 26 个扁平入口缺少场景选型矩阵与默认 Profile，新接入开发者极易选错或绕开回退到 serde_json | 待回填 |
| `kiana-json::KJ-PM-10` | Nice-to-Have | 缺少纯逻辑的容错 JSONL 扫描器与输入体积上限守卫（Bounded Parse） | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-json::KJ-01` | P0 | parse_streaming 第 4 级修复回退对全部对象/数组不可达，且 partial 解析器存在丢键、错切与静默截断缺陷 | 待回填 |
| `kiana-json::KJ-02` | P1 | 强制 ECMAScript f64 语义导致 Kiana Native 64 位整数（\|v\| > 2^53）静默精度丢失与反序列化断裂 | 待回填 |
| `kiana-json::KJ-03` | P1 | 仅支持 Value DOM 且热路径存在严重堆分配与无条件 UTF-16 拷贝放大，拖累单线程 LocalSet 性能 | 待回填 |
| `kiana-json::KJ-04` | P1 | 畸形 JSON 修复能力覆盖面过窄，且缺失流式前缀分类与节流/增量拉取原语 | 待回填 |
| `kiana-json::KJ-05` | P1 | L0 缺少 Canonical 字典序 JSON 序列化，导致工作区裂变出 5 套冲突实现（含递归爆栈与键序错乱） | 待回填 |
| `kiana-json::KJ-06` | P1 | 流式/部分 JSON 解析分裂为两套互斥实现，partial.rs（占 crate 27%）在主路径沦为孤岛 | 待回填 |
| `kiana-json::KJ-07` | P2 | 缺少有界输入与分配放大护栏，to_radix_string 越界直接 panic，错误 excerpt 缺脱敏机制 | 待回填 |
| `kiana-json::KJ-08` | P2 | L0 携带 num-bigint 重依赖与不可达死代码，文档自相矛盾且缺少结构化错误码与慢路径观测 | 待回填 |
| `kiana-json::KJ-09` | P3 | 缺少 Windows UTF-8 BOM 剥离与标准 JSONC（含 /* */ 块注释）解析原语 | 待回填 |

<a id="kiana-sandbox"></a>
### kiana-sandbox

- 原PM报告：[kiana-sandbox](../../reports/crate-pm-audit/kiana-sandbox.md)；原工程报告：[kiana-sandbox](../../reports/crate-gap-audit/kiana-sandbox.md)。
- Phase III历史结果候选：[W14-S2](slices/W14-S2_result.md)。
- Phase IV目标候选：`W20-S2`、`W22-S1`；已有结果：[W20-S2](slices/W20-S2_result.md)、[W22-S1](slices/W22-S1_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-sandbox::PM-01` | Must-Have | 联网策略陷入「全断网 vs 全放开」二元一刀切：ProxyOnly 半成品导致装依赖与安全无法兼得 | 待回填 |
| `kiana-sandbox::PM-02` | Must-Have | 命令被沙箱拦截后「静默伪装成普通报错」：缺乏违规归因与单次一键提权重试闭环 | 待回填 |
| `kiana-sandbox::PM-03` | Must-Have | 容器 root 与用户态安装的 bwrap 被静默误拒，且探针丢弃 stderr 导致“已装仍报未装”的排障黑洞 | 待回填 |
| `kiana-sandbox::PM-04` | Must-Have | Linux 降级 Landlock 后“名义可用、实战频挂”：无私有临时目录、封死 /proc、$HOME 启动即瘫痪 | 待回填 |
| `kiana-sandbox::PM-05` | Quick-Win | L0 库内直接 eprintln! 刷屏降级警告，且含“不支持 Landlock 却劝你设 landlock”与废弃变量等矛盾文案 | 待回填 |
| `kiana-sandbox::PM-06` | Quick-Win | 报错文案缺关键上下文（macOS Seatbelt 符号链接不报路径）且缺少“下一步可复制操作” | 待回填 |
| `kiana-sandbox::PM-07` | Quick-Win | DEFAULT_ENV_ALLOWLIST 遗漏 Windows 核心系统变量与企业代理/CA 变量，导致子进程与 MCP 莫名失败 | 待回填 |
| `kiana-sandbox::PM-08` | Quick-Win | 缺少人类可读的沙箱边界解释（summary）与探针缓存刷新，装完 bwrap 还要干等 30 秒才生效 | 待回填 |
| `kiana-sandbox::PM-09` | Should-Have | Windows 与 WSL2 体验双重断层：原生 Windows --no-sandbox 连带废掉文件护栏，WSL2 长脚本又被路径校验误杀 | 待回填 |
| `kiana-sandbox::PM-10` | Should-Have | 默认 .git 一刀切只读与空 tmpfs 占位卡死正常 Git / Worktree 工作流，且 from_env 默认值与会话层割裂 | 待回填 |
| `kiana-sandbox::PM-11` | Nice-to-Have | 面向零配置开箱体验：引入 Linux 自包含 bwrap 与“凭证不进沙箱”的代理级密钥注入 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-sandbox::SANDBOX-01` | P0 | 凭证与敏感路径屏蔽仅在 Linux bwrap 局部生效，且在 $HOME 工作区、Seatbelt、Landlock 与进程内 read 工具全线失效 | 待回填 |
| `kiana-sandbox::SANDBOX-02` | P0 | Linux 后端缺失 seccomp-bpf 纵深防御，且未封堵官方推荐的 WSL2 路径逃逸面（/run/WSL、AF_VSOCK、io_uring、/mnt/wslg/distro） | 待回填 |
| `kiana-sandbox::SANDBOX-03` | P0 | spawn_relayed 未对 Bubblewrap/Seatbelt 隔离状态文件导致退出状态可伪造，且 Seatbelt 无约束共享宿主 /tmp | 待回填 |
| `kiana-sandbox::SANDBOX-04` | P1 | bwrap 预沙箱路径选取缺乏可写/可替换校验（预沙箱劫持风险），且探测实现分裂无缓存并漏测 --unshare-net | 待回填 |
| `kiana-sandbox::SANDBOX-05` | P1 | Seatbelt 缺少符号链接解析校验与 TLS 信任服务授权；bwrap 遗留宿主挂载点且缺少可写符号链接与裸仓库防护 | 待回填 |
| `kiana-sandbox::SANDBOX-06` | P1 | Windows 原生 OS 沙箱完全空白，且 spawn_relayed 在非 Unix 平台无条件返回 Unsupported | 待回填 |
| `kiana-sandbox::SANDBOX-07` | P1 | 网络隔离仅有二值全开/全关开关，缺乏受管代理、域名白名单与私网/SSRF 防护 | 待回填 |
| `kiana-sandbox::SANDBOX-08` | P1 | 缺失进程自加固原语与资源限额，且 env_policy 与沙箱 spawn 脱节并存在敏感变量漏检 | 待回填 |
| `kiana-sandbox::SANDBOX-09` | P2 | 缺少运行时沙箱违例结构化分类与完整性自检，且存在 with_additional_writable_roots / KIANA_SANDBOX=seatbelt 一致性缺陷 | 待回填 |

<a id="kiana-codemode"></a>
### kiana-codemode

- 原PM报告：[kiana-codemode](../../reports/crate-pm-audit/kiana-codemode.md)；原工程报告：[kiana-codemode](../../reports/crate-gap-audit/kiana-codemode.md)。
- Phase III历史结果候选：[W14-S5](slices/W14-S5_result.md)。
- Phase IV目标候选：`W20-S8`、`W23-S1`；已有结果：[W20-S8](slices/W20-S8_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-codemode::CM-01` | Must-Have | 首次启动 Wasm 双份无缓存冷编译：卡顿无状态反馈，且直接倒扣脚本 timeout_ms | 待回填 |
| `kiana-codemode::CM-02` | Must-Have | 缺少执行前静态工具意图扫描与执行中流式输出/调用钩子，用户面对 JS 黑盒缺乏安全感 | 待回填 |
| `kiana-codemode::CM-03` | Must-Have | 超过 32 并发工具调用直接硬熔断杀脚本，与鼓励 Promise.allSettled 批量调用的核心心智冲突 | 待回填 |
| `kiana-codemode::CM-04` | Quick-Win | 超时、中断预算、OOM 与微任务失败充斥底层黑话，缺少“卡在哪 + 怎么改”的可读诊断 | 待回填 |
| `kiana-codemode::CM-05` | Quick-Win | L1 prelude 硬编码不存在的 searchTools 引发二次幻觉，Rust 错误泄露 Node.js 考古文案 | 待回填 |
| `kiana-codemode::CM-06` | Quick-Win | 模型高频低级失误缺乏兜底：代码围栏语法错、Set/Map/漏 await 静默变 {}、未捕获 rejection 静默丢失 | 待回填 |
| `kiana-codemode::CM-07` | Quick-Win | Rust 集成配置 DX 断层：限额藏在 base()、缺内建全局 TS 声明、无参工具签名误导必传 args | 待回填 |
| `kiana-codemode::CM-08` | Should-Have | 输出超限时直接炸毁脚本并丢弃 store() 状态，且 L1 忽略 max_output_tokens 缺原生首尾截断 | 待回填 |
| `kiana-codemode::CM-09` | Should-Have | 大 Schema 超预算悬崖式退化为 args: unknown，且 CJK/连字符工具名规范化冲突会静默吞工具 | 待回填 |
| `kiana-codemode::CM-10` | Nice-to-Have | 长耗时批量任务缺少渐进式 yield、受控退避等待（sleep）与流式并发完成器（asSettled） | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-codemode::CODEMODE-01` | P0 | 双重硬编码 300 秒超时违背确定性 `start()` 无截止时间契约并静默击杀长时运行脚本 | 待回填 |
| `kiana-codemode::CODEMODE-02` | P0 | VM 内存分配失败时 `Session::apply` 静默将工具结果篡改为 `undefined`，且线性内存边界存在未检查失败与指针符号扩展隐患 | 待回填 |
| `kiana-codemode::CODEMODE-03` | P0 | 不可信 Schema `$ref` 与 worker 准入回调以 `panic!` 充当控制流，恶意 MCP Schema 可直接打崩宿主进程 | 待回填 |
| `kiana-codemode::CODEMODE-04` | P1 | Wasmtime 50ms 墙钟 epoch 回调复用 `should_interrupt` 污染确定性预算，且 256 MiB `StoreLimits` 硬编码与 `memory_limit_bytes` 脱节冲突 | 待回填 |
| `kiana-codemode::CODEMODE-05` | P1 | `load_quickjs_wasm`/`start_vm` 在单线程 `LocalSet` 下同步阻塞主循环，双引擎重复编译、永驻轮询线程与每执行双线程/多 Tokio Runtime 架构导致高开销与并发不稳 | 待回填 |
| `kiana-codemode::CODEMODE-06` | P1 | 宿主侧缺乏有界流式输出裁剪与背压，且硬编码 32 并发/1024 总调用上限误报为「原型链篡改桥接损坏」阻断合法批处理 | 待回填 |
| `kiana-codemode::CODEMODE-07` | P1 | TS 声明渲染缺乏渲染期工作量预算与输出 Schema 字符上限，存在超预算二次全量渲染及 `$ref` DAG 放大与 Draft 2020-12 兄弟关键字缺失 | 待回填 |
| `kiana-codemode::CODEMODE-08` | P2 | 脚本采用字符串拼接包装存在 eval 边界逃逸与 `exit()` 可被 `try/catch` 截获问题，且缺乏未处理 Rejection 警告、静态预检与多轮增量 `yield`/`wait` 交互 | 待回填 |
| `kiana-codemode::CODEMODE-09` | P2 | Windows 路径/时区/弱随机数缺口、空壳 `quickjs` feature 死依赖与全 crate 零可观测性埋点 | 待回填 |

<a id="kiana-headless-protocol"></a>
### kiana-headless-protocol

- 原PM报告：[kiana-headless-protocol](../../reports/crate-pm-audit/kiana-headless-protocol.md)；原工程报告：[kiana-headless-protocol](../../reports/crate-gap-audit/kiana-headless-protocol.md)。
- Phase III历史结果候选：[W14-S10](slices/W14-S10_result.md)。
- Phase IV目标候选：`W20-S9`、`W24-S1`；已有结果：[W20-S9](slices/W20-S9_result.md)、[W24-S1](slices/W24-S1_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-headless-protocol::PM-01` | Must-Have | JSON Schema 锁在未发布的 Rust 内部函数中，无 CLI 导出、无静态 Schema 与 TypeScript 类型，外部集成方被迫“盲猜字段”接入 | 待回填 |
| `kiana-headless-protocol::PM-02` | Must-Have | StreamEvent 契约与真实运行时事件流“严重两张皮”，漏建模 10+ 高频事件且 initialize/取消帧未接线导致握手卡死 | 待回填 |
| `kiana-headless-protocol::PM-03` | Must-Have | ResultObject 失败时形同黑盒（缺结构化错误原因与耗时），且所有异常退出码均坍缩为 1，CI 无法自动重试或精准归因 | 待回填 |
| `kiana-headless-protocol::PM-04` | Quick-Win | JSON Schema 中 27 个事件变体 description 全被 EventContext 注释污染覆盖，且中英文混杂、95% 字段无文档 | 待回填 |
| `kiana-headless-protocol::PM-05` | Quick-Win | 外部权限审批回复 allow 时强制要求传空对象 `"updatedInput": {}`，漏传即判非法，反直觉易踩坑 | 待回填 |
| `kiana-headless-protocol::PM-06` | Quick-Win | 协议报错“不说人话”：吞掉字段细节、张冠李戴，且把超长/敏感原始输入整行倾倒到 stderr | 待回填 |
| `kiana-headless-protocol::PM-07` | Quick-Win | JsonlLineReader::push_bytes 默认名静默丢弃超限帧，且 pump_jsonl 硬编码 8 MiB 无法接入协商上限 | 待回填 |
| `kiana-headless-protocol::PM-08` | Should-Have | 同一协议（甚至同一条 JSON 事件）内 camelCase 与 snake_case 严重分裂，集成心智负担极重 | 待回填 |
| `kiana-headless-protocol::PM-09` | Should-Have | --json-schema 与 ResultObject.structured_output 限死顶层 Object 且不预检，返回数组等高频场景白烧 5 轮 Token 后失败 | 待回填 |
| `kiana-headless-protocol::PM-10` | Should-Have | 流式输入缺多模态与 query_id 端到端串联，且权限拒绝缺 tool_use_id、授权更新无类型且被静默忽略 | 待回填 |
| `kiana-headless-protocol::PM-11` | Nice-to-Have | 控制协议缺少运行期动态调节能力（切模型/权限/查上下文）与事件流降噪预设，长驻会话缺乏“方向盘” | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-headless-protocol::HP-01` | P1 | 缺失协议版本控制、连接初始化握手与能力协商机制 | 待回填 |
| `kiana-headless-protocol::HP-02` | P1 | 缺失结构化流式输出事件契约（思考/工具进度/子代理/用量/Work 事件），迫使 SDK 暴露无类型 `Value` | 待回填 |
| `kiana-headless-protocol::HP-03` | P1 | `StreamInputMessage` 漏接 `control_cancel_request`、编解码不对称且缺少请求/轮次关联 ID | 待回填 |
| `kiana-headless-protocol::HP-04` | P1 | `JsonlLineReader`/`pump_jsonl` 缺乏行长度上限（无界 OOM 风险）且 `take_lines()` 存在 O(M²) 内存搬移 | 待回填 |
| `kiana-headless-protocol::HP-05` | P1 | 缺失机器可读错误分类体系与可重试性信号（`retryable` / `retry_after_ms`） | 待回填 |
| `kiana-headless-protocol::HP-06` | P1 | 缺失机器可读 JSON Schema / 跨语言类型导出，核心协议类型缺乏统一 `serde`/Schema 单一真源 | 待回填 |
| `kiana-headless-protocol::HP-07` | P2 | `stream-json` 用户输入仅支持纯文本，阻断多模态附件且缺少 `steer`/优先级语义 | 待回填 |
| `kiana-headless-protocol::HP-08` | P2 | 权限协议校验脆弱（`null` 拒绝不一致、`updatedInput` 必填）、`updatedPermissions` 无类型且未接线、缺子代理上下文 | 待回填 |
| `kiana-headless-protocol::HP-09` | P3 | 边界校验与依赖卫生债：`required_count` 浮点溢出饱和、非对象 `structured_output` 静默丢弃及冗余依赖/遗留桥接 | 待回填 |

<a id="kiana-lsp"></a>
### kiana-lsp

- 原PM报告：[kiana-lsp](../../reports/crate-pm-audit/kiana-lsp.md)；原工程报告：[kiana-lsp](../../reports/crate-gap-audit/kiana-lsp.md)。
- Phase III历史结果候选：[W14-S9](slices/W14-S9_result.md)。
- Phase IV目标候选：`W20-S7`、`W22-S3`；已有结果：[W20-S7](slices/W20-S7_result.md)、[W22-S3](slices/W22-S3_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-lsp::GAP-01` | Must-Have | 零配置开箱体验断裂：仅内置 4 门语言预设、拦截项目本地虚拟环境，且上层默认禁用自动发现 | 待回填 |
| `kiana-lsp::GAP-02` | Must-Have | “编辑 → 实时诊断自愈闭环”只修了半座桥：缺等待稳定原语、结构化诊断模型与文件变更通知 | 待回填 |
| `kiana-lsp::GAP-03` | Must-Have | 高频重构与修复能力缺位：仅支持只读查询，缺少 rename、codeAction、typeDefinition 与安全 WorkspaceEdit 引擎 | 待回填 |
| `kiana-lsp::GAP-04` | Must-Have | 冷启动与索引预热期成为“黑盒撞错区”：不响应进度协议、不重试 -32801、隐藏启动态且 10s 超时过紧 | 待回填 |
| `kiana-lsp::GAP-05` | Quick-Win | 静默吞掉语言服务器 stderr 且丢失进程退出码，启动失败与崩溃排障宛如盲人摸象 | 待回填 |
| `kiana-lsp::GAP-06` | Quick-Win | 报错与空态文案“说协议黑话、缺下一步可复制指引”，且存在重启文案逻辑矛盾 | 待回填 |
| `kiana-lsp::GAP-07` | Quick-Win | 配置与环境隔离的“静默暗坑”：显式 env 悄然丢失、缺常见语言 ID 与无扩展名支持、缺 disabled 开关 | 待回填 |
| `kiana-lsp::GAP-08` | Should-Have | 崩溃耗尽后“永久锁死”且无热重载：缺单服务重启、冷却恢复与工作区依赖刷新入口 | 待回填 |
| `kiana-lsp::GAP-09` | Should-Have | 多服务器协同与符号定位体验受限：单文件“先配先赢”、缺多语言扇出、缺按符号名定位及可读语义 | 待回填 |
| `kiana-lsp::GAP-10` | Nice-to-Have | 长会话资源礼仪缺失：多子包 LSP 进程与打开文档“只开不关”，缺少空闲自动回收与文档 LRU 淘汰 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-lsp::LSP-001` | P1 | 诊断体系（Push/Pull）完全缺位，且缺少 typeDefinition/rename/codeAction/formatting 等核心 LSP 操作 | 待回填 |
| `kiana-lsp::LSP-002` | P1 | LSP 握手、反向请求与退出协议不完整：无 initializationOptions/settings、拒收关键服务端请求、缺 -32801 重试且 exit 不关 stdin 致关闭必超时 | 待回填 |
| `kiana-lsp::LSP-003` | P1 | 文档同步忽略 textDocumentSync 能力且缺失 didClose/didSave/跨文件对账，导致陈旧 Overlay、内存膨胀与重复全量读盘 | 待回填 |
| `kiana-lsp::LSP-004` | P1 | 缺乏内置服务器自动发现与多根 Monorepo 支持，且 workspaceSymbol 仅单服探测、阻塞 LocalSet 且无结果上限 | 待回填 |
| `kiana-lsp::LSP-005` | P1 | 重启上限硬编码为 1、单次启动超时即永久判死 Failed，且缺失恢复/重载、空闲回收与可中断并行关闭 | 待回填 |
| `kiana-lsp::LSP-006` | P1 | 环境变量净化漏放 LD_PRELOAD/NODE_OPTIONS 等加载器注入向量、缺少命令路径校验且 .lsp.json 未纳入项目信任清单 | 待回填 |
| `kiana-lsp::LSP-007` | P1 | 纯 I/O L1 crate 人为绑定 !Send/LocalSet，倒逼 kiana-tools 起独立线程+嵌套 Runtime+catch_unwind 且阻碍跨工具/跨 Agent 复用 | 待回填 |
| `kiana-lsp::LSP-008` | P2 | 响应归一化遇合法 null 字段即整包失败，且 request_operation 语义错位导致大批高阶公开 API 在生产链路未接线 | 待回填 |
| `kiana-lsp::LSP-009` | P2 | 子进程 stderr 被 Stdio::null() 彻底静默丢弃、全 crate 零 tracing 埋点，且 Cargo.toml 残留 3 个未用依赖 | 待回填 |
| `kiana-lsp::LSP-010` | P2 | Windows 平台子进程治理与命令解析断层（缺 CREATE_NO_WINDOW、缺 Job Object 杀进程树、缺 .cmd/.bat 垫片解析） | 待回填 |

<a id="kiana-mcp"></a>
### kiana-mcp

- 原PM报告：[kiana-mcp](../../reports/crate-pm-audit/kiana-mcp.md)；原工程报告：[kiana-mcp](../../reports/crate-gap-audit/kiana-mcp.md)。
- Phase III历史结果候选：[W14-S6](slices/W14-S6_result.md)。
- Phase IV目标候选：`W20-S6`、`W23-S3`；已有结果：[W20-S6](slices/W20-S6_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-mcp::MCP-PM-01` | Must-Have | 缺少遗留 HTTP+SSE（2024-11-05）传输层与自动降级，声明支持却无法连接大量存量远程 MCP 服务 | 待回填 |
| `kiana-mcp::MCP-PM-02` | Must-Have | 现代 MCP 交互原语大面积缺失（Elicitation 用户询问、Sampling、Tasks、资源订阅、日志控制与补全） | 待回填 |
| `kiana-mcp::MCP-PM-03` | Must-Have | 真实世界 OAuth 兼容性脆弱：非标错误码无法自愈、无 RFC 7009 登出吊销、单次存储抖动永久毒化写链且跨源重定向一刀切拒绝 | 待回填 |
| `kiana-mcp::MCP-PM-04` | Quick-Win | Node.js/V8 味十足的晦涩报错与 User-Agent: node 直接暴露给用户，缺少人话解释与下一步排障操作 | 待回填 |
| `kiana-mcp::MCP-PM-05` | Quick-Win | OAuth 浏览器回调页默认裸纯文本、缺防缓存头、错误仍回 200 且缺少候选端口池与 IPv6 容错 | 待回填 |
| `kiana-mcp::MCP-PM-06` | Quick-Win | 开箱默认值粗糙：clientInfo 默认空串、URL 校验滞后、ProgressCallback 裸透传 JSON 且保留 JS setTimeout 溢出归 1ms 怪癖 | 待回填 |
| `kiana-mcp::MCP-PM-07` | Should-Have | 本地 stdio 排障体验断层：崩溃丢失退出码与 stderr、中文 CJK 日志按字节截断乱码（U+FFFD）、stdout 杂音无友好提示 | 待回填 |
| `kiana-mcp::MCP-PM-08` | Should-Have | McpClient 无内建断连重连 / 404 会话过期透明自愈，且 30 秒统一超时对 npx/uvx 冷启动与慢工具过于严苛 | 待回填 |
| `kiana-mcp::MCP-PM-09` | Should-Have | 多模态与大结果体体验缩水：to_llm_content 丢弃 ResourceLink 描述与 annotations，8 MiB stdio 上限截断无引导 | 待回填 |
| `kiana-mcp::MCP-PM-10` | Nice-to-Have | 缺少 SSH/无头环境的手动粘贴回调辅助、连接诊断快照与 roots/list_changed 便捷方法 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-mcp::MCP-001` | P0 | StdioTransport::close_impl 孙进程永久死锁与进程组泄漏 | 待回填 |
| `kiana-mcp::MCP-002` | P0 | HTTP/OAuth 响应体无上限缓冲（OOM DoS）与 Stdio 超长行断帧损坏 | 待回填 |
| `kiana-mcp::MCP-003` | P1 | ReqwestFetch 代理/私网策略破坏企业部署，且跨源重定向存在敏感头与载荷泄露风险 | 待回填 |
| `kiana-mcp::MCP-004` | P1 | OAuth 2.1 / CIMD / DCR 安全与边界缺陷及企业授权/接线缺口 | 待回填 |
| `kiana-mcp::MCP-005` | P1 | MCP 2025-11-25 协议能力严重缺口（Tasks、Elicitation、Sampling、订阅/日志/补全全面缺失） | 待回填 |
| `kiana-mcp::MCP-006` | P1 | Streamable HTTP/SSE 重连状态机多处缺陷（404 僵死、405 空转、EOF 死循环、1ms 热旋）与非重连架构瓶颈 | 待回填 |
| `kiana-mcp::MCP-007` | P1 | 服务端 MCP 能力完全空白，缺乏对称 ServerHandler 与 Stdio/HTTP/进程内服务端传输 | 待回填 |
| `kiana-mcp::MCP-008` | P2 | McpClient 与 StdioTransport 并发及规范细节缺陷（取消仍响应、误删监听器、写通道任务泄漏） | 待回填 |
| `kiana-mcp::MCP-009` | P2 | Windows Stdio 占位实现、默认全量环境变量继承与 OAuth 回调服务器慢连接阻塞 | 待回填 |
| `kiana-mcp::MCP-010` | P3 | 零 tracing/W3C 链路追踪可观测性，以及 ADR-015/016 后遗留的 TS/V8 怪癖复刻技术债 | 待回填 |

<a id="kiana-memory"></a>
### kiana-memory

- 原PM报告：[kiana-memory](../../reports/crate-pm-audit/kiana-memory.md)；原工程报告：[kiana-memory](../../reports/crate-gap-audit/kiana-memory.md)。
- Phase III历史结果候选：[W14-S7](slices/W14-S7_result.md)。
- Phase IV目标候选：`W20-S5`、`W23-S2`、`W26-S3`；已有结果：[W20-S5](slices/W20-S5_result.md)、[W23-S2](slices/W23-S2_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-memory::MEM-01` | Must-Have | 双重默认关闭（enabled=false + auto_extract=false）+ 零引导，记忆功能对新用户完全隐形 | 待回填 |
| `kiana-memory::MEM-02` | Must-Have | 中文与中英混排记忆写入易拒写、ID 退化为 memory-2/3、Token 预算严重失真 | 待回填 |
| `kiana-memory::MEM-03` | Must-Have | 用户自助管理闭环残缺：无一键遗忘/主动记录/搜索，手改文件极易触发“损坏拒写” | 待回填 |
| `kiana-memory::MEM-04` | Must-Have | 召回注入全程“黑盒”：用户不知本轮注入了哪些记忆，且摘要每轮重复灌入、无法一键忽略 | 待回填 |
| `kiana-memory::MEM-05` | Must-Have | 防过时“状态锚点”与时效元数据（v2）沦为半成品：后端建了大楼，前台零写入与纠偏入口 | 待回填 |
| `kiana-memory::MEM-06` | Quick-Win | 错误文案与管理输出充满 Rust 调试痕迹与机器时间戳，不说人话且缺可复制的下一步操作 | 待回填 |
| `kiana-memory::MEM-07` | Quick-Win | MEMORY.md 按字母序截断导致中文与刚写入的新记忆优先被“顶出”上下文，且缺少类型徽标 | 待回填 |
| `kiana-memory::MEM-08` | Quick-Win | 召回全量 HTML 转义破坏代码片段可读性，且写前脱敏静默发生零提示易“静默改坏” | 待回填 |
| `kiana-memory::MEM-09` | Should-Have | 个人 vs 项目记忆界限模糊，且 .kiana/memory 直落工作区污染 Git 并割裂多 Worktree | 待回填 |
| `kiana-memory::MEM-10` | Should-Have | 盲审式写入审批卡引发弹窗疲劳，且后台抽取不可手动触发、停摆不可见、复用贵模型 | 待回填 |
| `kiana-memory::MEM-11` | Nice-to-Have | 缺少跨工具记忆迁移导入（兼容 Claude Code memdir）、便携导出与“记忆体检”能力 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-memory::MEM-001` | P0 | 召回链路存在 800ms 必然超时回退与 CJK 启发式 0% 召回故障，且缺乏正文与混合检索能力 | 待回填 |
| `kiana-memory::MEM-002` | P1 | 1,220 行跨设备同步子系统成为零接线孤岛，且存在绕过审计门面、同步阻塞 LocalSet 与 CJK 路径误杀等缺陷 | 待回填 |
| `kiana-memory::MEM-003` | P1 | 缺乏双时态有效性与矛盾软失效机制，仅依赖文件系统 mtime 导致新鲜度与冲突裁决失真 | 待回填 |
| `kiana-memory::MEM-004` | P1 | 后台抽取整合存在 Phase 2 盲视正文、摘要覆写失忆、毒丸阻塞全队列及 Lease 无续约等结构性缺陷 | 待回填 |
| `kiana-memory::MEM-005` | P1 | MEMORY.md 截断存在 load_snapshot 静默吞警告 Bug、中文 50 条容量/字典序淘汰偏置及单坏文件锁死全库问题 | 待回填 |
| `kiana-memory::MEM-006` | P1 | 自动记忆存在三层默认关闭摩擦、User Scope 漏抽、仅启动触发，且摘要未入快照致每轮重复烧 Token | 待回填 |
| `kiana-memory::MEM-007` | P2 | FileLock 同步 sleep 轮询阻塞 LocalSet 事件循环，且全量写入重复序列化并缺少 Windows 重命名重试 | 待回填 |
| `kiana-memory::MEM-008` | P2 | 脱敏规则遗漏高频开发凭据且易误伤普通文本，另存在死配置、冗余 libc 依赖与目录扫描不一致 | 待回填 |
| `kiana-memory::MEM-009` | P3 | 生产主路径静默丢弃 RecallReport 诊断信息，且缺少召回回退率与记忆引用闭环遥测 | 待回填 |

<a id="kiana-telemetry"></a>
### kiana-telemetry

- 原PM报告：[kiana-telemetry](../../reports/crate-pm-audit/kiana-telemetry.md)；原工程报告：[kiana-telemetry](../../reports/crate-gap-audit/kiana-telemetry.md)。
- Phase III历史结果候选：[W14-S4](slices/W14-S4_result.md)。
- Phase IV目标候选：`W20-S10`、`W25-S2`；已有结果：[W20-S10](slices/W20-S10_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-telemetry::PM-01` | Must-Have | 隐私档位黑盒化且与 OTLP 链路割裂，用户无法核对“此刻到底在发什么、发给谁” | 待回填 |
| `kiana-telemetry::PM-02` | Must-Have | 一键接入 Langfuse / Jaeger 首战即 401 与 404 风暴：Header 缺 URL 解码、未配信号仍盲发 3 路、gRPC 地址校验自相矛盾 | 待回填 |
| `kiana-telemetry::PM-03` | Must-Have | 本地 render_trace 对排查“为什么这一轮这么慢 / 花这么多钱”几乎不可用：单行属性爆炸、耗时与报错藏在行尾、缺成本与瓶颈摘要 | 待回填 |
| `kiana-telemetry::PM-04` | Quick-Win | OTLP 配置与导出报错“惜字如金不说人话”：不告知非法值/来源与合法枚举，且丢弃服务端错误正文与排障建议 | 待回填 |
| `kiana-telemetry::PM-05` | Quick-Win | 开关环境变量真值表自相矛盾：KIANA_TELEMETRY=false 拦不住 OTLP、KIANA_OFFLINE=0 反成离线、CAPTURE=1 静默无效 | 待回填 |
| `kiana-telemetry::PM-06` | Quick-Win | 路径脱敏正则过度贪婪吞掉斜杠命令与整句报错；last_export_error 恢复后永不清除导致持续误告警 | 待回填 |
| `kiana-telemetry::PM-07` | Should-Have | 企业成本分摊与标准 OTel 生态契约缺口：缺 OTEL_RESOURCE_ATTRIBUTES、Span 缺费用/会话属性、指标硬编码 Delta 且无 gzip 压缩 | 待回填 |
| `kiana-telemetry::PM-08` | Should-Have | 采样控费与企业安全接入“半截子”：Sampler 写好未接线、Trace 30 秒才发拖慢联调、缺少 mTLS 与动态鉴权刷新 | 待回填 |
| `kiana-telemetry::PM-09` | Should-Have | crate 根导出引导开发者误踩过时/无校验 API：OtlpConfig 遮蔽 TelemetrySettings、TypedMetrics 挂 Result 却永不校验 | 待回填 |
| `kiana-telemetry::PM-10` | Nice-to-Have | 缺少零运维本地落盘导出（OTLP JSONL / Chrome Trace）：注重隐私的个人开发者不搭 Docker 也能离线回看历史耗时与费用 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-telemetry::TEL-001` | P0 | 手写 OTLP Protobuf 编码器对 HistogramDataPoint 存在三处致命线协议破坏（tag 4 wire type 错误、tag 6/7 互换与编码错误） | 待回填 |
| `kiana-telemetry::TEL-002` | P0 | privacy_pipelines 完全未接线成死代码，生产 OTLP 导出脱敏规则过弱且 log.body 绕过内容捕获开关 | 待回填 |
| `kiana-telemetry::TEL-003` | P1 | OTLP 重试分类与规范完全相反、无退避/压缩/分批/mTLS，且 gRPC 信号端点与百分比编码头解析有 Bug | 待回填 |
| `kiana-telemetry::TEL-004` | P1 | OTLP 转换静默丢弃 SpanLink/SpanKind/Exemplar、缺乏指标聚合与默认分桶，且 OTLP/JSON 枚举序列化违背规范 | 待回填 |
| `kiana-telemetry::TEL-005` | P1 | InMemoryTelemetryContext 在默认无导出器与取消路径存在无界内存泄漏，且全局 4096 条 FIFO 注册表会淘汰活动父 Span 身份 | 待回填 |
| `kiana-telemetry::TEL-006` | P1 | 缺失采样机制、原生 W3C 上下文与三信号关联割裂，且 W3C traceparent/tracestate 校验偏离规范 | 待回填 |
| `kiana-telemetry::TEL-007` | P2 | GenAI 语义约定缺位且工作区命名分裂，缺乏精细化成本/关键路径延迟归因与指标标签校验 | 待回填 |
| `kiana-telemetry::TEL-008` | P2 | macOS host.name 采集失效、缺失 OTEL_RESOURCE_ATTRIBUTES 与 service.version 注入，且 shutdown 无超时预算 | 待回填 |
| `kiana-telemetry::TEL-009` | P2 | 后 ADR-015/016 遗留约 55% 体积的 V8 仿真与无条件编译测试代码，且 render_trace 存在 O(n²) 扫描 | 待回填 |

<a id="kiana-tui"></a>
### kiana-tui

- 原PM报告：[kiana-tui](../../reports/crate-pm-audit/kiana-tui.md)；原工程报告：[kiana-tui](../../reports/crate-gap-audit/kiana-tui.md)。
- Phase III历史结果候选：[W14-S8](slices/W14-S8_result.md)。
- Phase IV目标候选：`W20-S4`、`W22-S2`；已有结果：[W20-S4](slices/W20-S4_result.md)、[W22-S2](slices/W22-S2_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-tui::TUI-PM-01` | Must-Have | 备用屏选字复制破坏软折行命令/URL、混入边框字符，且选区花屏、无法运行期切回原生选字 | 待回填 |
| `kiana-tui::TUI-PM-02` | Must-Have | tmux / SSH / Wayland 默认剪贴板路径失效且对未确认的 OSC 52 谎报“Copied!” | 待回填 |
| `kiana-tui::TUI-PM-03` | Must-Have | 主屏单行超宽直接 panic! 杀掉会话（含 JS 术语报错），且括号粘贴丢尾符后输入框永久假死 | 待回填 |
| `kiana-tui::TUI-PM-04` | Must-Have | 无障碍、中文 IME 与经典终端降级盲区：缺 NO_COLOR/16 色/tmux 防黑底、默认藏硬件光标、加载器无减少动效 | 待回填 |
| `kiana-tui::TUI-PM-05` | Quick-Win | 立即可修的三处“露馅”细节：[paste #1undefined] 污染、SelectList 写死命令文案、Input 点击偏 1 列 | 待回填 |
| `kiana-tui::TUI-PM-06` | Quick-Win | 补齐人话提示与可发现性：CancellableLoader 加取消提示、消除搜索栏“Unbound”、配置错键名给警告 | 待回填 |
| `kiana-tui::TUI-PM-07` | Quick-Win | 补齐 Markdown 表格右对齐/居中渲染，并统一 SelectList 与 SettingsList 的模糊搜索体验 | 待回填 |
| `kiana-tui::TUI-PM-08` | Should-Have | macOS 笔记本与传统 SSH 默认键位水土不服：核心导航撞系统快捷键或依赖缺失物理键 | 待回填 |
| `kiana-tui::TUI-PM-09` | Should-Have | 粘贴折叠黑盒不可预览展开、删除维护不对称，且缺无括号粘贴防误提交保护 | 待回填 |
| `kiana-tui::TUI-PM-10` | Nice-to-Have | 多协议桌面通知（OSC 99/777 + tmux 透传 + 防蜂鸣）与极窄/极矮分屏自适应排版 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-tui::TUI-001` | P0 | TuiMainScreen 遇超宽行或写盘失败直接 panic 且先写盘后恢复终端，窄屏/宽字符可稳定打崩会话 | 待回填 |
| `kiana-tui::TUI-002` | P0 | 约 2,000 行原生平台层因 default=[] 与空 native=[] 特性在生产构建中彻底失活，且缺失 Linux Wayland 后端与 Worker panic 恢复 | 待回填 |
| `kiana-tui::TUI-003` | P1 | 渲染管线性能退化与闪烁：alt_screen 每帧全树重建及 2×~4× 重复渲染、main_screen O(N²) 缓冲拼接与 \x1b[3J 抹除回滚区 | 待回填 |
| `kiana-tui::TUI-004` | P1 | 跨终端与复用器兼容缺口：Windows ConPTY 缺失 VT 输出且破坏原模式、缺失 tmux/screen DCS 透传与 SSH 降级、退出恢复不完整 | 待回填 |
| `kiana-tui::TUI-005` | P1 | kiana-tui 层完全缺失无障碍/读屏器探测、NO_COLOR 标准支持与减弱动效（Reduced Motion）原语 | 待回填 |
| `kiana-tui::TUI-006` | P1 | IME/CJK 与键盘解析多重缺陷：Editor 上下键按 UTF-16 跳偏、缺失 Kitty 关联文本参数、mod=0 下溢与 C1 控制符漏滤 | 待回填 |
| `kiana-tui::TUI-007` | P2 | 鼠标选区与复制人体工学短板：软换行强插换行符、无 NoSelect 槽位排除、反色高亮割裂代码、缺纯文本 URL 点击与 PRIMARY 选区 | 待回填 |
| `kiana-tui::TUI-008` | P2 | 架构与依赖技术债：幽灵依赖与 2.9 MB 无条件内嵌词典、割裂的异步定时器模型、吞错写入与无 panic guard 的子树借用 | 待回填 |

<a id="kiana-ai"></a>
### kiana-ai

- 原PM报告：[kiana-ai](../../reports/crate-pm-audit/kiana-ai.md)；原工程报告：[kiana-ai](../../reports/crate-gap-audit/kiana-ai.md)。
- Phase III历史结果候选：[W15-S1](slices/W15-S1_result.md)。
- Phase IV目标候选：`W20-S11`、`W22-S4`；已有结果：[W20-S11](slices/W20-S11_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-ai::GAP-01` | Must-Have | Fast Mode（及 Verbosity）沦为开箱不可用的“幽灵开关”，且 Anthropic Fast Mode 费用少算 6 倍 | 待回填 |
| `kiana-ai::GAP-02` | Must-Have | Provider 层 429/5xx/网络抖动重试完全“黑盒静默”，用户面对长达 60 秒假死无倒计时 | 待回填 |
| `kiana-ai::GAP-03` | Must-Have | 所有底层网络、TLS 证书、代理与本地端口错误被压扁为 `"fetch failed"`，排障彻底失明 | 待回填 |
| `kiana-ai::GAP-04` | Must-Have | 自定义 OpenAI-compatible 网关与本地离线模型接入摩擦高，且未知端点默认参数极易触发 400 | 待回填 |
| `kiana-ai::GAP-05` | Quick-Win | `kiana-ai` CLI 细节残留：帮助文档错写 `npx`、密钥明文回显、`auth.json` 异常吐 V8 报错 | 待回填 |
| `kiana-ai::GAP-06` | Quick-Win | `text_verbosity.rs` 在底层库直接向 `stderr` 裸写 `Warning:`，污染 TUI 界面与脚本管道 | 待回填 |
| `kiana-ai::GAP-07` | Quick-Win | 环境变量兼容“差一口气”：漏认 `GOOGLE_API_KEY` 别名，Windows 下 GCP ADC 路径查不到 | 待回填 |
| `kiana-ai::GAP-08` | Should-Have | 9 套 OAuth 登录体验割裂：无 SSH/无头自动感知、部分端口冲突硬崩、缺超时且报错文案参差不齐 | 待回填 |
| `kiana-ai::GAP-09` | Should-Have | 思考档位（Thinking/Effort）“静默向上升档”且 `xhigh`/`max` 预算塌陷，耗时与成本失控 | 待回填 |
| `kiana-ai::GAP-10` | Should-Have | 中文/CJK Token 估算系统性低估 5~7 倍，导致上下文预算夹取与自动压缩屡屡慢半拍 | 待回填 |
| `kiana-ai::GAP-11` | Nice-to-Have | 缺少一键网关体检（`preflight`/`doctor`）与离线友好的模型目录 ETag 热更新 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-ai::KAI-01` | P0 | request_policy 与协议适配器双重 cache_control 断点注入冲突，导致 Anthropic 多轮工具调用硬失败并破坏 1h TTL | 待回填 |
| `kiana-ai::KAI-02` | P0 | 无平台守卫的硬编码 Unix `libc` FFI 与 `sh -c` 导致 Windows 目标编译直接失败 | 待回填 |
| `kiana-ai::KAI-03` | P1 | OpenAI Codex WebSocket 与 SSE 传输层多重缺陷（无代理/永久降级泄漏/无超时/CRLF 断帧/JWT Base64URL 错误/重放 4xx） | 待回填 |
| `kiana-ai::KAI-04` | P1 | 主流 Provider 前沿协议能力代差（Server Tools / 服务端 Compaction / 全局缓存域 / 限流快照 / Thinking 签名自愈） | 待回填 |
| `kiana-ai::KAI-05` | P1 | 重试/限流与流式可靠性碎片化：Bedrock 退避不可取消、Google 忽略传输错误与 Retry-After、缺 401 刷新/熔断与流式看门狗 | 待回填 |
| `kiana-ai::KAI-06` | P1 | 6 个适配器每请求重建 HTTP 客户端且 Bedrock/Vertex 凭据零缓存，造成严重冷握手与重复换签损耗 | 待回填 |
| `kiana-ai::KAI-07` | P2 | 编译期模型目录与代码膨胀债：10k 行仅测目录工具编入主库、双份校验、declarative 孤岛代码与 TS 同步依赖 | 待回填 |
| `kiana-ai::KAI-08` | P2 | 安全缺口：CLI 密钥明文回显、IMDSv1 静默降级与 SSRF 风险、无超时 credential_process 及小写 HTTP 方法绕过 | 待回填 |
| `kiana-ai::KAI-09` | P3 | 缺少企业自定义 CA/mTLS 支持、Prompt Cache Break 归因可观测性与静默异常告警 | 待回填 |

<a id="kiana-chord"></a>
### kiana-chord

- 原PM报告：[kiana-chord](../../reports/crate-pm-audit/kiana-chord.md)；原工程报告：[kiana-chord](../../reports/crate-gap-audit/kiana-chord.md)。
- Phase III历史结果候选：[W15-S2](slices/W15-S2_result.md)。
- Phase IV目标候选：`W20-S12`、`W23-S4a`；已有结果：[W20-S12](slices/W20-S12_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-chord::CHORD-PM-01` | Must-Have | Schema 校验报错“只判错、不指路”，且 additionalProperties 噪音挤占前 3 条配额 | 待回填 |
| `kiana-chord::CHORD-PM-02` | Must-Have | 跨链路 WireError 静默丢弃 ChordError.details 与错误链，并误剥普通错误前缀 | 待回填 |
| `kiana-chord::CHORD-PM-03` | Must-Have | 慢消费者降级（PendingOps）黑盒且无字节预算，叠加进程级同步发布队列损伤流式体验 | 待回填 |
| `kiana-chord::CHORD-PM-04` | Must-Have | Rust 开发者心智模型被 JS/TypeBox 移植细节绑架：~kind 隐形陷阱、双上下文混淆与空壳 API 噪音 | 待回填 |
| `kiana-chord::CHORD-PM-05` | Quick-Win | Frame::validate 将 hold.at/call.member/state.m 为空误报为 "name must not be empty" 且漏检 resync.m | 待回填 |
| `kiana-chord::CHORD-PM-06` | Quick-Win | 订阅句柄不支持 RAII 自动退订易致泄漏，且 StaticRegistryView::subscribe 首次回调持锁自死锁 | 待回填 |
| `kiana-chord::CHORD-PM-07` | Quick-Win | 契约 Token、跨版本绑定与 SQLite 迁移报错缺少明细上下文与下一步可操作建议 | 待回填 |
| `kiana-chord::CHORD-PM-08` | Should-Have | delta/diff 依赖指针身份导致 Rust 独立 JSON 对象数组更新退化为整段 Splice | 待回填 |
| `kiana-chord::CHORD-PM-09` | Should-Have | OutputBuffer 消毒删掉 ESC/\r 却遗留 "[31m" 乱码与粘连进度条，且缺少 Head+Tail 双端保留 | 待回填 |
| `kiana-chord::CHORD-PM-10` | Nice-to-Have | 缺少开箱即用的 context::with_timeout、协议帧单行日志摘要与契约注册期 Schema 体检 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-chord::CHORD-001` | P0 | SQLite 驱动在异步事件循环主线程同步阻塞执行磁盘 I/O 与 5s busy_timeout，且单连接 SerialQueue + 全量 BEGIN IMMEDIATE 废除 WAL 并发读并存在互斥锁中毒隐患 | 待回填 |
| `kiana-chord::CHORD-002` | P0 | TypeBox Schema 校验与规范化引擎存在循环 $ref 无界递归栈溢出崩溃与无界回溯 ReDoS 漏洞 | 待回填 |
| `kiana-chord::CHORD-003` | P0 | AbortSignal::any 存在 TOCTOU 竞态导致取消信号永久丢失，且 abort() 写序窗口丢失真实 AbortReason | 待回填 |
| `kiana-chord::CHORD-004` | P1 | 近 59% 源码（~12,457 行）为未接线/半退役 Chord 分布式对象孤岛，与 kiana-session-core::work_protocol 形成双轨协议并残留 7 个零引用依赖与失效 feature | 待回填 |
| `kiana-chord::CHORD-005` | P1 | Delta/Diff 引擎在 kiana-durable 提交热路径上存在容器引用身份恒失效、多重整树深比较与流式文本 O(N²) 拷贝瓶颈 | 待回填 |
| `kiana-chord::CHORD-006` | P1 | Schema 校验引擎每次调用深拷贝整棵 schema 树、零缓存重编译正则且 anyOf 不短路，带来数量级热路径开销 | 待回填 |
| `kiana-chord::CHORD-007` | P1 | SQLite 门面丢弃结构化错误码迫使下游用 ErrorSlot 旁路偷渡错误，且沿用 JS 2^53 整数截断导致合法 i64 写入成功却读回失败 | 待回填 |
| `kiana-chord::CHORD-008` | P2 | Delta Wire 路径字典（Encoder/Decoder）与 PendingOps 字节内存均无上限，存在长连接内存泄漏与 OOM DoS 隐患 | 待回填 |
| `kiana-chord::CHORD-009` | P2 | Output::Progress 依赖非单调墙钟（NTP 回拨停摆）、stop() 后调用 mark_and_wait() 永久挂起且 Drop 取消行为与文档契约冲突 | 待回填 |
| `kiana-chord::CHORD-010` | P3 | 核心热路径缺失可观测性指标、Op::Truncate 公开文档与实现语义完全相反且为模拟 Node errno 保留无必要 libc 平台耦合 | 待回填 |

<a id="kiana-sdk"></a>
### kiana-sdk

- 原PM报告：[kiana-sdk](../../reports/crate-pm-audit/kiana-sdk.md)；原工程报告：[kiana-sdk](../../reports/crate-gap-audit/kiana-sdk.md)。
- Phase III历史结果候选：[W15-S3](slices/W15-S3_result.md)。
- Phase IV目标候选：`W20-S13`、`W25-S5`；已有结果：[W20-S13](slices/W20-S13_result.md)、[W25-S5](slices/W25-S5_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-sdk::SDK-PM-01` | Must-Have | 报错归因一团浆糊：SdkError 无法区分安装路径、鉴权、权限与预算失败，且 connect() 延迟暴露启动崩溃 | 待回填 |
| `kiana-sdk::SDK-PM-02` | Must-Have | 缺少多语言 SDK（TypeScript / Python）与可发布分发链路，将 90%+ AI 应用开发者挡在门外 | 待回填 |
| `kiana-sdk::SDK-PM-03` | Must-Have | 高频核心能力半截子：无自定义工具与多模态输入、无按轮结构化输出泛型解析、连 session_id 都查不到 | 待回填 |
| `kiana-sdk::SDK-PM-04` | Quick-Win | 流式文本存在 TextDelta vs MessageUpdate 隐形暗坑，且缺少 text_delta() / futures::Stream / 一键 prompt() | 待回填 |
| `kiana-sdk::SDK-PM-05` | Quick-Win | 配置与权限回调样板过重：KianaOptions 缺 Builder/Clone/Debug，简单审批回调竟要 25 行 struct + Box::pin | 待回填 |
| `kiana-sdk::SDK-PM-06` | Quick-Win | 漏掉 --yes 与 --approve 关键无头开关，误导用户改用危险的 BypassPermissions，且成功退出时彻底吞掉 stderr 告警 | 待回填 |
| `kiana-sdk::SDK-PM-07` | Quick-Win | 取消与超时体验割裂：Drop 超时 Query 不中断仍在烧 Token 的子进程任务，且 close() 超时写死不可配置 | 待回填 |
| `kiana-sdk::SDK-PM-08` | Should-Have | Crate 边界混杂：大量代码是与 KianaClient 毫无关联的云端/远控纯契约（gateway/identity/mesh/sync），破坏文档与心智清晰度 | 待回填 |
| `kiana-sdk::SDK-PM-09` | Should-Have | 缺少启动前参数冲突校验，且强类型事件流遗漏高频审批/执行事件、缺少轮次工具调用聚合视图 | 待回填 |
| `kiana-sdk::SDK-PM-10` | Nice-to-Have | 缺少开箱即用的测试替身（Mock / Replay）与多传输抽象，下游应用难以对 Agent 集成写确定性单测 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-sdk::SDK-001` | P0 | `read_stdout` 缺少权限回调 panic 隔离与读错误联动终止，导致 `Query` 永久死锁与子进程滞留 | 待回填 |
| `kiana-sdk::SDK-002` | P0 | `KianaSession::close()` 与 `ADR-018` 退出码契约冲突，在失败轮次或 `interrupt()` 后优雅关闭必报 `SdkError::Exit` | 待回填 |
| `kiana-sdk::SDK-003` | P1 | `gateway`/`identity`/`mesh`/`sync` 占 crate 57% 代码却为零调用孤岛，且与 Kiana 真实运行时/Worker 线协议不兼容分裂 | 待回填 |
| `kiana-sdk::SDK-004` | P1 | 云端/Mesh 契约模块存在明文 HTTP 传 Bearer、Windows UNC 路径放行、无边界 E2EE 校验与可爆破 Step-Up 等安全缺口 | 待回填 |
| `kiana-sdk::SDK-005` | P1 | 核心 SDK 能力相对标杆存在显著代差：缺失会话恢复/分叉、强类型事件与结构化输出泛型、多模态输入及工具/Hook 回调 | 待回填 |
| `kiana-sdk::SDK-006` | P1 | 缺乏进程内嵌入式 Rust API 与多传输统一抽象（且与内部三套门面割裂），完全缺失 TypeScript / Python SDK 生态 | 待回填 |
| `kiana-sdk::SDK-007` | P2 | `abandoned_queries` 存在畸形行计数失步风险，且全链路缺失 `CancellationToken`、启动握手与有界流控 | 待回填 |
| `kiana-sdk::SDK-008` | P2 | 内联 `--json-schema` 易触及 OS 命令行长度上限、缺失进程组/Job Object 清理且 Windows 零集成测试 | 待回填 |
| `kiana-sdk::SDK-009` | P3 | 缺失运行期 stderr/结构化日志钩子与 `futures::Stream` 实现，选项 API 缺少 `#[non_exhaustive]` 演进防线 | 待回填 |

<a id="kiana-agent-core"></a>
### kiana-agent-core

- 原PM报告：[kiana-agent-core](../../reports/crate-pm-audit/kiana-agent-core.md)；原工程报告：[kiana-agent-core](../../reports/crate-gap-audit/kiana-agent-core.md)。
- Phase III历史结果候选：[W15-S4](slices/W15-S4_result.md)。
- Phase IV目标候选：`W20-S14`、`W22-S5`；已有结果：[W20-S14](slices/W20-S14_result.md)。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-agent-core::PM-01` | Must-Have | 中途插话（Steering）存在“假即时”滞后：工具批次内与流式生成期完全不感知，用户只能粗暴 abort() | 待回填 |
| `kiana-agent-core::PM-02` | Must-Have | TurnCapped 与 TimeCapped 预算超限直接硬截断、无体面收尾总结，且 transcript 无法自描述停止原因 | 待回填 |
| `kiana-agent-core::PM-03` | Must-Have | 预算预警、成本未知与 LoopGuard 命中对终端用户完全黑盒静默，且 LoopDetected 触发双重 agent_end | 待回填 |
| `kiana-agent-core::PM-04` | Must-Have | 并行工具批次遇单个 Sequential 即整批降级串行，且审批预检导致前置工具“假转圈”与无并发上限 | 待回填 |
| `kiana-agent-core::PM-05` | Must-Have | ContextReport 归因过粗且把估算残差错归给 prompt:overhead，用户看不清“Token 到底花在哪” | 待回填 |
| `kiana-agent-core::PM-06` | Quick-Win | LoopGuard 脱困提醒文案一刀切、中文按字节切块易误报且谎称 64-char，硬停缺恢复指引 | 待回填 |
| `kiana-agent-core::PM-07` | Quick-Win | 未知工具仅返回冰冷的 "Tool X not found"，缺少相似工具名纠错建议（Did you mean?） | 待回填 |
| `kiana-agent-core::PM-08` | Quick-Win | BudgetWarning 墙钟用裸毫秒呈现、缺剩余量与分级紧迫度，且 XML ratio 与正文百分比自相矛盾 | 待回填 |
| `kiana-agent-core::PM-09` | Quick-Win | Rust crate 仍残留 TS/npm 版 README.md、JS 驼峰符号提示与 V8 风格代理报错文案 | 待回填 |
| `kiana-agent-core::PM-10` | Should-Have | 流式取消（abort）后无法直接 continue_() 一键重试，且可能残留半截未完成 ToolCall 块 | 待回填 |
| `kiana-agent-core::PM-11` | Should-Have | 嵌入式 Rust DX 陷阱：低层流遇错永久挂起、Subscription 非 RAII 退订、缺 Builder 与同步订阅 | 待回填 |
| `kiana-agent-core::PM-12` | Nice-to-Have | 手工压缩观测 observe_condensation 缺少过程进度反馈（Started 为死代码）与分因超时提示 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-agent-core::DEF-001` | P0 | LoopGuard 硬停破坏事件生命周期契约：缺失 TurnEnd 并经 Agent 双发 AgentEnd，导致末轮用量被合成空消息覆写与遥测孤儿 Span | 待回填 |
| `kiana-agent-core::DEF-002` | P0 | 工具并发调度缺乏读写安全分级、互斥屏障与并发限流：默认全并行引发 bash/写工具竞态，任一顺序工具即全批次退化且无流式执行 | 待回填 |
| `kiana-agent-core::DEF-003` | P1 | 预算提醒、Final Turn 删工具与 LoopGuard 提醒经 Message::System 写入历史，击穿主流 Provider KV-Cache 并永久污染 Agent::reset() 基线 System Prompt | 待回填 |
| `kiana-agent-core::DEF-004` | P1 | LoopGuard 存在系统性假阳性与假阴性：多工具批次结果回溯失效、分页读文件硬停误杀、多字节 UTF-8 长周期跳过、Markdown 列表复读漏检与无流式早停 | 待回填 |
| `kiana-agent-core::DEF-005` | P1 | BudgetController 缺乏运行中墙钟强中断、动态切模型价格失步、cost_unknown 静默放行，且缺少工具调用数与单请求输入预算维度 | 待回填 |
| `kiana-agent-core::DEF-006` | P1 | Steering 响应粒度粗糙且取消不抢占非协作式流/工具：工具批次内不感知 Steering，流式 recv() 与 execute() 未与 CancellationToken 竞速 | 待回填 |
| `kiana-agent-core::DEF-007` | P2 | 结构化输出校验重试与 StopReason::Length 截断恢复缺失于 Core 层，AgentTool::{output_schema, replay} 为未接线死字段 | 待回填 |
| `kiana-agent-core::DEF-008` | P2 | 遥测与上下文报告失真及高开销：SessionTelemetry 后置零时长 Span 与每 Span tokio::spawn、TTFT/TTFM 未接线、RunCollector 启发式误判与 ContextReport 虚增未投影 Custom Token | 待回填 |
| `kiana-agent-core::DEF-009` | P2 | 流式增量 O(N²) 全量深拷贝、低层 agent_loop() 遇错静默永挂及 proxy.rs 硬编码禁用企业代理 | 待回填 |
| `kiana-agent-core::DEF-010` | P3 | 历史 Pi/TS 兼容遗留债：双路径默认 convert_to_llm 分裂、wire_keys::TagRemote 约 170 行不可达死代码与过时 TS/npm README | 待回填 |

<a id="kiana-durable"></a>
### kiana-durable

- 原PM报告：[kiana-durable](../../reports/crate-pm-audit/kiana-durable.md)；原工程报告：[kiana-durable](../../reports/crate-gap-audit/kiana-durable.md)。
- Phase III历史结果候选：[W15-S5](slices/W15-S5_result.md)。
- Phase IV目标候选：`W20-S15`、`W25-S3`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-durable::PM-DUR-01` | Must-Have | 崩溃重启后缺乏“续跑预演与恢复摘要”，用户无法看清哪些步骤已跳过、哪些将重跑、哪些将因副作用被中断或停泊 | 待回填 |
| `kiana-durable::PM-DUR-02` | Must-Have | 本地存储“只增不减”且无磁盘治理与损坏抢救能力，长期运行将导致日志无限膨胀、启动变慢甚至单行损坏锁死整库 | 待回填 |
| `kiana-durable::PM-DUR-03` | Must-Have | 卡住/失败任务的运维与排障“黑盒化”：无运行期暂停、无终态任务/会话查询、无时间停留与阶段轨迹 | 待回填 |
| `kiana-durable::PM-DUR-04` | Quick-Win | 清理全链路残留的 JS/TS 风格“非人话”报错文案，替换为准确、可复制的 Rust 排障提示 | 待回填 |
| `kiana-durable::PM-DUR-05` | Quick-Win | 纯只读内建工具 `read` 默认为 `ReplayPolicy::Unsafe`，导致崩溃续跑时“读文件也被当作有副作用而中断失败” | 待回填 |
| `kiana-durable::PM-DUR-06` | Quick-Win | `JsonlStorageOptions` 默认 `fsync: false`，与 `kiana-durable`“断电不丢”的产品心智承诺背道而驰 | 待回填 |
| `kiana-durable::PM-DUR-07` | Should-Have | 自定义持久任务与 Harness 初始化的 Rust API 样板爆炸、缺少类型安全，且关键恢复示例滞后于真实实现 | 待回填 |
| `kiana-durable::PM-DUR-08` | Should-Have | 无人值守长任务缺少“默认超时护栏”与“静默卡死探测”，单个挂起命令可无限期阻塞整条任务线 | 待回填 |
| `kiana-durable::PM-DUR-09` | Should-Have | `TaskGraphNode` 与 `QueuedItem` 信息密度偏低，缺少人类可读标签、耗时与重启计数，UI 渲染任务树成本高 | 待回填 |
| `kiana-durable::PM-DUR-10` | Nice-to-Have | 缺少面向版本升级与长任务排障的“离线重放/迁移验证器”与一键脱敏诊断包导出 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-durable::DUR-001` | P0 | JsonlStorage 缺失主日志压缩与内存淘汰、无跨进程文件锁及父目录 fsync，生产主路径存在 OOM 与数据损坏风险 | 待回填 |
| `kiana-durable::DUR-002` | P0 | JsonRecordStore（生产 cron 底座）在 Windows 缺失跨进程锁、阻塞事件循环，且存在 CAS 坏版本归零与未排序违约 | 待回填 |
| `kiana-durable::DUR-003` | P1 | 超 58% 源码（约 4.9 万行）为未接入生产主路径的孤岛与重复工具栈，且存在跨 9 层 #[path] 依赖违规 | 待回填 |
| `kiana-durable::DUR-004` | P1 | SqliteStorage 在单连接队列上同步阻塞异步线程、只读物化误占写锁，且缺失多进程 ID 协调与 DB 唯一约束 | 待回填 |
| `kiana-durable::DUR-005` | P1 | Durable Execution 副作用幂等模型不完备：工具缺幂等键与心跳检查点，LLM 请求崩溃窗口无去重 | 待回填 |
| `kiana-durable::DUR-006` | P1 | 工作流/任务版本演化与回放验证薄弱：核心内建任务 migrate: None，缺版本钉扎/双路径 Patch 与离线回放校验 | 待回填 |
| `kiana-durable::DUR-007` | P1 | 单进程独占假设缺乏租约/心跳与 Fencing Token，并发进程打开即触发脑裂与重复调度 | 待回填 |
| `kiana-durable::DUR-008` | P2 | env::node::list_dir 非确定性排序与 ENOENT 脆弱性、计时器非 RAII 泄漏风险及死 feature/示例门控遗漏 | 待回填 |
| `kiana-durable::DUR-009` | P2 | 错误类型全面擦除、54 处静默吞掉 Mutex 中毒，且回收与关闭刷盘失败缺乏可观测性 | 待回填 |

<a id="kiana-core"></a>
### kiana-core

- 原PM报告：[kiana-core](../../reports/crate-pm-audit/kiana-core.md)；原工程报告：[kiana-core](../../reports/crate-gap-audit/kiana-core.md)。
- Phase III历史结果候选：[W15-S6](slices/W15-S6_result.md)。
- Phase IV目标候选：`W20-S16a`、`W22-S4`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-core::PM-CORE-01` | Must-Have | 企业网络自定义 CA / mTLS / 代理“半通不通”：环境变量命名割裂且默认与重定向客户端静默绕过 TLS 配置 | 待回填 |
| `kiana-core::PM-CORE-02` | Must-Have | 依赖工具（`rg`/`fd`）缺失时最长 120s 静默阻塞，缺少进度反馈、镜像配置与可复制手动安装指引 | 待回填 |
| `kiana-core::PM-CORE-03` | Must-Have | 大输出落盘 `artifact://` 后缺少回读引导、按行/UTF-8 安全分页与工具层对接，且与 `/tmp` 落盘双轨割裂 | 待回填 |
| `kiana-core::PM-CORE-04` | Quick-Win | 代理与网络报错充斥 Node 黑话且误导排障（拒收 `socks5h://`、代理不通甩锅目标域名、发出 `undici`/`(browser)` UA） | 待回填 |
| `kiana-core::PM-CORE-05` | Quick-Win | `KIANA_OFFLINE` 布尔语义在同一 crate 内自相矛盾，`KIANA_OFFLINE=false/0` 导致版本检查静默罢工 | 待回填 |
| `kiana-core::PM-CORE-06` | Quick-Win | `/release-notes` 细节打磨不足：本地存在旧 CHANGELOG 时丢弃新版 API 说明、旧版本排最前且参数提示不全 | 待回填 |
| `kiana-core::PM-CORE-07` | Should-Have | WSL / SSH / tmux 下浏览器打开与剪贴板存在体验断层，且 OSC 52 盲报复制成功 | 待回填 |
| `kiana-core::PM-CORE-08` | Should-Have | 原生 Rust 二进制的安装方式识别与自更新指引仍停留在 Node/npm 时代，误向用户展示旧 npm 包名 | 待回填 |
| `kiana-core::PM-CORE-09` | Should-Have | 内部模块开发者 DX 摩擦：公开契约残缺迫使下游复制私有缓存逻辑或依赖 `#[doc(hidden)]` 测试缝 | 待回填 |
| `kiana-core::PM-CORE-10` | Nice-to-Have | 管理类重试缺少 `Retry-After` 退避，且 `doctor` 缺少开箱即用的底层网络与进程运行态探针 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-core::CORE-001` | P0 | HTTP/TLS 调度器：自定义 CA/mTLS 在生产路径完全未接线，且存在配置擦除、fail-open 降级与企业网络能力代差 | 待回填 |
| `kiana-core::CORE-002` | P0 | output_guard stdout 接管脆弱：非 fd 级重定向已被 JS 扩展主路径绕过，且存在无界队列 OOM 与后台线程粗暴 exit(1) | 待回填 |
| `kiana-core::CORE-003` | P1 | artifact_store / output_budget / output_files：零 GC 淘汰导致磁盘无限膨胀，且存在覆写契约违背、符号链接绕过与热路径双重开销 | 待回填 |
| `kiana-core::CORE-004` | P1 | 进程管理与文件锁跨平台断裂：Windows 存活检查恒真且锁崩溃永久死锁、进程树终止易漏孤儿与同步超时挂死 | 待回填 |
| `kiana-core::CORE-005` | P1 | God-Crate 过度耦合：41 模块/34.7k 行 + 6 个零引用依赖 + 重型上行依赖阻塞 19 个下游 crate | 待回填 |
| `kiana-core::CORE-006` | P1 | syntax_highlight：6,304 行旧版 highlight.js 10.7.3 手写移植导致 167 种高频语言“假支持、零高亮”且缺流式与防卡死护栏 | 待回填 |
| `kiana-core::CORE-007` | P2 | fs_watch：薄壳非递归 notify 包装，缺少多订阅复用、防抖合并、缺失路径祖先监听与 canonical 路径映射 | 待回填 |
| `kiana-core::CORE-008` | P2 | tools_manager：二进制下载可选校验静默放行、外部解包阻塞 LocalSet 且缺 Zip-Slip 防护与并发锁 | 待回填 |
| `kiana-core::CORE-009` | P3 | 运行期诊断观测缺失与 event_bus 持锁 Drop 自锁隐患 | 待回填 |

<a id="kiana-env-client"></a>
### kiana-env-client

- 原PM报告：[kiana-env-client](../../reports/crate-pm-audit/kiana-env-client.md)；原工程报告：[kiana-env-client](../../reports/crate-gap-audit/kiana-env-client.md)。
- Phase III历史结果候选：[W15-S7](slices/W15-S7_result.md)。
- Phase IV目标候选：`W20-S16b`、`W25-S4`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-env-client::PM-01` | Must-Have | “有引擎无方向盘”：远端 SSH 能力完全孤立在测试中，终端用户零 CLI 入口、零文档、无打包二进制 | 待回填 |
| `kiana-env-client::PM-02` | Must-Have | 首次连接与 Host Key 确认体验断裂：不认既有 `~/.ssh/known_hosts`、无指纹确认交互且懒路径丢弃错误类型 | 待回填 |
| `kiana-env-client::PM-03` | Must-Have | 强制禁用 `ControlMaster`、交互认证与 Agent 转发，直接劝退企业 2FA 跳板机、加密私钥与远端 Git 用户 | 待回填 |
| `kiana-env-client::PM-04` | Must-Have | 仅支持裸机 SSH，完全缺失 Docker / Podman / DevContainer 本地容器环境一键接入能力 | 待回填 |
| `kiana-env-client::PM-05` | Quick-Win | Linux 连接超时或鉴权失败竟盲目回退跑 PowerShell 探测，导致超时等待翻倍至 120 秒且连撞两次鉴权 | 待回填 |
| `kiana-env-client::PM-06` | Quick-Win | 报错文案充斥 Node.js 机器码（`spawn ssh ENOENT`/`timeout:undefined`/`code null`），不说人话也无下一步可复制操作 | 待回填 |
| `kiana-env-client::PM-07` | Quick-Win | 首次探测与上传 Daemon 全程黑盒静默（最高 300 秒），既无阶段/字节进度提示也无法 `Ctrl-C` 取消 | 待回填 |
| `kiana-env-client::PM-08` | Should-Have | 断线重连体验割裂且无状态可见性：30 秒静默假死、缺连接状态订阅流、闪断即杀光远端终端与任务 | 待回填 |
| `kiana-env-client::PM-09` | Should-Have | 默认配置门槛高且暗藏陷阱：不支持 `user@host:port` 速记、`login_shell` 默认关闭致 `PATH` 缺失、`cwd` 对 `~` 行为分叉 | 待回填 |
| `kiana-env-client::PM-10` | Nice-to-Have | 缺少一键连接体检（`kiana ssh doctor`）与远端环境身份铭牌，多机切换缺乏安全感与自检工具 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-env-client::ENV-CLI-001` | P0 | Workspace 完全孤岛化：1.5 万行代码未接入任何生产主路径，且与 kiana-tools 工具契约割裂 | 待回填 |
| `kiana-env-client::ENV-CLI-002` | P0 | 远端命令与文件操作完全裸奔：零远端沙箱、零网络策略代理、零凭证脱敏 | 待回填 |
| `kiana-env-client::ENV-CLI-003` | P0 | Connection 强引用闭环导致 Drop 时 SSH 进程与后台任务永久泄漏，且缺 SIGKILL 升级与 pending() 永久挂起隐患 | 待回填 |
| `kiana-env-client::ENV-CLI-004` | P1 | 断线即杀命令与句柄：缺乏可恢复会话（Session Resume）与命令中断线续传，且 stdout EOF 假死 30s | 待回填 |
| `kiana-env-client::ENV-CLI-005` | P1 | kiana-env 二进制打包与跨平台分发链路断裂，且上传流程无压缩、内存峰值 3 倍放大与多客户端互删 | 待回填 |
| `kiana-env-client::ENV-CLI-006` | P1 | 强制禁用 SSH ControlMaster 复用与转发，缺 ConnectTimeout/ProxyJump 编程配置导致多倍握手延迟与场景受限 | 待回填 |
| `kiana-env-client::ENV-CLI-007` | P1 | 帧协议与并发正确性缺陷：发送端缺 16 MiB 上限校验、无界队列 OOM、ID 回绕撞 0、行读取器并发重复及路径错用本地 cwd | 待回填 |
| `kiana-env-client::ENV-CLI-008` | P2 | 单线程 LocalSet 同步阻塞文件 I/O 风险，且 Windows 客户端与非 POSIX 登录 Shell 支持残缺 | 待回填 |
| `kiana-env-client::ENV-CLI-009` | P2 | 零结构化可观测性与无副作用状态查询 API，且 SSH 错误诊断缺少凭据脱敏 | 待回填 |
| `kiana-env-client::ENV-CLI-010` | P3 | 传输层硬耦合于子进程 stdio 管道，缺乏可扩展 Transport 抽象以支撑容器、WebSocket 与中继隧道场景 | 待回填 |

<a id="kiana-permissions"></a>
### kiana-permissions

- 原PM报告：[kiana-permissions](../../reports/crate-pm-audit/kiana-permissions.md)；原工程报告：[kiana-permissions](../../reports/crate-gap-audit/kiana-permissions.md)。
- Phase III历史结果候选：[W16-S1](slices/W16-S1_result.md)。
- Phase IV目标候选：`W20-S17a`、`W22-S6`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-permissions::PERM-01` | Must-Have | 审批弹窗「总是允许」是黑箱，且对高频命令存在“写盘死规则→反复弹窗”的幽灵批准死循环 | 待回填 |
| `kiana-permissions::PERM-02` | Must-Have | 5 种权限模式认知倒挂（`default` 不是默认、宽松度乱序）且快捷键循环直接“吞掉”默认的 `workspace` 模式 | 待回填 |
| `kiana-permissions::PERM-03` | Must-Have | 只读/计划模式（`read-only`）代码探索频繁卡壳：漏配已校验命令、搜索含 `/` 字符串被误判越界、PowerShell 全挂 | 待回填 |
| `kiana-permissions::PERM-04` | Must-Have | 被拒绝/询问时“只报死因不指路”：缺命中规则与来源层、裸露内部枚举码、原因混为一谈 | 待回填 |
| `kiana-permissions::PERM-05` | Must-Have | 缺少权限规则试运行（Dry-run / Explain）与遮蔽/死规则检测，管理员只能靠“实战踩坑”调试策略 | 待回填 |
| `kiana-permissions::PERM-06` | Quick-Win | 审批摘要与模式说明多处“文字失实与关键信息漏印”：`web_fetch` 漏印域名、过时尾注、`write writes` 病句 | 待回填 |
| `kiana-permissions::PERM-07` | Quick-Win | 危险审批卡对视觉用户隐藏 `Ctrl+Enter` 确认键，且中英文提示严重混杂割裂 | 待回填 |
| `kiana-permissions::PERM-08` | Quick-Win | `workspace` 默认模式对常见开发环境变量与引号内 `eval`/`exec` 过度敏感，引发高频无意义弹窗 | 待回填 |
| `kiana-permissions::PERM-09` | Should-Have | 四套规则语法并存且 CLI 与配置解析不一致，`/permissions` 录入报错吞掉具体诊断 | 待回填 |
| `kiana-permissions::PERM-10` | Should-Have | 会话级临时批准无法查看/单条撤销且会被静默清空，审批卡拒绝无法附带纠偏反馈 | 待回填 |
| `kiana-permissions::PERM-11` | Nice-to-Have | 缺少“带安全护栏的自动放行模式”，高心流用户在“高频弹窗”与“彻底裸奔（`bypass` 关闭安全地板）”间被迫二选一 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-permissions::PERM-001` | P0 | POSIX 手写 Shell 解析器存在多条高危绕过链（heredoc -s、trap/alias/source/git -c/fd -x、进程替换与 Zsh 语法），可击穿灾难性命令拒绝、Deny 规则与 Workspace 自动放行 | 待回填 |
| `kiana-permissions::PERM-002` | P0 | PowerShell 块注释 `<# ... #>` 导致 `powershell_words` 吞词归空，且灾难性检测/内层脚本/路径与网络提取全链路未对齐 PowerShell 语义 | 待回填 |
| `kiana-permissions::PERM-003` | P0 | ADR-005 安全地板未内聚进 `PermissionEngine::evaluate`，叠加粘连选项路径、无 scheme URL 与大小写匹配漏洞导致凭据及域名 Deny 可绕过 | 待回填 |
| `kiana-permissions::PERM-004` | P1 | 只读 Shell 分类器采用 9 命令黑名单与粗糙位置参数路径误判，兼具高频误报、越界读漏报与 PowerShell 只读缺失 | 待回填 |
| `kiana-permissions::PERM-005` | P1 | `ExactArgv` 未接入审批闭环导致内联脚本「总是允许」落盘失效，同时高危子命令（`kubectl delete`/`npm run`/`git config`/`uv run`）被过度泛化为宽泛前缀 Allow | 待回填 |
| `kiana-permissions::PERM-006` | P1 | 缺乏 AI 辅助语义守卫与审批风险解释抽象层，在静态弹窗与高危 `bypass` 之间存在能力断层 | 待回填 |
| `kiana-permissions::PERM-007` | P1 | 决策缺乏结构化规则溯源、遮蔽检测与离线干跑/自测工具链，且 `parse_rule_spec` 分裂导致 CLI 通配域名解析失效 | 待回填 |
| `kiana-permissions::PERM-008` | P2 | 策略表达局限于扁平单维度规则，缺少组合条件、MCP 参数谓词、多主体模型与显式 `host_executable` 治理 | 待回填 |
| `kiana-permissions::PERM-009` | P2 | 评估热路径存在无索引多遍扫描、重复片段解析与三次计算 `virtual_operations`，且 `argv:` 文本往返损毁并残留死代码 | 待回填 |

<a id="kiana-session-core"></a>
### kiana-session-core

- 原PM报告：[kiana-session-core](../../reports/crate-pm-audit/kiana-session-core.md)；原工程报告：[kiana-session-core](../../reports/crate-gap-audit/kiana-session-core.md)。
- Phase III历史结果候选：[W16-S2](slices/W16-S2_result.md)。
- Phase IV目标候选：`W20-S17b`、`W23-S4`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-session-core::PM-01` | Must-Have | 会话列表与跨会话全文检索缺乏轻量索引与命中摘要：会话增多后既慢又吃内存，且无法按标签/书签/片段直达 | 待回填 |
| `kiana-session-core::PM-02` | Must-Have | 跨会话统计 /stats 对 Fork/分支会话严重重复计费，且缺少指导省钱决策的缓存收益与归因洞察 | 待回填 |
| `kiana-session-core::PM-03` | Must-Have | 跨终端多开冲突报错黑盒无逃生引导，且分支指针不持久化与静默 adopt 会劫持已选分支 | 待回填 |
| `kiana-session-core::PM-04` | Quick-Win | 会话损坏/锁冲突/目录失效/统计缓存警告全是底层术语，不说人话也不给下一步可复制命令 | 待回填 |
| `kiana-session-core::PM-05` | Quick-Win | doctor/repair 缺少核心层干跑损益预览与人话策略说明，CLI 直接泄露 Rust Debug 枚举名 | 待回填 |
| `kiana-session-core::PM-06` | Quick-Win | /stats 强制按 UTC 切天致跨时区 Streak 失真，且隐藏损坏文件具体路径与会话标题 | 待回填 |
| `kiana-session-core::PM-07` | Quick-Win | 留存清理默认不保护已命名会话、预览只印 UUID 路径，且 .trash 回收站“只进不出”缺管理闭环 | 待回填 |
| `kiana-session-core::PM-08` | Should-Have | 缺少“人工标题 vs 自动标题”隔离机制与会话级标签/置顶/归档数据模型 | 待回填 |
| `kiana-session-core::PM-09` | Should-Have | 多分支探索缺少轻量分支头摘要/分叉对比 API，且核心层导出仅支持原始 JSONL（缺 Markdown 与覆写保护） | 待回填 |
| `kiana-session-core::PM-10` | Nice-to-Have | 缺少“高消费热点会话榜（Top Cost Sessions）”与跨会话轻量提示词历史复用能力 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-session-core::SC-01` | P0 | repair_request_view 按 tool_call_id 误删全部重复 tool_result 导致发包 400，且恢复分类漏判尾部 toolResult 与压缩边界 | 待回填 |
| `kiana-session-core::SC-02` | P0 | 分支回溯与上下文投影热路径缺失 parentId 环检测，损坏或恶意 JSONL 直接引发 OOM 或冻结 LocalSet 主线程 | 待回填 |
| `kiana-session-core::SC-03` | P0 | 并发写入保护三处断裂：ensure_writer_lease 清空 file_identity 绕过外部条目采纳、HistorySnapshot 漏检分支切换及锁清理缺失 | 待回填 |
| `kiana-session-core::SC-04` | P1 | Append-only JSONL 缺乏 SQLite 索引与头尾有界扫描：O(N) 全文解析、LineReader 二次方退化及同步阻塞 LocalSet | 待回填 |
| `kiana-session-core::SC-05` | P1 | 内存模型存在 5 倍冗余副本与每轮投影全量深克隆，长会话及多模态场景内存暴涨 | 待回填 |
| `kiana-session-core::SC-06` | P1 | 3,909 行零内部耦合的 work_protocol 错置于 L5 会话数据层，引发 Tauri 依赖污染与全工作区编译雪崩 | 待回填 |
| `kiana-session-core::SC-07` | P2 | 会话发现单点脆弱、双 JSON 解析器分叉、wire_keys 绕过与硬编码 Linux errno 破坏 macOS 兼容 | 待回填 |
| `kiana-session-core::SC-08` | P2 | fork/branch/迁移备份与导出路径缺失 0600 权限强制（原 0600 会话备份反降级为 0644）且导出非原子写 | 待回填 |
| `kiana-session-core::SC-09` | P2 | 22.5k 行存储层零 tracing/指标埋点、列表/发现路径静默吞错且 Io 错误变体混杂伪 JS 异常 | 待回填 |

<a id="kiana-compaction"></a>
### kiana-compaction

- 原PM报告：[kiana-compaction](../../reports/crate-pm-audit/kiana-compaction.md)；原工程报告：[kiana-compaction](../../reports/crate-gap-audit/kiana-compaction.md)。
- Phase III历史结果候选：[W16-S3](slices/W16-S3_result.md)。
- Phase IV目标候选：`W20-S18a`、`W22-S7`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-compaction::PM-01` | Must-Have | 摘要请求自身超窗（PTL）无渐进剥头重试，ptl.rs 与自动溢出降级未打通导致满窗死锁 | 待回填 |
| `kiana-compaction::PM-02` | Must-Have | 压缩后恢复机制信任边界倒置（Plan/Skills 被标为禁止遵循），且预算误将 tokens 写成 chars 缩水 4 倍 | 待回填 |
| `kiana-compaction::PM-03` | Must-Have | 摘要模板缺用户纠偏与验证状态、Split-turn 错套全局 7 段模板，且字符串全等合并制造“僵尸 Active” | 待回填 |
| `kiana-compaction::PM-04` | Must-Have | 缺少“距自动压缩剩余 X%”前置预警与窗口自适应默认阈值，小窗死锁、大窗拖到 98% 才压 | 待回填 |
| `kiana-compaction::PM-05` | Quick-Win | 压缩与溢出报错充斥底层研发术语（UUID / migration / tool pairing），缺人话说明与可复制自救命令 | 待回填 |
| `kiana-compaction::PM-06` | Quick-Win | 摘要 Prompt 缺首尾“严禁调工具”强护栏，且 Fallback 只拿最后一句当目标（max_user_lines 沦为死配置） | 待回填 |
| `kiana-compaction::PM-07` | Quick-Win | 文件追踪漏认 file_path / patch 类工具，且摘要末尾无限平铺绝对路径并和 ## Files 重复两遍 | 待回填 |
| `kiana-compaction::PM-08` | Should-Have | 中文 / CJK 场景下 chars/4 低估真实 Token 3–5 倍，导致剪枝、保留区切点与压缩时机全面失准 | 待回填 |
| `kiana-compaction::PM-09` | Should-Have | 压缩过程与结果黑盒化：缺压后收益/耗时/恢复清单展示、静默降级无通知，且压缩后粗暴清屏 | 待回填 |
| `kiana-compaction::PM-10` | Should-Have | 分支摘要硬丢全部 toolResult 且失败直接卡死切换；/compact <focus> 缺乏引导与局部压缩能力 | 待回填 |
| `kiana-compaction::PM-11` | Nice-to-Have | 摘要强制禁用 Prompt Cache 且缺乏后台预压缩，大上下文压缩冷等待 20–40 秒且双倍计费 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-compaction::CMP-01` | P0 | 摘要生成路径缺乏输入窗口分段与 PTL 恢复机制，且 `ptl.rs` / `run_compaction_pipeline` / `check_split_turn_pairing` 全量未接线导致溢出死锁 | 待回填 |
| `kiana-compaction::CMP-02` | P0 | `prune_tool_outputs` 忽视 `ContextEdit` 投影与压缩边界、覆写 artifact 路径并在摘要前抹除证据，`ArtifactRead` 保护协议不匹配失效 | 待回填 |
| `kiana-compaction::CMP-03` | P0 | 多轮结构化摘要与回退压缩存在静默数据损坏与丢失：`StructuredSummary::parse` 吞噬文件标签/split-turn 标记、`merge_structured` 累积幻影任务、`build_fallback_result` 丢弃 `previous_summary` | 待回填 |
| `kiana-compaction::CMP-04` | P1 | Pruning 与摘要请求系统性破坏服务端 KV-Cache 前缀（无热/冷缓存护栏原地改写 + 摘要强禁缓存并脱离主对话前缀重序列化） | 待回填 |
| `kiana-compaction::CMP-05` | P1 | 完全缺失 Provider 原生服务端压缩与 Context Management API 集成（Anthropic / OpenAI Responses V1&V2 / Bedrock） | 待回填 |
| `kiana-compaction::CMP-06` | P1 | Token 估算停留在粗粒度 `chars / 4`、缺失真实分词器与 `count_tokens` API，且与 `kiana-ai` 存在三套矛盾口径 | 待回填 |
| `kiana-compaction::CMP-07` | P1 | 压缩后恢复附件（`recovery.rs`）存在选新取旧 Bug、范围正文错位、忽略磁盘漂移、预算单位错配（4× 缩水）、非持久化与漏恢复活跃子任务 | 待回填 |
| `kiana-compaction::CMP-08` | P1 | 摘要 Prompt 与 `trust="untrusted"` 恢复附件未转义 XML 分隔标签，存在间接提示词注入（Delimiter Breakout）风险 | 待回填 |
| `kiana-compaction::CMP-09` | P1 | `prepare_compaction_scoped` 遗漏过滤 `scoped_projection.messages` 且跳过 `recovered_path_entries`，导致 Work 作用域 `tokens_before` 跨 Work 泄漏与锚点错位 | 待回填 |
| `kiana-compaction::CMP-10` | P2 | 缺少多级低延迟压缩策略梯队、切分 Turn 串行摘要使延迟翻倍、摘要序列化静默丢弃图片块 | 待回填 |

<a id="kiana-config"></a>
### kiana-config

- 原PM报告：[kiana-config](../../reports/crate-pm-audit/kiana-config.md)；原工程报告：[kiana-config](../../reports/crate-gap-audit/kiana-config.md)。
- Phase III历史结果候选：[W16-S4](slices/W16-S4_result.md)。
- Phase IV目标候选：`W20-S18b`、`W22-S8`、`W26-S2`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-config::PM-01` | Must-Have | 11 层配置“黑盒生效”与反向覆盖迷宫：缺少逐键覆盖链、精确文件归属与被锁原因 | 待回填 |
| `kiana-config::PM-02` | Must-Have | 项目信任弹窗“盲签”风险：不展示具体 Hooks / MCP / 扩展清单，且“信任父目录”无 $HOME / /tmp 护栏 | 待回填 |
| `kiana-config::PM-03` | Must-Have | 凭据存储与钥匙串体验断裂：macOS >2KB 写入硬失败、切模式丢登录态、库内裸 eprintln! 污染终端且缺过期提前刷新 | 待回填 |
| `kiana-config::PM-04` | Quick-Win | 登录引导文案指向不存在的本地文档路径，且缺少可复制环境变量与非交互登录命令 | 待回填 |
| `kiana-config::PM-05` | Quick-Win | 单键校验报错把 strict.rs 已算出的精确类型/范围/示例全部丢弃，且报错中英文混杂 | 待回填 |
| `kiana-config::PM-06` | Quick-Win | keybindings.json 语法或大小写出错静默“归零”，reload() 失败直接冲掉有效快捷键 | 待回填 |
| `kiana-config::PM-07` | Should-Have | IDE 自动补全“半成品”：238 个嵌套字段 0 描述、不自动写 "$schema"、hooks/profiles 无补全且 settings.json 不支持 JSONC | 待回填 |
| `kiana-config::PM-08` | Should-Have | 配置热重载“假成功”与作用域盲区：改坏文件误报 applied: true、无“需重启生效”提示，且漏监听键位/模型/MDM | 待回填 |
| `kiana-config::PM-09` | Should-Have | 键位自定义门槛高：缺模板脚手架、写回 API 与上下文分组，109 个扁平动作难以判断冲突 | 待回填 |
| `kiana-config::PM-10` | Nice-to-Have | 多环境 Profile 可发现性与排障对比体验不足：未知 profile 无拼写提示与列表，缺 config diff 预览 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-config::CFG-01` | P0 | `!command` 配置值求值缺乏信任/沙箱边界与异步取消，在 MCP 路径形成直接沙箱逃逸并阻塞单线程 `LocalSet` | 待回填 |
| `kiana-config::CFG-02` | P0 | 企业/MDM 策略层优先级倒置且 MDM 校验/探测失败 Fail-Open 整层丢弃，管理员策略可被下层静默覆写或绕过 | 待回填 |
| `kiana-config::CFG-03` | P0 | Windows 系统钥匙串完全缺失，且 macOS 整表 4 KiB 交互行上限导致多 OAuth 凭据写入在 `auto` 模式下直接硬失败 | 待回填 |
| `kiana-config::CFG-04` | P1 | `proper-lockfile` 遗留目录锁导致每次配置读写派生 OS 线程、只读路径强加排他写锁，且 Windows 崩溃存在永久 `ENOTEMPTY` 死锁风险 | 待回填 |
| `kiana-config::CFG-05` | P1 | 默认开启的 `CacheWarmer` 成本模型严重失真、Miss/错误后死循环续排烧钱，且高频克隆全量上下文 | 待回填 |
| `kiana-config::CFG-06` | P1 | 11 层配置架构过度膨胀且可调试性断裂（`EnvDefault` 14/15 未接线、单层查询遗漏 MDM/drop-in、`explain` 与 `ConfigLayerView` 失真） | 待回填 |
| `kiana-config::CFG-07` | P2 | `SettingsWatcher` 空闲 40 Hz 忙轮询 + 每 5 秒双 `fsync` 争抢共享心跳文件 + 重载同步阻塞 `LocalSet` | 待回填 |
| `kiana-config::CFG-08` | P2 | `cloud_sync` / `config_sync_engine` 为 746 行未接线孤岛代码（含幽灵设置键）且手写 Schema 四处分裂 | 待回填 |

<a id="kiana-hooks"></a>
### kiana-hooks

- 原PM报告：[kiana-hooks](../../reports/crate-pm-audit/kiana-hooks.md)；原工程报告：[kiana-hooks](../../reports/crate-gap-audit/kiana-hooks.md)。
- Phase III历史结果候选：[W16-S5](slices/W16-S5_result.md)。
- Phase IV目标候选：`W20-S18c`、`W23-S5`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-hooks::PM-01` | Must-Have | matcher 大小写与工具别名未归一化，导致官方首例与 Claude Code 配置静默失效 | 待回填 |
| `kiana-hooks::PM-02` | Must-Have | 项目级 Hook 首次信任“盲签”、/hooks 交互审批面板未接线上线且真实命令可被 statusMessage 遮蔽 | 待回填 |
| `kiana-hooks::PM-03` | Must-Have | 零 Schema 补全、零配置校验接入、零干跑测试与脚手架——配置与排障全靠手搓 JSON | 待回填 |
| `kiana-hooks::PM-04` | Must-Have | Hook 阻塞无归因、执行期默认静默无进度、256 条审计记录无用户可见入口 | 待回填 |
| `kiana-hooks::PM-05` | Quick-Win | HTTP Hook 静默忽略 if / once / statusMessage / async 字段（零告警），埋下全量外发陷阱 | 待回填 |
| `kiana-hooks::PM-06` | Quick-Win | 配置诊断与报错文案偏内部术语、缺拼写纠错与下一步可复制操作 | 待回填 |
| `kiana-hooks::PM-07` | Quick-Win | Prompt Hook 默认调用昂贵会话主模型且 JSON 解析对模型客套话零容错 | 待回填 |
| `kiana-hooks::PM-08` | Quick-Win | 两份官方 Hook 文档严重自相矛盾，CLI 引导链接指向过期 v1 指南 | 待回填 |
| `kiana-hooks::PM-09` | Should-Have | Command Hook 硬编码 /bin/sh、单车道串行队列阻塞后台任务且 64KB 暴力丢尾 | 待回填 |
| `kiana-hooks::PM-10` | Should-Have | 企业平台治理缺口：无 onFailure: block（Fail-Closed）、禁用企业代理、缺单 Hook 启停与 /reload 热重载 | 待回填 |
| `kiana-hooks::PM-11` | Nice-to-Have | “保存后自动 fmt/lint”缺统一 touched_files 与多工具 if 语法，且缺 type: agent 智能验收 Hook | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-hooks::HOOK-001` | P0 | TrustHasher 遗漏 HTTP headers/allowedEnvVars 及 async/model 等安全字段，导致内容审批被绕过并可静默窃取密钥 | 待回填 |
| `kiana-hooks::HOOK-002` | P0 | PreToolUse 的 prompt hook 返回 {"ok": true} 时误签发 HookDecision::Allow，静默绕过权限层 Ask 人工审批 | 待回填 |
| `kiana-hooks::HOOK-003` | P1 | 缺失 type: "agent" 多轮验证子代理 Hook 及 mcp_tool/回调 Handler，且 prompt hook 缺乏历史上下文与 Schema 约束 | 待回填 |
| `kiana-hooks::HOOK-004` | P1 | Hook 事件覆盖（15 vs 27）与事件专属输出契约显著落后，缺失 Worktree/Task/Model 采样与工具输出改写能力 | 待回填 |
| `kiana-hooks::HOOK-005` | P1 | 异步 Hook 存在单 Worker 队头阻塞、无界队列、once 过早消费与并发竞态及缺少优雅关闭 | 待回填 |
| `kiana-hooks::HOOK-006` | P1 | HTTP Hook 静默丢弃 if/once/statusMessage 导致越权全量触发，且 matcher 与 if 存在别名割裂与表达力缺陷 | 待回填 |
| `kiana-hooks::HOOK-007` | P1 | 缺乏企业策略 Hook 的 on_failure: block Fail-Closed 机制，且共享的 max_denies_per_turn 可降级 Managed/Policy 硬拒绝 | 待回填 |
| `kiana-hooks::HOOK-008` | P2 | 非改写事件强制串行、SessionEnd 30s 串行超时、缺失跨层去重及热路径重复序列化 | 待回填 |
| `kiana-hooks::HOOK-009` | P2 | Windows 进程树清理为空实现且存在 cmd 引号/弹窗/shell 缺失；HTTP 硬编码 no_proxy 且白名单重定向遗漏回环 DNS 防护 | 待回填 |
| `kiana-hooks::HOOK-010` | P2 | 缺失 Command/HTTP 实时进度生命周期回调（迫使会话层影子解析）、缺失 additionalContext 溢出落盘保护与 tracing 埋点 | 待回填 |

<a id="kiana-desktop-core"></a>
### kiana-desktop-core

- 原PM报告：[kiana-desktop-core](../../reports/crate-pm-audit/kiana-desktop-core.md)；原工程报告：[kiana-desktop-core](../../reports/crate-gap-audit/kiana-desktop-core.md)。
- Phase III历史结果候选：[W19-S3](slices/W19-S3_result.md)、[W16-S6](slices/W16-S6_result.md)。
- Phase IV目标候选：`W21-S1`、`W24-S2`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-desktop-core::PM-01` | Must-Have | Sidecar 启动/断连与协议报错沦为“假自救”：SuggestedAction 不可执行、27/30 错误码缺引导且版本不匹配误报 TokenInvalid | 待回填 |
| `kiana-desktop-core::PM-02` | Must-Have | 远控 Mesh 与临时访客写审批缺少信任透明视图：待审批队列不可查、会话只露 UUID、配对丢倒计时 | 待回填 |
| `kiana-desktop-core::PM-03` | Must-Have | 应用内更新缺少桌面端完整生命周期契约（检查/更新日志/下载进度/稍后重启与 Windows 锁文件安全切换） | 待回填 |
| `kiana-desktop-core::PM-04` | Must-Have | 窗口记忆与本地偏好（DesktopStateV1）缺少多屏防跑偏与最大化态，且配置文件损坏会永久锁死保存 | 待回填 |
| `kiana-desktop-core::PM-05` | Quick-Win | 四处“开发者思维”状态错配：取消操作报 E_INVALID、已是最新版报 Downgrade、未开远控报“并发上限 0”、超长帧谎称离线 | 待回填 |
| `kiana-desktop-core::PM-06` | Quick-Win | Sidecar 自动重连窗口仅 1.75 秒且健康后不重置计数，日常合盖休眠累计 3 次即永久“假死” | 待回填 |
| `kiana-desktop-core::PM-07` | Quick-Win | 诊断日志与脱敏细节糙点：超长崩溃行静默消失、首行腰斩、中文标点被吞、企业代理账密漏脱敏 | 待回填 |
| `kiana-desktop-core::PM-08` | Should-Have | 深链体验缺少冷启动排队、过期/被替代态温和降级与高频协作路由支持 | 待回填 |
| `kiana-desktop-core::PM-09` | Should-Have | 流式高频输出时 EVENT_QUEUE=64 满压或单请求取消即强杀 Sidecar，引发心流中断与“假离线” | 待回填 |
| `kiana-desktop-core::PM-10` | Should-Have | 缺乏一键脱敏诊断包、关窗后台保活策略与零心智 Mesh 配置预设，核心模块碎片化增加了集成与排障门槛 | 待回填 |
| `kiana-desktop-core::PM-11` | Nice-to-Have | 补齐任务栏/托盘角标状态投影与深链反向生成器（PreselectTarget::to_uri），打通多任务异步托管回流闭环 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-desktop-core::DC-01` | P0 | update_policy 缺失真实密码学验签实现且完全未接线，清单缺少平台/密钥绑定，单文件原地覆盖在 Windows 生产路径不可用 | 待回填 |
| `kiana-desktop-core::DC-02` | P0 | HostLink 存在两处传输层自毁 Bug：单请求取消可击穿整条管道，64 条事件满队列直接 SIGKILL 宿主进程 | 待回填 |
| `kiana-desktop-core::DC-03` | P1 | 单会话 1:1 stdio Sidecar 架构不支持多工作区/多会话/多窗口复用，且重连退避永不重置导致长运行后永久失活 | 待回填 |
| `kiana-desktop-core::DC-04` | P1 | 离线/重连状态对账存在状态机损坏 Bug 与前后端“脑裂”，缺失增量游标、心跳看门狗与在途写操作对账 | 待回填 |
| `kiana-desktop-core::DC-05` | P1 | 深链与跨进程 IPC 安全边界薄弱：深链模块仅 9 行且未接线、缺少单实例投递状态机，Sidecar 令牌依赖环境继承且缺少双向证明与二进制验签 | 待回填 |
| `kiana-desktop-core::DC-06` | P1 | Windows/macOS Sidecar 生命周期、打包与签名链路多处断裂（含 Windows JobObject 竞态、Host 非 Unix 不可用及打包/签名空白） | 待回填 |
| `kiana-desktop-core::DC-07` | P1 | 超半数核心模块（>1,400 LOC）为未接线孤岛代码，且 mesh_bridge 审批队列无上限/不可观测、凭证未清零、路径校验跨平台失效 | 待回填 |
| `kiana-desktop-core::DC-08` | P2 | DesktopStateV1 持久化缺少文件锁、损坏自愈与多屏边界校验，且 HostLink 拒绝服务端主动请求（不支持双向交互协议） | 待回填 |
| `kiana-desktop-core::DC-09` | P2 | Sidecar 与传输层故障诊断信息被过度折叠，缺少结构化错误根因、进程退出码/信号与脱敏覆盖补全 | 待回填 |

<a id="kiana-theme"></a>
### kiana-theme

- 原PM报告：[kiana-theme](../../reports/crate-pm-audit/kiana-theme.md)；原工程报告：[kiana-theme](../../reports/crate-gap-audit/kiana-theme.md)。
- Phase III历史结果候选：[W16-S7](slices/W16-S7_result.md)。
- Phase IV目标候选：`W21-S2`、`W22-S9`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-theme::THEME-01` | Must-Have | 语法高亮「名义支持、实际裸奔」：YAML / TOML / SQL / Markdown / CSS / Dockerfile 退化为无色纯文本，TSX 缺标签高亮 | 待回填 |
| `kiana-theme::THEME-02` | Must-Have | 完全无视 NO_COLOR 且缺失 16 色 / 无色终端体面降级，导致全界面色彩割裂与 tmux 吞背景色 | 待回填 |
| `kiana-theme::THEME-03` | Must-Have | 内置主题极度贫乏（仅 3 套），且缺失红绿色盲友好（Daltonized）与高对比度无障碍主题 | 待回填 |
| `kiana-theme::THEME-04` | Must-Have | 内置 light 主题多处核心面板与思考文本未达 WCAG AA 4.5:1，搜索命中文本反而比正文更淡 | 待回填 |
| `kiana-theme::THEME-05` | Quick-Win | 自定义主题校验与颜色报错满屏 TypeBox/V8 机器黑话，既不说人话、也不指出哪个 token 写错了 | 待回填 |
| `kiana-theme::THEME-06` | Quick-Win | 浅色自定义部分主题错误继承 dark 暗色基座导致整屏毁容，且缺本地 Schema 导出与目录异常容错 | 待回填 |
| `kiana-theme::THEME-07` | Quick-Win | 实时预览切换主题后设置面板光标 → 残留旧色，/theme 丢掉 (current) 标记、排序割裂且无快捷键提示 | 待回填 |
| `kiana-theme::THEME-08` | Should-Have | /theme 选择器无实时搜索过滤、不支持 light/dark 自动配对，预览样张过窄看不到语法高亮与关键 UI 态 | 待回填 |
| `kiana-theme::THEME-09` | Should-Have | 自定义主题热重载两大“隐形失效”陷阱：--theme / 异名文件不监听、保存写错静默吞错无反馈 | 待回填 |
| `kiana-theme::THEME-10` | Should-Have | 颜色格式支持过窄（拒绝 rgb()/hsl()/ansi:），且 export 段单字段写错导致整段导出静默清空 | 待回填 |
| `kiana-theme::THEME-11` | Nice-to-Have | 缺少 /theme fork 一键固化 system 主题与基于 OKLab 引擎的交互式轻量微调体验 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-theme::THEME-001` | P0 | 主题名路径穿越与任意 JSON 键名/片段泄露（load_theme_json / set_theme 未校验路径逃逸） | 待回填 |
| `kiana-theme::THEME-002` | P0 | 启动期 100ms OSC 颜色查询必然超时空转，且 InteractiveThemeController::pump() 生产零调用致 DEC 2031 明暗切换与延迟重绘失效 | 待回填 |
| `kiana-theme::THEME-003` | P1 | 语法高亮耦合老旧 highlight.js 10.7.3 残缺移植：167 种语言退化为无色纯文本、伪缓存每 token 加全局锁且缺流式与护栏 | 待回填 |
| `kiana-theme::THEME-004` | P1 | 进程级分散全局 RwLock 单例迫使三处下游复制 unsafe HISTORY 内存泄漏，并引发双锁撕裂与单回调覆盖 | 待回填 |
| `kiana-theme::THEME-005` | P1 | 缺失 NO_COLOR/16 色降级与色盲/高对比度无障碍体系，且 system 主题求解器存在选区隐身、松弛绕过 WCAG 校验与 NaN panic | 待回填 |
| `kiana-theme::THEME-006` | P2 | 主题热重载后台线程丢失主线程 thread_local 颜色模式覆盖，且忽略 source_path 导致项目/异名主题热重载失效 | 待回填 |
| `kiana-theme::THEME-007` | P2 | 局部浅色自定义主题强制继承 DARK_PALETTE 且前置回填破坏校验语义，叠加两处渲染一致性细节缺陷 | 待回填 |
| `kiana-theme::THEME-008` | P2 | 硬编码 Linux raw_os_error() 导致 macOS/Windows 错误码错配，且主题目录不可读直接 panic 崩溃 | 待回填 |
| `kiana-theme::THEME-009` | P3 | ADR-015/016 后遗留 ~2,000 行 JS/TypeBox 缺陷仿真债、热路径哈希克隆及 3 个死依赖（含把 crate 拖至 L7 的 kiana-config） | 待回填 |

<a id="kiana-ext-api"></a>
### kiana-ext-api

- 原PM报告：[kiana-ext-api](../../reports/crate-pm-audit/kiana-ext-api.md)；原工程报告：[kiana-ext-api](../../reports/crate-gap-audit/kiana-ext-api.md)。
- Phase III历史结果候选：[W16-S8](slices/W16-S8_result.md)。
- Phase IV目标候选：`W21-S3`、`W23-S6`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-ext-api::GAP-01` | Must-Have | TS 扩展作者“盲写”困境：缺失官方 .d.ts 类型声明包、品牌化导入路径与扩展编写文档 | 待回填 |
| `kiana-ext-api::GAP-02` | Must-Have | 缺失 Work 生命周期事件与只读视图，扩展无法对接 Kiana 核心产品原语 Work | 待回填 |
| `kiana-ext-api::GAP-03` | Must-Have | 缺少开箱即用的 KV 状态存储 API，存简单状态被迫用 appendEntry 手写事件溯源 | 待回填 |
| `kiana-ext-api::GAP-04` | Must-Have | 高阶交互 UI 契约内外断层，且基础对话框缺密码掩码、富选项描述与取消态区分 | 待回填 |
| `kiana-ext-api::GAP-05` | Quick-Win | 默认审批卡忽略 dangerous: true 标志（高危命令默认仍聚焦 Allow once）且单作用域多弹一次窗 | 待回填 |
| `kiana-ext-api::GAP-06` | Quick-Win | 契约解析与 UI 拒绝报错文案生硬无纠偏提示，且把超时混报为“用户拒绝” | 待回填 |
| `kiana-ext-api::GAP-07` | Quick-Win | timeout 字段同名异单位（ms vs s）极易踩坑，且 20 字段 ToolDefinition 缺少最小构造器/Builder | 待回填 |
| `kiana-ext-api::GAP-08` | Should-Have | 189 个扁平根导出混入宿主内部装配类型、API/Ctx 职责割裂，Rust 侧 !Send 传染迫使手写百行通道桥 | 待回填 |
| `kiana-ext-api::GAP-09` | Should-Have | 未知事件静默吞错、Rust 侧注册失败全员 panic、缺少生命周期清理回调与托管定时器 | 待回填 |
| `kiana-ext-api::GAP-10` | Should-Have | 工具自定义渲染强绑定底层 TUI 组件树，缺少 spinner_frame 与跨端（Desktop/Web/RPC）声明式卡片视图 | 待回填 |
| `kiana-ext-api::GAP-11` | Nice-to-Have | 缺少 ExtensionManifest 能力画像契约、官方测试替身（testing feature）与一键校验工具 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-ext-api::EXTAPI-001` | P0 | 全有或全无信任模型：缺少能力声明/权限边界，且 `ExtensionApi::exec` 与高危钩子绕过权限与沙箱层 | 待回填 |
| `kiana-ext-api::EXTAPI-002` | P0 | `ExtensionUiContext` 默认方法陷阱与 `permission_card` 契约缺陷：导致 TUI 包装层静默吞掉 `ask_user`/`plan_approval`/`permission_card`，且危险审批默认聚焦“允许”且不可取消 | 待回填 |
| `kiana-ext-api::EXTAPI-003` | P1 | Panic-as-Control-Flow：核心 Trait 缺失 `Result` 错误通道，陈旧句柄与注册错误直接触发进程级 Panic | 待回填 |
| `kiana-ext-api::EXTAPI-004` | P1 | Rust 原生扩展与 JS 扩展事件可变性割裂：`BeforeProviderHeaders`、`ToolCall` 改参与 `BeforeAgentStart` 选项修改对 Rust 扩展完全失效 | 待回填 |
| `kiana-ext-api::EXTAPI-005` | P1 | Work-Centric 一等公民钩子全面缺失，导致扩展与钩子体系碎裂为三套孤岛（ADR-015 架构代差） | 待回填 |
| `kiana-ext-api::EXTAPI-006` | P1 | 契约签名缺陷在下游催生系统性内存泄漏、`unsafe` 裸指针与全局指针侧表（`theme()`、`get_theme()`、`!Send ExtensionApi` 与 `ExtensionRuntime` 假快照） | 待回填 |
| `kiana-ext-api::EXTAPI-007` | P1 | 类型擦除与弱类型事件分派安全及性能隐患：`Box<dyn Any>` 静默丢值、无编译期事件/结果配对、`Mutex<JsonValue>` 死锁与三遍反序列化开销 | 待回填 |
| `kiana-ext-api::EXTAPI-008` | P2 | 缺乏版本控制、Semver 稳定性契约与前向兼容设计（零 `#[non_exhaustive]`、定长数组 `ALL` 与缺失扩展 Manifest） | 待回填 |
| `kiana-ext-api::EXTAPI-009` | P2 | 契约 crate 依赖膨胀与无头/TUI 强耦合：存在死依赖、测试依赖泄漏及同文件 `timeout` 单位歧义 | 待回填 |

<a id="kiana-ui-kit"></a>
### kiana-ui-kit

- 原PM报告：[kiana-ui-kit](../../reports/crate-pm-audit/kiana-ui-kit.md)；原工程报告：[kiana-ui-kit](../../reports/crate-gap-audit/kiana-ui-kit.md)。
- Phase III历史结果候选：[W16-S9](slices/W16-S9_result.md)。
- Phase IV目标候选：`W21-S4`、`W22-S9`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-ui-kit::GAP-01` | Must-Have | Diff 审阅体验割裂且默认配置退化：edit 工具未接入新版能力，默认关语法与词级高亮，纯前景加反显可读性落后竞品 | 待回填 |
| `kiana-ui-kit::GAP-02` | Must-Have | 缺少宽屏 Side-by-Side 视图、可用大改动分页与二进制文件路径上下文（且按 ANSI 字节分页失真） | 待回填 |
| `kiana-ui-kit::GAP-03` | Must-Have | OAuth 认证链接无视终端 OSC 8 能力硬输出超链接，SSH/无头降级与复制状态回落缺失 | 待回填 |
| `kiana-ui-kit::GAP-04` | Quick-Win | 快捷键未绑定时输出残缺孤立文案（"• to copy"），且全站快捷键提示条视觉层级与分隔符碎片化 | 待回填 |
| `kiana-ui-kit::GAP-05` | Quick-Win | 新版 Diff 词级高亮把连续中文整句视为单个词导致全行反显（CJK 倒退），且逐行高亮断多行语法、Tab 写死 3 空格 | 待回填 |
| `kiana-ui-kit::GAP-06` | Quick-Win | 倒计时缺乏边界防御（可显示 0s/-1s/-0s）、缺分秒格式化与用户交互暂停能力 | 待回填 |
| `kiana-ui-kit::GAP-07` | Quick-Win | VisualLinePreview 保留 JS slice(-0) 矛盾逻辑且窄屏吞快捷键；DynamicBorder 极窄溢出、Logo 忽视 NO_COLOR | 待回填 |
| `kiana-ui-kit::GAP-08` | Should-Have | BorderedLoader 长等待缺乏安心感：不可改阶段文案、缺耗时显示、取消无即时反馈且连按 Esc 重复触发 on_abort | 待回填 |
| `kiana-ui-kit::GAP-09` | Should-Have | 小组件硬编码英文阻断中文 i18n 一体化，且主题未初始化时 6 处旧路径直接 panic 而非体面降级 | 待回填 |
| `kiana-ui-kit::GAP-10` | Nice-to-Have | Diff 缺少纯净复制防前缀污染、文件路径一键跳转（file_path 假接入）与语义化 Hunk 省略提示 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-ui-kit::UIKIT-001` | P0 | AuthUrlComponent 与 render_diff 缺失终端控制序列及 OSC 8 消毒，存在终端逃逸注入漏洞 | 待回填 |
| `kiana-ui-kit::UIKIT-002` | P0 | render_diff 词级 Myers 算法无规模熔断导致单线程 UI 冻结/OOM，且 crate 内存在两套割裂词级引擎 | 待回填 |
| `kiana-ui-kit::UIKIT-003` | P1 | 全局 THEME 未初始化即 panic 契约遍布全 crate，破坏显式主题注入、热切换与 NO_COLOR 一致性 | 待回填 |
| `kiana-ui-kit::UIKIT-004` | P1 | 大型多文件 Diff 存在逐行语法高亮状态断裂与锁克隆放大、多文件二进制/路径解析失真及 O(K·N) 未接线伪分页 | 待回填 |
| `kiana-ui-kit::UIKIT-005` | P1 | 默认路径错误绕过 Unified Diff 解析导致标准 patch 全灰失色（已影响 /theme 预览），且 context 裁剪与词级配对存在多处逻辑缺陷 | 待回填 |
| `kiana-ui-kit::UIKIT-006` | P1 | Diff 渲染器缺失 Side-by-Side 分栏模式、宽度感知 Gutter 折行与行背景分层，交互与可读性落后标杆代差 | 待回填 |
| `kiana-ui-kit::UIKIT-007` | P1 | 共用组件覆盖面严重偏窄（缺通用 Table、ProgressBar、Collapsible Tree、Toast、Tabs/Badge），上层被迫重复造轮子或业务强耦合 | 待回填 |
| `kiana-ui-kit::UIKIT-008` | P2 | VisualLinePreview 全量换行与 JS slice(-0) 怪癖并存，CountdownTimer 存在 f64::NAN 永久定时器泄漏 | 待回填 |
| `kiana-ui-kit::UIKIT-009` | P2 | 终端能力探测与跨平台降级粗糙：AuthUrlComponent 忽视 hyperlinks 能力开关、kiana_logo 缺亮色/ASCII/无色降级 | 待回填 |
| `kiana-ui-kit::UIKIT-010` | P3 | 依赖卫生与 ADR-016 后历史包袱清理（serde 误入生产依赖、RenderDiffOptions 空壳、DynamicBorder 零宽溢出） | 待回填 |

<a id="kiana-export"></a>
### kiana-export

- 原PM报告：[kiana-export](../../reports/crate-pm-audit/kiana-export.md)；原工程报告：[kiana-export](../../reports/crate-gap-audit/kiana-export.md)。
- Phase III历史结果候选：[W17-S1](slices/W17-S1_result.md)。
- Phase IV目标候选：`W21-S5`、`W23-S7`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-export::EXP-01` | Must-Have | 导出格式与协作形态单一：缺 Markdown、纯净对话版与剪贴板直出 | 待回填 |
| `kiana-export::EXP-02` | Must-Have | 导出零脱敏且强制打包全部分支、System Prompt 与隐藏消息：分享即高危泄密陷阱 | 待回填 |
| `kiana-export::EXP-03` | Must-Have | Kiana 核心能力（Work / Subagent / Usage 账单 / 常用工具）在导出视图中缺失、失真或变哑 | 待回填 |
| `kiana-export::EXP-04` | Quick-Win | 网页标题与默认文件名永远是死板 UUID，无视用户 /name 会话名 | 待回填 |
| `kiana-export::EXP-05` | Quick-Win | 查看器高频微交互缺失与坏损：代码无复制、思考默认铺满不可单点、Esc 错乱、图片弹窗是空壳 | 待回填 |
| `kiana-export::EXP-06` | Quick-Win | 导出失败照搬 Node.js/V8 底层报错，且不自动建父目录、无端拒绝内存会话导出 HTML | 待回填 |
| `kiana-export::EXP-07` | Quick-Win | 导出后“断头体验”：仅回显相对路径、静默覆盖旧文件且搜索空态无反馈 | 待回填 |
| `kiana-export::EXP-08` | Should-Have | 导出页停留在“终端等宽皮肤”：无明暗切换、移动端遮挡失灵、打印 PDF 破损 | 待回填 |
| `kiana-export::EXP-09` | Should-Have | 导出页搜索存在大面积盲区：搜不到工具参数与思考内容，且 Ctrl+F 搜不到折叠输出 | 待回填 |
| `kiana-export::EXP-10` | Nice-to-Have | 缺少面向复盘决策者的“会话执行总览卡片”与超大文件流式导出优化 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-export::EXP-001` | P0 | 主题导出色 `<style>` 逃逸存储型 XSS 及缺失 DOM 净化/CSP/Referrer 隔离 | 待回填 |
| `kiana-export::EXP-002` | P0 | `js_replace_first` 强行复刻 JS `GetSubstitution`，持续破坏导出脚本与 `highlight.min.js` 语法规则 | 待回填 |
| `kiana-export::EXP-003` | P1 | 导出与分享链路完全缺失密钥脱敏与敏感元数据裁剪能力 | 待回填 |
| `kiana-export::EXP-004` | P1 | Kiana Native（Work/Run/Subagent）可视化全面缺失，子会话未打包且费用统计失真 | 待回填 |
| `kiana-export::EXP-005` | P1 | 导出格式单一锁定（缺 Markdown/剪贴板/Bundle）且离线 `export_from_file` 退化并改写源文件 | 待回填 |
| `kiana-export::EXP-006` | P1 | 超大会话 Rust 端内存多倍放大，浏览端存在 O(T×N) 扫描、折叠态双份高亮与无虚拟化假死 | 待回填 |
| `kiana-export::EXP-007` | P2 | 助手交错内容块顺序错乱、图片丢弃，以及后 ADR-015/016 遗留的 V8 崩溃/原型污染仿真 | 待回填 |
| `kiana-export::EXP-008` | P2 | 全局 `panic::set_hook` 篡改与静默吞错、无条件磁盘探测、非 Linux errno 缺口及死依赖 | 待回填 |
| `kiana-export::EXP-009` | P3 | 导出查看器缺乏明暗主题切换、代码一键复制、有效打印样式及现代 ANSI（OSC-8/删除线）支持 | 待回填 |

<a id="kiana-tools"></a>
### kiana-tools

- 原PM报告：[kiana-tools](../../reports/crate-pm-audit/kiana-tools.md)；原工程报告：[kiana-tools](../../reports/crate-gap-audit/kiana-tools.md)。
- Phase III历史结果候选：[W17-S2](slices/W17-S2_result.md)。
- Phase IV目标候选：`W21-S6`、`W22-S10`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-tools::PM-01` | Must-Have | bash 缺失后台进程管理与交互式 PTY 能力，起服务联调与交互式 CLI 全线卡死 | 待回填 |
| `kiana-tools::PM-02` | Must-Have | read 256KB 整文件硬上限引发大文件/日志/edit 连锁死锁，且 ReadTextSettings 未接线导致默认无行号、配置静默失效 | 待回填 |
| `kiana-tools::PM-03` | Must-Have | lsp 默认关闭并硬短路底层自动发现，且缺编辑后自动诊断闭环与符号重命名 | 待回填 |
| `kiana-tools::PM-04` | Quick-Win | edit 报错含“幽灵功能”误导模型产生幻觉调用，read 开行号后丢失续读脚注 | 待回填 |
| `kiana-tools::PM-05` | Quick-Win | Jupyter Notebook 含图表的单元格输出几乎必被 10,000 字符上限“误杀” | 待回填 |
| `kiana-tools::PM-06` | Quick-Win | lsp/notebook_edit/apply_patch/edit 终端渲染卡片体验断层：无法展开、无配色、长 Diff 刷屏 | 待回填 |
| `kiana-tools::PM-07` | Quick-Win | 路径与常见失败报错偏“Node 底层堆栈味”，缺相似文件名纠错与跨平台指引 | 待回填 |
| `kiana-tools::PM-08` | Should-Have | bash 存在“双重截断/双路径冲突”，破坏完整日志回看体验且缺命令意图摘要 | 待回填 |
| `kiana-tools::PM-09` | Should-Have | grep 缺多输出模式/跨行搜索/分页，且 grep/find 开启 --hidden 未排除 .git 等 VCS 目录 | 待回填 |
| `kiana-tools::PM-10` | Should-Have | PDF 阅读仅直出未压缩 150 DPI PNG，无视非视觉模型且缺乏文本降级 | 待回填 |
| `kiana-tools::PM-11` | Nice-to-Have | 缺少文件级“一键撤销（undo_edit）”与轻量级写前快照机制 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-tools::TOOLS-001` | P0 | 父会话与子代理共享 ReadStateRegistry 与 tool_id，导致子代理被 FILE_UNCHANGED_STUB 致盲及并发写入静默覆盖 | 待回填 |
| `kiana-tools::TOOLS-002` | P0 | multi_edit 模糊匹配会静默删除同行前缀并反转缩进，且 edit/write/apply_patch 非原子就地截断写盘 | 待回填 |
| `kiana-tools::TOOLS-003` | P0 | ShellSnapshot 在 SandboxManager 外无沙箱执行宿主机登录 Shell/.bashrc，且 bash 子进程在 Future Drop 时泄漏进程组 | 待回填 |
| `kiana-tools::TOOLS-004` | P1 | read 工具按整文件 256 KiB 硬拒绝阻断分页读与大文件编辑，且 tools.read 配置未接线导致默认无行号 | 待回填 |
| `kiana-tools::TOOLS-005` | P1 | 缺少持久交互式 PTY 与后台 Shell 任务管理能力，长耗时与交互式命令只能阻塞至超时强杀 | 待回填 |
| `kiana-tools::TOOLS-006` | P1 | 编辑与补丁能力代差明显：apply_patch 缺 Freeform 语法/覆盖检查/Diff 确认/TUI 渲染，且流式预览与 edit 预览引擎脱节 | 待回填 |
| `kiana-tools::TOOLS-007` | P1 | PDF 与 Notebook 多模态读取缺少图像缩放与载荷预算、绕过非视觉检查，且多页 PDF 的 structured_content 静默丢页 | 待回填 |
| `kiana-tools::TOOLS-008` | P1 | grep/find 强依赖外部 rg/fd 无进程内回退、吞掉正则错误 stderr，且 find 默认串行执行万次 stat | 待回填 |
| `kiana-tools::TOOLS-009` | P2 | lsp 忽略 ctx.cwd() 且缺 path_filter；mutation 队列漏解新文件父链接；notebook_edit 阻塞 LocalSet 且含生产 abort 钩子 | 待回填 |
| `kiana-tools::TOOLS-010` | P3 | 遗留 TS/JS 怪异语义、双编辑引擎并存及 changedLineCount/flush 细节缺陷 | 待回填 |

<a id="kiana-extensions"></a>
### kiana-extensions

- 原PM报告：[kiana-extensions](../../reports/crate-pm-audit/kiana-extensions.md)；原工程报告：[kiana-extensions](../../reports/crate-gap-audit/kiana-extensions.md)。
- Phase III历史结果候选：[W17-S3](slices/W17-S3_result.md)。
- Phase IV目标候选：`W21-S7`、`W23-S8`、`W27-S3`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-extensions::GAP-01` | Must-Have | TypeScript 报错行号未还原、堆栈泄露 `?v=` 缓存键，且命令/工具/快捷键直接丢弃调用栈 | 待回填 |
| `kiana-extensions::GAP-02` | Must-Have | `/reload` 未接入 `ExtensionHost::reload()`，多文件扩展子模块永不热更新且失败无回滚 | 待回填 |
| `kiana-extensions::GAP-03` | Must-Have | 第三方扩展无权限边界可见性，且交互会话内缺失 `/extensions` 管理面板 | 待回填 |
| `kiana-extensions::GAP-04` | Must-Have | 扩展卡死、异步悬空或后台抛错时缺少主界面保护、崩溃归因与一键禁用指引（甚至静默吞错或永久假死） | 待回填 |
| `kiana-extensions::GAP-05` | Quick-Win | 加载失败报错泄露编译机 `CARGO_MANIFEST_DIR` 路径，且折叠掩盖真实读文件/模块解析原因 | 待回填 |
| `kiana-extensions::GAP-06` | Quick-Win | 注册校验割裂（错传回调埋下 Rust `panic!`）且扩展发现静默吞掉 `package.json` 与 `.tsx/.mjs` 告警 | 待回填 |
| `kiana-extensions::GAP-07` | Quick-Win | 同名命令静默改名 `:1/:2` 且受无序 `readdir` 影响，用户零感知且无法分辨归属 | 待回填 |
| `kiana-extensions::GAP-08` | Should-Have | `console.log` 在 TUI 模式下裸写 `stderr` 破坏画面，缺少扩展专属日志缓冲与查看入口 | 待回填 |
| `kiana-extensions::GAP-09` | Should-Have | 扩展作者冷启动断层：无 `.d.ts` 类型补全、无 `init/check` 命令，且 `tsconfig.json` `paths` 在生产态静默失效 | 待回填 |
| `kiana-extensions::GAP-10` | Should-Have | 空闲态后台定时器/文件监听不驱动，且 `SettingsList` 异步子菜单静默退化为空白 | 待回填 |
| `kiana-extensions::GAP-11` | Nice-to-Have | 暴露已有扩展耗时埋点做慢扩展警示，并补齐 `--watch` 保存自动热重载开发体验 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-extensions::EXT-01` | P0 | JS 扩展完全无沙箱与能力隔离：未受限 fs/child_process/fetch/net/env/chdir + 单一可变共享全局域 | 待回填 |
| `kiana-extensions::EXT-02` | P0 | 生产主循环未接线引擎泵与代际重载：后台 Timer/Watch/Net 饥饿、错误静默累积、`ExtensionHost::reload` 成死代码 | 待回填 |
| `kiana-extensions::EXT-03` | P0 | 100ms 墙钟同步看门狗误杀合法模块加载、async await 续体与同步 I/O 调用 | 待回填 |
| `kiana-extensions::EXT-04` | P0 | Drop 析构 abort 脆弱性与跨代际宿主任务泄漏：`RETAINED_CALLBACKS` 裸 `Persistent` 越界与 `watch`/`net`/`child` 锚死旧 Runtime | 待回填 |
| `kiana-extensions::EXT-05` | P1 | 插件供应链验证与治理体系缺失：无签名/哈希验真、无能力 Manifest、无策略阻断与版本化隔离缓存 | 待回填 |
| `kiana-extensions::EXT-06` | P1 | `rquickjs` `!Send` LocalSet 瓶颈外溢（`kiana-host` 被迫禁扩展、阻塞 `fs.promises`）且缺少生产级 WASM/进程外插件后端 | 待回填 |
| `kiana-extensions::EXT-07` | P1 | `node:*` 垫片生态存在大面积硬断层（无 `https`/`tls`/HMAC/流式 `zlib`/fd `fs`/UDS）与静默语义退化 | 待回填 |
| `kiana-extensions::EXT-08` | P2 | 非 Linux 平台宿主原语退化与 Bug：Windows `process.kill(pid, 0)` 误杀进程、macOS/Windows `os.*mem`/`cpuModel` 恒为假值 | 待回填 |
| `kiana-extensions::EXT-09` | P2 | 启动期全量串行急加载且高频流式事件走多轮全量 JSON 往返序列化 | 待回填 |
| `kiana-extensions::EXT-10` | P3 | 扩展发现静默吞错、`console` 日志级别丢失且缺少静态校验与按扩展维度的运行期可观测性 | 待回填 |

<a id="kiana-builtin-extensions"></a>
### kiana-builtin-extensions

- 原PM报告：[kiana-builtin-extensions](../../reports/crate-pm-audit/kiana-builtin-extensions.md)；原工程报告：[kiana-builtin-extensions](../../reports/crate-gap-audit/kiana-builtin-extensions.md)。
- Phase III历史结果候选：[W17-S4](slices/W17-S4_result.md)。
- Phase IV目标候选：`W21-S8`、`W23-S9`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-builtin-extensions::PM-01` | Must-Have | 本地模型生态孤岛：仅绑定 llama.cpp 路由模式，Ollama / LM Studio / vLLM 与单模型 llama-server 开箱即挂 | 待回填 |
| `kiana-builtin-extensions::PM-02` | Must-Have | /mcp 管理面板能力残缺且展示失真：工具列表点不开/关不掉、过滤规则与计数脱节、拒绝后陷入死胡同 | 待回填 |
| `kiana-builtin-extensions::PM-03` | Must-Have | 项目级 MCP 审批弹窗「盲签」风险：隐藏即将执行的命令、参数与远程 URL | 待回填 |
| `kiana-builtin-extensions::PM-04` | Must-Have | tool_search 中文/CJK 查询与描述完全失效，且缺少精确直选、连接中提示与 TUI 渲染 | 待回填 |
| `kiana-builtin-extensions::PM-05` | Quick-Win | kiana mcp 的 -l/--local 废弃警告与 remove 提示自相矛盾，且空态未引导 kiana mcp add | 待回填 |
| `kiana-builtin-extensions::PM-06` | Quick-Win | codemode 报错折叠视图吞掉真正的 Script error: 与「副作用未回滚」警告，且排队等待无提示 | 待回填 |
| `kiana-builtin-extensions::PM-07` | Quick-Win | /llama 忽略 HF_ENDPOINT 镜像源、进度条缺速度/ETA 且窄屏裁掉百分比、已有大小/量化元数据未展示 | 待回填 |
| `kiana-builtin-extensions::PM-08` | Should-Have | /llama 下载与加载后「断档」体验 + 零推荐引导：下完不问加载、加载完不切模型、搜索空态空白 | 待回填 |
| `kiana-builtin-extensions::PM-09` | Should-Have | MCP 生态迁移与快捷操作缺口：无 add-json / 桌面端导入、缺 CLI 过滤与 /mcp 热重载、Prompt 无参数补全 | 待回填 |
| `kiana-builtin-extensions::PM-10` | Nice-to-Have | codemode 与 MCP 暴露模式的「心智模型黑盒」：缺沙箱信任徽章、模型适配提醒与上下文开销对比 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-builtin-extensions::EXT-01` | P0 | Codemode 脚本可通过 // @options: 无限放大超时与输出预算，且缺少嵌套工具并发限制，构成进程级 DoS 与截断绕过 | 待回填 |
| `kiana-builtin-extensions::EXT-02` | P0 | MCP 工具元数据与输出缺少描述/Schema 长度封顶、自动延迟降级、图片预算控制与 Unicode 清洗，存在 Tool Explosion 与 Prompt Injection 风险 | 待回填 |
| `kiana-builtin-extensions::EXT-03` | P1 | 本地推理仅支持 llama.cpp Router 模式，缺失 Ollama / LM Studio / vLLM 与单模型端点支持，且存在刷新连坐与 SSE 无界缓冲缺陷 | 待回填 |
| `kiana-builtin-extensions::EXT-04` | P1 | tool_search 局限于纯 ASCII 扁平 BM25：多语言查询零命中，缺少直选/必选语法、字段加权、语义与使用历史排序及错误/并发保护 | 待回填 |
| `kiana-builtin-extensions::EXT-05` | P1 | Codemode 存在 thread_local 句柄永久泄漏、searchTools O(N²) 全量 Schema 克隆风暴、多线程静默失效与冷启动/无 yield-wait 瓶颈 | 待回填 |
| `kiana-builtin-extensions::EXT-06` | P1 | MCP 并发注册顺序非确定性与 BeforeAgentStart 动态改写系统提示段导致 Prompt KV-Cache 频繁失效 | 待回填 |
| `kiana-builtin-extensions::EXT-07` | P1 | 与 kiana-durable 存在大面积 Codemode 与 Tool-Search 代码重复，且已在安全上限与搜索语义上发生行为分叉 | 待回填 |
| `kiana-builtin-extensions::EXT-08` | P2 | MCP 缺少 Legacy SSE/WebSocket 与 Elicitation/资源订阅，且 runtime 存在 stdio_registry 泄漏、refresh_prompts 竞态与 OnceLock 沙箱局限 | 待回填 |
| `kiana-builtin-extensions::EXT-09` | P2 | 三处硬编码 Linux errno 表导致 macOS/Windows 错误码误判，且 Windows OAuth 刷新锁心跳只读句柄必败 | 待回填 |

<a id="kiana-resources"></a>
### kiana-resources

- 原PM报告：[kiana-resources](../../reports/crate-pm-audit/kiana-resources.md)；原工程报告：[kiana-resources](../../reports/crate-gap-audit/kiana-resources.md)。
- Phase III历史结果候选：[W17-S5](slices/W17-S5_result.md)。
- Phase IV目标候选：`W21-S9`、`W22-S11`、`W23-S10`、`W27-S3`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-resources::GAP-01` | Must-Have | Skill 命名参数替换“纸面承诺未实现”，且 /skill: 用户调用丢弃参数替换与引号解析 | 待回填 |
| `kiana-resources::GAP-02` | Must-Have | 项目指令（AGENTS.md/@import）缺乏可解释诊断视图、断链 @import 静默吞没且缺少路径条件规则 | 待回填 |
| `kiana-resources::GAP-03` | Must-Have | Skill 触发提示教模型用 read 绕过 skill 工具、漏传 argument-hint 且同名冲突粗暴丢弃 | 待回填 |
| `kiana-resources::GAP-04` | Quick-Win | 清除泄露给用户的 V8/Node/MCP 底层行话与过期命令文案，全量改为“说人话 + 下一步命令” | 待回填 |
| `kiana-resources::GAP-05` | Quick-Win | kiana remove 补齐跨 Scope（--local）与前缀纠错，kiana list 停止把配置错误伪装成“未安装包” | 待回填 |
| `kiana-resources::GAP-06` | Quick-Win | Skill Frontmatter 宽容未引号冒号、警示缺 description 文件并补齐修复示例与 init.md 细节清扫 | 待回填 |
| `kiana-resources::GAP-07` | Should-Have | 内置模板（/init、/review、/security-review）默认场景错位、双轨割裂且不支持统一覆写 | 待回填 |
| `kiana-resources::GAP-08` | Should-Have | 包管理（install/update）缺少能力清单与版本变更摘要、离线/锁定静默跳过且无超时取消保护 | 待回填 |
| `kiana-resources::GAP-09` | Should-Have | Bug 报告（/bug）原始会话与崩溃日志存在密钥/路径脱敏盲区，且上传前缺少载荷清单预览 | 待回填 |
| `kiana-resources::GAP-10` | Nice-to-Have | 上线首批高频 Bundled Skills（如 skillify），并支持指令文件变更热更新 Diff 推送 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-resources::RES-01` | P0 | 包管理器供应链安全多重缺口：npm/git 生命周期脚本未禁用、Git 参数注入、npm 路径穿越、Manifest 根逃逸与零完整性校验 | 待回填 |
| `kiana-resources::RES-02` | P0 | @import 跨边界凭据泄漏（开放 agent_dir 与 managed_file 父目录）、exclude 规则绕过、无上限文件读取 DoS 与不完整 XML 转义 | 待回填 |
| `kiana-resources::RES-03` | P0 | Skill 与 Package 目录递归扫描跟随符号链接但缺少 visited 环检测与深度上限，循环软链直接导致栈溢出崩溃 | 待回填 |
| `kiana-resources::RES-04` | P1 | Forked-Context 技能（context: fork / agent）与运行时覆写（model/effort/hooks）仅为未接线死元数据，且存在权限泄漏与工具描述误导 | 待回填 |
| `kiana-resources::RES-05` | P1 | SkillTool 参数替换违背自身契约：${name}/$name 未实现、存在二次替换 Bug、引号参数断裂且自由文本参数丢失 | 待回填 |
| `kiana-resources::RES-06` | P1 | System Prompt 缺少静态/动态 KV-Cache 边界与段级稳定性缓存，热段混排导致跨会话前缀无法复用与缓存击穿 | 待回填 |
| `kiana-resources::RES-07` | P1 | 缺少技能/指令热重载监听与插件市场体系，且技能同名碰撞采取破坏性丢弃策略、缺少 YAML 容错修复 | 待回填 |
| `kiana-resources::RES-08` | P2 | Reload 非原子状态撕裂、单线程 LocalSet 阻塞同步 I/O、重复磁盘读取、Windows errno 误映射与孤儿进程/吞错问题 | 待回填 |

<a id="kiana-session"></a>
### kiana-session

- 原PM报告：[kiana-session](../../reports/crate-pm-audit/kiana-session.md)；原工程报告：[kiana-session](../../reports/crate-gap-audit/kiana-session.md)。
- Phase III历史结果候选：[W18-S1](slices/W18-S1_result.md)。
- Phase IV目标候选：`W21-S10`、`W22-S12`、`W24-S3`、`W25-S6`、`W26-S5`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-session::PM-01` | Must-Have | Work/Run 概念强迫暴露且“建完就卡死”，49 个子命令中混入 10 个“未接入”空壳 | 待回填 |
| `kiana-session::PM-02` | Must-Have | Subagent 委派“三盲一卡”：强迫只读任务编造验收标准、静默拒权、零实时进度且 task_resume 吞结果 | 待回填 |
| `kiana-session::PM-03` | Must-Have | Plan Mode 审批闭环缺失“带意见退回”与“清空上下文执行”，且 10 分钟超时后永久死锁 | 待回填 |
| `kiana-session::PM-04` | Quick-Win | /plan 强要求参数含空格，中文无空格指令（/plan 重构登录模块）直接报 Usage 错误 | 待回填 |
| `kiana-session::PM-05` | Quick-Win | 人类可读面板裸露 13 位毫秒时间戳，且通知栏弹出 "dropped thinking blocks=0" 调试日志 | 待回填 |
| `kiana-session::PM-06` | Quick-Win | 高频命令缺“无参默认态”与“可复制开启指引”，且 /cost 亚美分费用误显为 $0.00 | 待回填 |
| `kiana-session::PM-07` | Should-Have | 交互模式开箱默认关闭后台任务，且工具 Schema 与运行态自相矛盾导致模型白白试错 | 待回填 |
| `kiana-session::PM-08` | Should-Have | 模型自动回退对 429/503 失效且未说明临时/永久作用域，Fast Mode 冷却静默降速 | 待回填 |
| `kiana-session::PM-09` | Should-Have | Git 集成套件（/commit /pr /review /worktree）“能跑但不顺手”：拒收意图、门控吞明细、Worktree 进不去 | 待回填 |
| `kiana-session::PM-10` | Should-Have | 崩溃重启后缺少面向用户的“恢复摘要卡片”，且自动重放未完成 Prompt 缺少用户确认 | 待回填 |
| `kiana-session::PM-11` | Nice-to-Have | 支持运行中的前台子代理一键转后台（Ctrl+B）与长耗时自动后台化，不打断主对话心流 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-session::KS-01` | P0 | BRIDGE_LOCAL 单线程桥接存在静默清空上下文、同步 park_timeout 死锁与跨运行时失效风险 | 待回填 |
| `kiana-session::KS-02` | P0 | 非 Unix（Windows）平台跨进程目录锁与存活探测失效且逻辑反转，导致并发账本损坏与活工作区误删 | 待回填 |
| `kiana-session::KS-03` | P1 | work_d0–work_d4 与 work_pm_v2（16.8K LOC / 42 文件）几乎未接入生产主路径，且引发 v2/v3 双账本割裂 | 待回填 |
| `kiana-session::KS-04` | P1 | 子代理运行循环缺少压缩与重试、硬编码 Headless 审批、与会话预算互斥且缺失技能正文加载与子进程回收 | 待回填 |
| `kiana-session::KS-05` | P1 | 多代理协作能力相对标杆存在显著代差：终态 Worker 不可续聊、无消息板/Team 协作且 task 工具遗漏隔离配置与路径回报 | 待回填 |
| `kiana-session::KS-06` | P1 | 子代理隔离工作区存在同步阻塞 LocalSet、CoW 后端永久磁盘泄漏、umount2 未检错及缺失 macOS APFS 支持 | 待回填 |
| `kiana-session::KS-07` | P1 | kiana-session 巨石化（174 文件 / 103K LOC）、Core 含 156 字段 / 101 把 Mutex 且存在反向依赖 kiana-tui | 待回填 |
| `kiana-session::KS-08` | P2 | 多处静默吞错掩盖真实故障：空闲态持久化失败被 start_run 清空、锁中毒静默恢复、工作区 Sweep 报告丢弃 | 待回填 |
| `kiana-session::KS-09` | P3 | BRIDGE_LOCAL 50ms 常驻空闲心跳与每 token 事件 dispatch_local 桥接分配开销 | 待回填 |

<a id="kiana-interactive"></a>
### kiana-interactive

- 原PM报告：[kiana-interactive](../../reports/crate-pm-audit/kiana-interactive.md)；原工程报告：[kiana-interactive](../../reports/crate-gap-audit/kiana-interactive.md)。
- Phase III历史结果候选：[W18-S2](slices/W18-S2_result.md)。
- Phase IV目标候选：`W21-S11`、`W22-S13`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-interactive::PM-01` | Must-Have | 危险操作审批卡视觉无确认键提示、非 CSI-u 终端死锁，且全审批流无法“拒绝并附带纠偏意见” | 待回填 |
| `kiana-interactive::PM-02` | Must-Have | 首次启动向导断层：无凭据时踢出重启、模型列表无搜索、不可回退且默认开启遥测 | 待回填 |
| `kiana-interactive::PM-03` | Must-Have | Workbench 工作台充斥内部工程术语与裸 JSON 报错，且全屏视图仅只读无法操作 | 待回填 |
| `kiana-interactive::PM-04` | Quick-Win | 首次按 Ctrl+C 静默无反馈且 500ms 双击窗口过短，用户反复按键误以为无法退出 | 待回填 |
| `kiana-interactive::PM-05` | Quick-Win | 输错斜杠命令或使用 /clear、/exit 习惯指令时未被拦截，直接发给 LLM 烧 Token | 待回填 |
| `kiana-interactive::PM-06` | Quick-Win | 发送失败的乐观消息永久滞留输入框上方，还显示无法触发的假“(重试)”标签 | 待回填 |
| `kiana-interactive::PM-07` | Quick-Win | /help 首页塞满 17 条 Workbench 键位与本地仓库死路径，缺核心快捷键且无法按 Enter 执行命令 | 待回填 |
| `kiana-interactive::PM-08` | Should-Have | 中英文 i18n 严重割裂：桌面通知反向写死中文，审批项与斜杠命令列表半中半英 | 待回填 |
| `kiana-interactive::PM-09` | Should-Have | 高频输入体验缺口：缺少 Ctrl+R 模糊历史搜索、跨会话草稿/历史持久化与内置 Vim 模式 | 待回填 |
| `kiana-interactive::PM-10` | Should-Have | /rewind 与 /undo 回退前无文件变更预览、列表显示原始毫秒时间戳且夹杂内部术语 | 待回填 |
| `kiana-interactive::PM-11` | Nice-to-Have | 流式阶段状态栏静态单一，历史折叠思考块永久显示“思考中……”且缺少实时 Token 反馈 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-interactive::KIA-INT-001` | P0 | 库内 `std::process::exit` 绕过 RAII 析构且 Panic Hook 在 `RefCell` 已借用时放弃终端恢复 | 待回填 |
| `kiana-interactive::KIA-INT-002` | P0 | `lifecycle.rs` 缺失 `#[cfg(unix)]` 导致 Windows 无法编译，且 `external_editor.rs` Windows 路径存在空格断裂与命令注入风险 | 待回填 |
| `kiana-interactive::KIA-INT-003` | P1 | 10ms 固定周期轮询主循环（100Hz 永久空转 + `ioctl` 系统调用）与 SIGCONT 25ms 忙等造成持续 CPU/电池损耗 | 待回填 |
| `kiana-interactive::KIA-INT-004` | P1 | `render_core` 帧写端/账本（1,631 LOC）与 `workbench` 审查/运维子树（6,545 LOC）合计 ~8.2K LOC 未接入生产，且待发队列半接线 | 待回填 |
| `kiana-interactive::KIA-INT-005` | P1 | 巨石式 95 字段 `InteractiveModeInner` 与 1,768 处 `RefCell` 借用脆弱性（依赖 191 处 `spawn_local` 规避重入） | 待回填 |
| `kiana-interactive::KIA-INT-006` | P1 | 编辑器完全缺失内置 Vim 模态编辑模式（对比 ClaudeCode 与 Codex 存在高频开发体验代差） | 待回填 |
| `kiana-interactive::KIA-INT-007` | P1 | 语音交互（Push-to-Talk STT / 实时语音 / TTS）完全空白，多模态附件仅限图片 | 待回填 |
| `kiana-interactive::KIA-INT-008` | P1 | Workbench 交互停留在无主题只读文本看板，核心原地操作与增量投影缺失 | 待回填 |
| `kiana-interactive::KIA-INT-009` | P2 | 信任决策落盘失败仍提示“已保存”及流式提交静默吞错导致安全误导与消息丢失 | 待回填 |
| `kiana-interactive::KIA-INT-010` | P2 | 缺少结构化 tracing 与事件循环卡顿观测、`global_theme` 永久内存泄漏及过期 `#![allow(dead_code)]` 掩盖技术债 | 待回填 |

<a id="kiana-rpc-print"></a>
### kiana-rpc-print

- 原PM报告：[kiana-rpc-print](../../reports/crate-pm-audit/kiana-rpc-print.md)；原工程报告：[kiana-rpc-print](../../reports/crate-gap-audit/kiana-rpc-print.md)。
- Phase III历史结果候选：[W18-S3](slices/W18-S3_result.md)。
- Phase IV目标候选：`W21-S12a`、`W24-S4`、`W26-S4`、`W26-S5`、`W27-S2`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-rpc-print::PM-01` | Must-Have | 4 套控制协议割裂并存且行业标准 ACP 零实现，第三方客户端与 IDE 开发者无从下手 | 待回填 |
| `kiana-rpc-print::PM-02` | Must-Have | `kiana --serve` 未接活控制面且配对/跨域体验割裂：60 秒短命 UUID 码无续期、两套凭据打架、本地 Web 前端直接 403 | 待回填 |
| `kiana-rpc-print::PM-03` | Must-Have | Mesh 远控（`kiana connect`）严重“半截子”：运行态全程静默黑盒、写/执行/E2EE 参数形同虚设、帮助文案自相矛盾 | 待回填 |
| `kiana-rpc-print::PM-04` | Must-Have | Print 模式长耗时任务对人类“彻底哑巴”、预算耗尽不报用量与修复参数、JSON 模式误把 `/help` 发给 LLM | 待回填 |
| `kiana-rpc-print::PM-05` | Quick-Win | 原生 Rust CLI 竟向用户输出伪造 `(node:PID)` 警告与 V8 `startsWith` / `Buffer.from` TypeError | 待回填 |
| `kiana-rpc-print::PM-06` | Quick-Win | V3 与 HTTP 控制面错误只吐冷冰冰 `E_*` 码、缺少可读 `message`，Origin 失败误报 Token 无效 | 待回填 |
| `kiana-rpc-print::PM-07` | Quick-Win | Daemon SSE/WS 细节打磨缺失：缺防反代缓冲头、无视 `Last-Event-ID`、50ms 轮询抖动与 `-o` 缺 POSIX 尾换行 | 待回填 |
| `kiana-rpc-print::PM-08` | Should-Have | 多客户端同会话附着“有锁无感知”：慢客户端静默拔线、事件 Gap 被吞、并发 Prompt 丢错误、操作缺来源提示 | 待回填 |
| `kiana-rpc-print::PM-09` | Should-Have | Rust SDK `RpcClient` 集成门槛高：强绑 `LocalSet`、写死 30s/60s 超时与 100ms 盲等、缺少扩展 UI 与审批响应接口 | 待回填 |
| `kiana-rpc-print::PM-10` | Nice-to-Have | `kiana --help` 缺少 `connect` 入口与无头/RPC/Daemon 复制即用范例，不可用斜杠命令无替代引导 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-rpc-print::RPC-PRINT-001` | P0 | HTTP /rpc session.prompt 取消令牌竞态静默丢弃任务，且生产 --serve 控制面完全未接线 | 待回填 |
| `kiana-rpc-print::RPC-PRINT-002` | P0 | WP21 v3 控制面事件流黑洞与半成品适配：协商 v3 后丢弃全部 AgentSessionEvent 且旧协议帧污染 stdout | 待回填 |
| `kiana-rpc-print::RPC-PRINT-003` | P0 | HTTP Daemon 认证、DNS Rebinding/CORS、TLS/UDS 与抗 DoS 加固严重缺失 | 待回填 |
| `kiana-rpc-print::RPC-PRINT-004` | P1 | EventFeed 与流式链路多重性能瓶颈：50ms 忙轮询、持锁同步 fsync、O(N²) 心跳风暴与 partial 全量序列化浪费 | 待回填 |
| `kiana-rpc-print::RPC-PRINT-005` | P1 | 单 Crate 承载六大异构子系统与双协议维护泥潭，引发 kiana-host 跨层倒灌与双事件引擎分裂 | 待回填 |
| `kiana-rpc-print::RPC-PRINT-006` | P1 | Headless 控制与权限交互缺口：未知控制请求静默挂起对端、中断不清排队轮次且 MCP 权限丢失上下文 | 待回填 |
| `kiana-rpc-print::RPC-PRINT-007` | P1 | Outbound Worker Mesh 客户端 E2EE/Step-Up 主路径断裂、墙钟敏感与 64 KiB 无分片截断 | 待回填 |
| `kiana-rpc-print::RPC-PRINT-008` | P2 | V3Dispatcher 状态表无界非持久化、64 MiB 栈线程无上限与 global_theme 内存泄漏 | 待回填 |
| `kiana-rpc-print::RPC-PRINT-009` | P2 | Windows 平台信号处理、优雅关停与 LastMessageWriter 安全防线缺失 | 待回填 |
| `kiana-rpc-print::RPC-PRINT-010` | P3 | 缺失结构化 Tracing/Metrics/就绪探针与协议 Schema/TS SDK 自动生成 | 待回填 |

<a id="kiana-coding-agent"></a>
### kiana-coding-agent

- 原PM报告：[kiana-coding-agent](../../reports/crate-pm-audit/kiana-coding-agent.md)；原工程报告：[kiana-coding-agent](../../reports/crate-gap-audit/kiana-coding-agent.md)。
- Phase III历史结果候选：[W18-S4](slices/W18-S4_result.md)。
- Phase IV目标候选：`W21-S12b`、`W22-S14`、`W24-S5`、`W25-S7`、`W26-S4`、`W27-S2`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-coding-agent::PM-01` | Must-Have | 冷启动与 --help 串行阻塞：交互首屏前同步等待 3 秒网络版本检查，连 kiana --help 都要跑迁移、加载扩展和 git status | 待回填 |
| `kiana-coding-agent::PM-02` | Must-Have | 零配置开箱体验断层：首次向导无 Key 时无法当场登录且默认勾选遥测；无头缺 Key 报错引导用户敲不存在的 /login | 待回填 |
| `kiana-coding-agent::PM-03` | Must-Have | web_fetch 传 prompt 反被“200 字符静默腰斩”与 web_search 零引导黑盒体验 | 待回填 |
| `kiana-coding-agent::PM-04` | Must-Have | Cron 定时任务“有强内核无产品入口”：默认 grace_minutes=0 叠加 30s 轮询致 96.7% 静默 Missed 且写 stderr 花屏 | 待回填 |
| `kiana-coding-agent::PM-05` | Quick-Win | 主流选项拒绝 --flag=value 且末尾缺值报 Unknown option：输入 kiana --model=gpt-4o 竟提示“未知选项 --model” | 待回填 |
| `kiana-coding-agent::PM-06` | Quick-Win | 管道 stdin 与 -p 提示词零分隔符粘连（git diff 末尾直接贴上指令）且 @image 强制关闭自动缩放 | 待回填 |
| `kiana-coding-agent::PM-07` | Quick-Win | CLI 文案中英混杂、kiana config --help 藏起 8 个正式配置子命令、doctor 报告 Summary 错位且误报环境变量鉴权 | 待回填 |
| `kiana-coding-agent::PM-08` | Should-Have | kiana --help 256 行扁平信息墙：70+ 未分组参数与 45 行环境变量直接冲爆终端可视区 | 待回填 |
| `kiana-coding-agent::PM-09` | Should-Have | IDE 联动“半程断链”：文案推荐装 Claude 插件却拒绝其 WebSocket 协议，多窗口只能盲连最新 lockfile | 待回填 |
| `kiana-coding-agent::PM-10` | Should-Have | 自更新 512MB 下载无进度且非独立安装不给升级命令；--ephemeral 静默关闭全部工具且退化为无流式裸 REPL | 待回填 |
| `kiana-coding-agent::PM-11` | Nice-to-Have | 补齐开发者效率拼图：缺失 Shell 自动补全、kiana stats 裸数字与 stdout 错漏 JSON、--serve 缺少即用接入提示 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-coding-agent::CA-01` | P0 | 无人值守 Cron 存在沙箱/权限断层、`context_from` 任意文件读取与共享会话污染 | 待回填 |
| `kiana-coding-agent::CA-02` | P0 | `--ephemeral` 临时会话模式存在 `/doctor` 绕过、本地上下文泄漏与凭据擦除缺口 | 待回填 |
| `kiana-coding-agent::CA-03` | P1 | CLI 参数解析割裂：28+ 核心选项不支持 `--flag=value`、全局标志劫持子命令且帮助文档漂移 | 待回填 |
| `kiana-coding-agent::CA-04` | P1 | IDE 集成存在异步 Diff 300s 死锁、WebSocket 拒连、WSL 失效与主流编辑器零覆盖 | 待回填 |
| `kiana-coding-agent::CA-05` | P1 | Web 抓取与搜索核心特性未接线（触发 200 字符截断），且缺乏 JS/反爬兜底与现代搜索引擎 | 待回填 |
| `kiana-coding-agent::CA-06` | P1 | 冷启动关键路径串联阻塞性网络 I/O、全量 Doctor 扫描与无条件 JS 引擎初始化 | 待回填 |
| `kiana-coding-agent::CA-07` | P1 | `kiana`/`kiana-rpc` 双体巨型二进制重复打包且默认链入双 JS 引擎（Wasmtime+rquickjs）与全量 ICU 数据 | 待回填 |
| `kiana-coding-agent::CA-08` | P2 | 自更新仅做同源 SHA256 比对缺少加密签名校验，且缺失 Windows ARM64 与代理集成 | 待回填 |
| `kiana-coding-agent::CA-09` | P2 | 设备码临时认证（`device-code`）授权成功后执行空闭包并立即擦除退出，未接入任何会话消费方 | 待回填 |

<a id="kiana-evals"></a>
### kiana-evals

- 原PM报告：[kiana-evals](../../reports/crate-pm-audit/kiana-evals.md)；原工程报告：[kiana-evals](../../reports/crate-gap-audit/kiana-evals.md)。
- Phase III历史结果候选：[W19-S1](slices/W19-S1_result.md)。
- Phase IV目标候选：`W21-S13b`、`W25-S8`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-evals::PM-01` | Must-Have | 原生任务套件锁死 Mock 模型与玩具工具集，无法用真实模型/Prompt/工具运行团队自定义业务套件 | 待回填 |
| `kiana-evals::PM-02` | Must-Have | 评测报告与失败归因是“黑盒”——缺逐题明细、失败分类与具体出错步骤轨迹 | 待回填 |
| `kiana-evals::PM-03` | Must-Have | 零帮助文档、双轨 CLI 割裂且无发现/体检命令，首次上手阻力极高 | 待回填 |
| `kiana-evals::PM-04` | Must-Have | 断点续跑、失败重跑与单用例回放调试严重“半截子”（名不副实） | 待回填 |
| `kiana-evals::PM-05` | Quick-Win | 强制手敲 --sandbox 的反直觉默认值 + 3 个静默失效的 CLI 参数陷阱 | 待回填 |
| `kiana-evals::PM-06` | Quick-Win | 报错文案充斥 Node/libuv 底层原文且缺少“下一步可复制操作”与产物路径提示 | 待回填 |
| `kiana-evals::PM-07` | Quick-Win | 原生套件运行全程“假死静默”，完成汇总缺耗时与缓存跳过反馈 | 待回填 |
| `kiana-evals::PM-08` | Should-Have | 全流程严格串行且缺瞬态 API 自动重试，大批量评测耗时数倍放大且抗抖动差 | 待回填 |
| `kiana-evals::PM-09` | Should-Have | 已有高阶统计与门禁原语深埋库内，缺少面向日常迭代的 diff 对比命令与 PR 报告 | 待回填 |
| `kiana-evals::PM-10` | Nice-to-Have | 缺少业务任务脚手架、零成本预校验、多语言默认约定与非补丁型行为用例支持 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-evals::EVAL-001` | P0 | native.rs 存在宿主文件工具符号链接沙箱逃逸与测试篡改漏洞，Docker 入口向模型暴露全量宿主 auth.json | 待回填 |
| `kiana-evals::EVAL-002` | P0 | 主入口锁死外部已退役 TS Monorepo，native 子命令硬编码 Mock 模型，无法评测真实 Kiana Rust 产物 | 待回填 |
| `kiana-evals::EVAL-003` | P1 | 五大子系统割裂，5,588 行（37.3%）评测与消融核心代码沦为未接线单测孤岛 | 待回填 |
| `kiana-evals::EVAL-004` | P1 | 评测广度严重代差：缺失代码/编辑基准、提示注入安全评测、多轮模拟与复合评分器 | 待回填 |
| `kiana-evals::EVAL-005` | P1 | 评分指标与统计严谨性存在多处缺陷（错误计 0 分、分母错配 Bug、缺置信区间与 Flaky 误判） | 待回填 |
| `kiana-evals::EVAL-006` | P1 | 轨迹留存、失败归因与离线重评分能力严重缺失，`--replay` 仅重算汇总 | 待回填 |
| `kiana-evals::EVAL-007` | P1 | 执行调度全串行阻塞、缺超时/取消与非原子写盘，harness 进程级降权阻断并发 | 待回填 |
| `kiana-evals::EVAL-008` | P2 | 缺乏 CI 回归门禁机制：CI 仅跑 Mock 单测、退出码忽略质量回退且无非确定性分级策略 | 待回填 |
| `kiana-evals::EVAL-009` | P2 | 历史 Node/V8 仿真代码大量重复与死依赖，存在 Windows/macOS 缺口及不可重定位路径 | 待回填 |

<a id="kiana-host"></a>
### kiana-host

- 原PM报告：[kiana-host](../../reports/crate-pm-audit/kiana-host.md)；原工程报告：[kiana-host](../../reports/crate-gap-audit/kiana-host.md)。
- Phase III历史结果候选：[W19-S2](slices/W19-S2_result.md)。
- Phase IV目标候选：`W21-S13a`、`W24-S6`、`W26-S4`；已有结果：本次未登记对应结果。

| PM需求键 | 优先级 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-host::HOST-PM-01` | Must-Have | 桌面端大脑被硬编码为“残血离线无扩展版”，MCP / CodeMode / 扩展 / 模型刷新全部静默失能 | 待回填 |
| `kiana-host::HOST-PM-02` | Must-Have | 已引入 ACP SDK 依赖却零暴露，错失 Zed / JetBrains / Neovim 编辑器生态 | 待回填 |
| `kiana-host::HOST-PM-03` | Must-Have | 单进程硬绑单一会话与单一目录，多项目多窗口并行直接撞锁且无法热切工作区 | 待回填 |
| `kiana-host::HOST-PM-04` | Must-Have | Windows 平台直接硬拒退出，桌面壳已做适配但宿主大脑无法运行 | 待回填 |
| `kiana-host::HOST-PM-05` | Should-Have | 会话锁冲突（`E_SESSION_BUSY`）信息黑盒，无占锁者身份且缺少只读旁观与恢复闭环 | 待回填 |
| `kiana-host::HOST-PM-06` | Should-Have | 模型静默回退与启动诊断吞进 stderr、背压断联不发错误帧且关停宽限期过短 | 待回填 |
| `kiana-host::HOST-PM-07` | Quick-Win | 缺省 `KIANA_HOST_TOKEN` 静默生成“猜不到的盲令牌”，且默认 `--cwd` 错落到会话目录 | 待回填 |
| `kiana-host::HOST-PM-08` | Quick-Win | `--help`/`--version` 误打到 stderr、CLI 报错哑巴化且不支持 `--flag=value` 语法 | 待回填 |
| `kiana-host::HOST-PM-09` | Quick-Win | 日志缺时间戳/级别/PID、`$HOME` 变 `[redacted]` 毁坏本地排障路径且静默丢日志 | 待回填 |
| `kiana-host::HOST-PM-10` | Nice-to-Have | 缺少 `--doctor` 宿主一键自检与编辑器接入配置生成能力 | 待回填 |

| 工程需求键 | 严重度 | 原标题 | 逐项证据 |
|---|---|---|---|
| `kiana-host::KIANA-HOST-001` | P0 | Windows 平台控制面宿主完全不可用，且 macOS 进程组回收退化为无升级 SIGTERM | 待回填 |
| `kiana-host::KIANA-HOST-002` | P0 | 强制 KIANA_OFFLINE=1 与 no_extensions=true 且遗漏凭据库/代理初始化，导致桌面模式核心能力全面瘫痪 | 待回填 |
| `kiana-host::KIANA-HOST-003` | P0 | 未接入项目信任（Project Trust）校验导致工作区默认 fail-open 信任，存在严重权限边界绕过 | 待回填 |
| `kiana-host::KIANA-HOST-004` | P1 | 单进程硬耦合单会话与单 stdio 连接：缺乏多会话/多传输复用，且会话切换导致 Writer Lease 泄漏 | 待回填 |
| `kiana-host::KIANA-HOST-005` | P1 | 双管道+重复解析+轮询抢夺 SIGTERM 的脆弱桥接架构引发信号竞态、shutdown 旁路、hello 超时误拒及背压即杀进程 | 待回填 |
| `kiana-host::KIANA-HOST-006` | P1 | 生产可观测性与崩溃诊断严重缺位：无 tracing 订阅器、无结构化时间戳日志，panic hook 丢弃位置/堆栈且未落盘 crashes.json | 待回填 |
| `kiana-host::KIANA-HOST-007` | P2 | 缺乏优雅升级排空、重启会话交接与完整构建身份暴露 | 待回填 |
| `kiana-host::KIANA-HOST-008` | P2 | 生产二进制无条件内嵌 TCP 测试夹具 --dual-client-fixture 及依赖/CLI 卫生债 | 待回填 |

## 4. 后续逐项销账规则

1. 从原报告取得可判定断言，先查代码和已有修复，不因“待回填”直接重做。
2. 每条回填任务/子片、代码入口、测试名、产品入口、受检版本、原始证据与独立审阅。旧修复被新版本取代时保留取代链。
3. 标记`当前PASS / 历史报告 / 局部完成待接线 / 待复跑 / 待核对 / 明确延期`并注明事实日期；矛盾报告不能静默挑一个。
4. 新安全回归或需求变更增加新记录并回指原ID，不修改旧审计抹平历史。分别统计两个集合，不把731当产品总需求分母。
5. 原索引更新时复核新增/删除/重号、优先级和总数，选择性更新本Markdown；不能重新生成覆盖人工回填的验收证据。
