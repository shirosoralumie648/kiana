# WP19 运维面：OTel 全信号导出、更新与自更新、分发安装、`/stats` 与 `/release-notes`

## 目标与范围（含明确不做的内容）

**目标**：把「跑起来之后」的运维面接通——遥测能按信号独立配置并正确、可重复、可离线地导出；版本检查与自更新有缓存、有安装方式识别、有回滚；`/stats` 与 `/release-notes` 成为可用命令；并把 `/usage` `/cost` `/status` 与 statusLine 需要的**数据提供者**做成稳定契约。

1. **OTel 全信号、按信号独立配置**：traces / metrics / logs 各有 endpoint、protocol（`http/json`、`http/protobuf`、`grpc`）、headers、timeout；优先级 = signal-specific env > generic env > settings `telemetry.*` > 默认。signal-specific endpoint **原样使用**（不追加 `/v1/{signal}`），只有 generic endpoint 才追加信号路径；`OTEL_EXPORTER_OTLP_{SIGNAL}_{PROTOCOL,HEADERS,TIMEOUT}` 与 generic 变量同层（D2）。现有 5 个 `OTEL_*` 变量的语义保持兼容（`OtlpConfig::from_env`，`crates/kiana-telemetry/src/otel/exporter.rs:154-189`）；生产入口是薄包装 `OtlpExporter::from_env`（`:325-330`）。
2. **导出正确性**：周期性导出（默认 30 s）且**每个 span/metric/log 只导出一次**；有界队列 + 丢弃计数；单信号失败不影响其它信号；`CancellationToken` 可取消；`--offline` / `KIANA_OFFLINE` 不发起任何网络请求。
3. **资源属性与内容采集**：resource 至少含 `service.name`、`service.version`、`deployment.environment`（配置了才写）、`host.name`（仅 logs，可关）；消息体/工具输出**默认不采集**，采集必须显式开启且有截断上限。
4. **版本检查与提示**：结果落 `<agentDir>/version.json`（`latestVersion` / `lastCheckedAt` / `dismissedVersion` / `schemaVersion`），20 h 内不重复请求；按安装方式产出 `UpdateAction`；提示三选项（Update now / Not now / Don't remind）；doctor 增 `updates` 检查。
5. **原生自更新与分发安装**：`kiana update --self`（check / yes / dry-run / JSON / 稳定退出码）；`SHA256SUMS` 必校验；staged release 目录 + `current` 指针 + 原子替换 + 失败保留旧二进制 + 锁；`scripts/install.sh` / `scripts/install.ps1` 把同样的布局装到用户机器。
6. **`/stats`**：跨会话扫描 `<agentDir>/sessions/**/*.jsonl`（复用公开的 `parse_session_entries` → `FileEntry`），版本化 `stats-cache.json`，支持日期范围与 `--json`。
7. **`/release-notes`**：优先读包内 `CHANGELOG.md`（复用 `crates/kiana-core/src/changelog.rs:408/543`），支持指定版本与 `--json`，CHANGELOG 缺失时降级到版本接口返回的 note。
8. **共享数据提供者**（供 WP15 消费）：`CostSummary`（总成本、API 时长、墙钟时长、增删行数、按模型）、`UsageSummary`（token/成本分解/cache 浪费/预算余量）、`OpsStatusSnapshot`（版本、安装方式、遥测状态、更新状态、路径、配置指纹）。

**与 WP15 的边界（必须遵守，否则会撞测试）**：

- `/usage` `/cost` `/status` 的**命令入口与渲染**、statusLine 的**配置/执行/渲染/信任门**全部归 WP15（`/tmp/kplan/plan/WP15-commands-tui.md` S13、AC20，stdin 键集合固定为 `model/provider/cwd/sessionId/contextUsedPercent`）。WP19 只提供数据与 JSON 契约，**不改这些命令的文案与键序**。
- statusLine 只允许**追加**一个可选块：`statusLine.includeOps`（默认 `false`）。`false` 时 payload 与 WP15 AC20 逐键一致；`true` 时在该键集合之外追加 `ops` 对象。WP19 不实现 statusLine 的执行/渲染/信任门，只按 D14 在 WP15 的 `StatusLineSettings` 上追加这一个配置键并由 ops payload 构建消费它。
- `/doctor` 的命令入口与渲染归 WP15；WP19 只贡献 `updates` 与 `telemetry` 两个 check 的**实现**（`Check { name, status, detail, hint }`，`crates/kiana-coding-agent/src/doctor.rs:99-115`）。
- 时间线：若 WP15 尚未落地，WP19 的 AC 以「提供者单测 + JSON 快照」为准，不要求命令存在；WP15 落地后再跑跨 WP 的联合 AC（AC36）。

**明确不做**：

- 不做签名、公证、Windows 代码签名与 MDM/企业部署（它们是原生自更新「默认启用」的前置条件，只在 Q2 记录，不在本 WP 实现）。
- 不做桌面端（Tauri）更新通道与安装器（WP22/WP23）。
- 不做 Prometheus `/metrics` 端点、Zipkin/Jaeger 专用协议、日志后端（Loki 等）适配（P2 另立）。
- 不做 OTLP 采样策略 UI / tail-based 采样；只保留 `telemetry.sampleRatio` 的 head 采样开关（默认 1.0），实现最小。
- 不做 analytics 发送器（当前 `enable_analytics` 无消费者，保持现状），不改安装遥测/分析遥测的默认值（见 Q9）。
- 不做 `/insights`、账号配额、服务端账单；`/usage` 的 OAuth 额度查询归 WP15/WP18。
- 不做 `/stats` 的图形化仪表盘（只做文本 + JSON；TUI 图形属 WP15 渲染）。
- 不升级、不新增任何依赖**版本**；但有三处依赖边要在切片里显式登记：① `kiana-telemetry` 当前没有任何 dev-dependencies、`kiana-session-core`/`kiana-interactive` 有 tempfile 但无 insta，三者各加 dev-only `insta = { workspace = true }`（沿用 workspace pin `=1.43.2`，`Cargo.toml:217` 与 `ARCHITECTURE.md` 附录 A:2175 已登记，不是版本升级）；② `kiana-coding-agent` 增加直接依赖边 `sha2 = { workspace = true }`（自更新校验，版本沿用 pin `=0.11.1`，`Cargo.toml:108` 已登记；附录 A 补一行「新增边」）；③ 归档解压**不引入** tar/zip crate，按 `crates/kiana-core/src/tools_manager.rs:65-69` 的既有决策调用外部 `tar`（`tar -tf` 预扫描 + `tar -xf` 解压）。regex/reqwest/tempfile/flate2 的 pin 见 `Cargo.toml:108/115/125/143/163/171`。

### 实现口径（codex 必须遵守）

| # | 决策 | 理由 |
|---|---|---|
| D1 | 所有 OTLP **JSON** 请求体改由 `kiana_json::stringify` / `js_object::stringify(&Value)` 生成：先把请求编码成 `serde_json::Value`（`serde_json::to_value`，或按 OTLP 字段顺序逐项插入的 `Map`——workspace 已开 `preserve_order`，`Cargo.toml:90` 保证插入序），再交给 `stringify`；仓库没有 `Vec<(String, Value)>` 的 stringify API，不要虚构这层。64 位时间戳字段本来就是十进制字符串（`crates/kiana-telemetry/src/otel/types.rs:172/199/201`），不涉及数字归一化；禁止 `serde_json::to_vec/to_string/to_writer` | 硬约束 #3；现状 `crates/kiana-telemetry/src/otel/exporter.rs:505/539/573` 直接违反。protobuf 路径不受影响 |
| D2 | 新增 `OtlpSignalConfig`（traces/metrics/logs 各一份）。endpoint：`OTEL_EXPORTER_OTLP_{SIGNAL}_ENDPOINT`（原样使用，不追加路径）> `OTEL_EXPORTER_OTLP_ENDPOINT`（追加 `/v1/{signal}`，已带则不重复）> settings `telemetry.{signal}.endpoint`（按 generic 处理）> 默认 `http://localhost:4318`。protocol / headers / timeout 同层：`OTEL_EXPORTER_OTLP_{SIGNAL}_{PROTOCOL,HEADERS,TIMEOUT}` > generic > settings > 默认（timeout 5000 ms）。`OTEL_SDK_DISABLED=true` 关闭全部信号，`OTEL_{SIGNAL}_EXPORTER=none` 只关该信号。任何一层非法只禁用该信号并记诊断 | 修现有「一个 traces 变量覆盖全部信号」缺陷（`exporter.rs:155-166`）；路径与开关语义对齐 OTLP 规范（`opentelemetry-rust` 的 `resolve_http_endpoint`），且不破坏既有 env |
| D3 | 去重靠**drain 语义**：`InMemoryTelemetryContext` 新增 `drain_spans/drain_metrics/drain_logs`（返回并清空），`SessionTelemetry::flush` 改为消费 drain；不再 `recorded_spans()` 全量重读 | 现状 `session_telemetry.rs:991-1017` 每次 flush 重读全部历史，二次 flush 会重复导出 |
| D4 | 队列有界：每信号默认 2048（`telemetry.maxQueuedPerSignal`，64..=65536）；溢出丢弃并计数 `kiana.telemetry.dropped{signal,reason}`；入队 API 为同步的 `try_enqueue_spans/metrics/logs(item) -> bool`，永不等待调用方 | 单线程 LocalSet 下不能因遥测阻塞会话（硬约束 #4） |
| D5 | 周期性导出由 `SessionTelemetry` 内的 `tokio::time::interval` 驱动（`telemetry.exportIntervalMs`，默认 30000，1000..=600000），受 `CancellationToken` 控制；teardown 的最后一次 flush 只导出剩余量 | 现状只在 teardown flush（`crates/kiana-session/src/agent_session_runtime.rs:567/1187`），长会话永远看不到指标 |
| D6 | 日志桥通过**新增 opt-in 回调 trait** `LogSink` 挂到 `crates/kiana-config/src/logging.rs`（默认 `None`），只有 `telemetry.logs.bridge=true` 才注册；不改既有滚动日志文件字节 | 现状 `logging.rs:416` 只有全局文件 logger，无 sink 钩子；直接引 tracing-subscriber 会改变所有日志行为 |
| D7 | `version.json` / `stats-cache.json` 一律 `kiana_json` 写盘，字段 camelCase + `schemaVersion`，temp + rename，失败保留旧文件 | 硬约束 #3；已落盘数据需要版本化迁移（stats cache 见 D8） |
| D8 | `stats-cache.json` 版本 `schemaVersion: 1` 起，迁移函数只允许 1→当前；迁移失败或损坏时写 `<path>.bak` 并全量重建；`/stats --no-cache` 走全量扫描 | 抄 ClaudeCode `STATS_CACHE_VERSION=3/MIN_MIGRATABLE_VERSION=1` 的语义，但 Kiana 从 1 开始（新文件），保证未来可迁移与可回滚 |
| D9 | 版本白名单：trim 后先去掉**最多一个小写前导 `v`**（node-semver `valid()` 语义，与 `compare_package_versions` 一致），再必须匹配 `^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$`；非法版本不提示；预发布版本小于同号正式版（build metadata 忽略）；比较复用 `crates/kiana-core/src/changelog.rs:722` `compare_package_versions` / `:829` `is_newer_package_version` | 避免 `UpdateAction` 把未校验版本拼进 shell 命令；同时避免 `v1.2.3`（tag 常见形态）被误杀成「永不提示」。白名单通过后、交给 `UpdateAction` 或托管安装前必须去掉前导 `v`：`MANAGED_RELEASE_VERSION_RE`（`package_manager_cli.rs:238`，测试 `:3002` 断言 `v1.2.3` 不匹配）不接受它 |
| D10 | `KIANA_SKIP_VERSION_CHECK` 只接受 truthy（`1/true/yes/on`，大小写不敏感，trim），`"0"`/`"false"` **不跳过**：新增**独立** helper，**不改**私有的 `changelog.rs:991` `env_is_truthy`（它同时服务 `KIANA_OFFLINE`，见 `:850`）。`KIANA_OFFLINE` 保持现状语义（defined 且非空即真，`KIANA_OFFLINE=0` 仍视为离线）；`--offline`/`KIANA_OFFLINE` 一律跳过所有网络检查 | 修 `KIANA_SKIP_VERSION_CHECK=0` 反直觉缺陷，同时不给 `KIANA_OFFLINE` 引入兼容性破坏 |
| D11 | 安装布局统一为 `<installRoot>/releases/<version>/…` + `current`（symlink；Windows 用 `current` 目录 junction，失败则退化为直接覆盖 `bin\kiana.exe` 且保留 `.old`）+ `install.lock`；锁用 `kiana_core::file_lock::FileLock`（Unix `flock`：内核随进程退出/被杀释放，**没有 stale 锁**，也没有任何按 mtime 判定的「锁过期」设置）。非 Unix 的 `create_new` 回退在持有者崩溃后会留下 `<installRoot>/install.exclusive`（`install.lock` 经 `Path::with_extension("exclusive")` 得到，`file_lock.rs:74`；`file_lock.rs:12-14` 明确要求调用方自行按 pid/时间戳清理），因此清理逻辑放在 WP19 的 `self_update` 里（mtime 阈值 10 min，纯函数可测），**不改** `FileLock`；升级在锁内完成，失败保留旧 release；归档解压调用外部 `tar`（`tar -tf` 预扫描 + `tar -xf`，先例 `crates/kiana-core/src/tools_manager.rs:65-69`，不引入 tar/zip crate） | 抄 codex `install.sh` 的 staged layout；失败可回滚；锁语义复用仓库既有原语，非 Unix 缺失的 stale 回收由调用方补。注意这与托管 npm 的 `update.lock` 不是同一机制（那里是 `MANAGED_LOCK_STALE_MS = 10_000` + `MANAGED_LOCK_UPDATE_MS = 5_000` 心跳，`package_manager_cli.rs:244-246`），不要混用 |
| D12 | 新增 settings 命名空间 `telemetry` / `updates`：字段由 WP19 提供（`settings_object!` 新字段 + 文档），接线依赖 WP01 的统一合并层；WP01 未落地时先经 `SettingsManager::get_settings()`（合并后的 `Settings`，`crates/kiana-config/src/settings/mod.rs:1348`）读取，并在 WP03 的 schema 中登记。三处必须同时登记：`SettingsInput`（`crates/kiana-config/src/settings/schema.rs:838`）、运行期 `Settings`（`schema.rs:913`）、`validate_settings_schema`（`schema.rs:1046-1154`）；只加 `SettingsInput` 会让键落进 `Settings.extra`（`schema.rs:192`），表现为「写了不生效」。`crates/kiana-config/tests/config_schemas.rs` 两个基准一起改：`SettingsInput::known_keys().len()` 61→63（`:776`，`expected` 键表 `:713-773`、`:775` 断言）与 `Settings::known_keys().len()` 59→61（`:785`，`expected_runtime` 在 `:779-784`）；测试名里的「61」一并改（已 grep 全仓库，无其它引用） | 见 Q4；不能让新键「写了不生效」。config 层的嵌套类型沿用 `XxxSettings` 命名（`TelemetrySettings`/`UpdatesSettings`），与 `kiana_telemetry::otel::settings::TelemetrySettings` 同名但分属两个 crate，桥接处用完整路径或别名 |
| D13 | 内容采集是两层开关：现有 `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT`（`crates/kiana-telemetry/src/capture.rs:17`，仅 `true` 开启，见 `:5-13/27-38`）继续有效；`telemetry.contentCapture` 只在 env 未设置时生效（env > settings）；截断上限 `telemetry.contentCaptureMaxChars` 默认 4096 | 不破坏既有 env；默认零内容外泄 |
| D14 | statusLine 的 `ops` 块归 WP19：在 WP15 定义的 `StatusLineSettings`（`crates/kiana-config/src/settings/schema.rs`）上追加 `include_ops: bool = "includeOps"`（默认 false）；`true` 时 payload 只在 5 个既有键之外追加一个 `ops` 对象，`false` 时字节与 WP15 基线一致 | WP15 的 plan 未定义该键（grep `includeOps` 为空），不在 WP19 定义就无法交付 AC36；默认关保证不破坏 WP15 的 `command_stdin_json` 快照 |

---

## 现状（证据）

### 1. OTLP 导出只有一个 endpoint，且 traces 变量会覆盖所有信号

- `OtlpConfig::from_env`（`crates/kiana-telemetry/src/otel/exporter.rs:154-189`）先读 `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`（`:155`）覆盖全部信号，再读 `OTEL_EXPORTER_OTLP_ENDPOINT`（`:159`）；没有 metrics/logs 专属变量、没有 per-signal protocol。生产路径的唯一入口是薄包装 `OtlpExporter::from_env`（`:325-330`），它把 `OtlpConfig::from_env()` 的 `Some` 交给 `OtlpExporter::new`。
- 配置结构只有一份 `OtlpConfig`（`exporter.rs:91-115`，含 `Default`）：`endpoint` 默认 `http://localhost:4318`、`timeout_ms: 5_000`、`service_name: "kiana"`；`signal_url`（`:192`）与 `grpc_url`（`:201`）由同一 base 派生。
- 模块文档只承诺 5 个环境变量（`exporter.rs:26-28`），与 OTel 规范的全矩阵不一致。
- `OtlpConfig::from_env` 只读 generic 的 `OTEL_EXPORTER_OTLP_PROTOCOL`/`OTEL_EXPORTER_OTLP_HEADERS`（`:163/171`），`timeout_ms` 硬编码 5000（`:185`），`OTEL_EXPORTER_OTLP_TIMEOUT` 未读；`signal_url`（`:192-198`）只在 base 已以 `/v1/{signal}` 结尾时跳过追加，signal-specific endpoint 的自定义路径仍会被再拼一次。

### 2. 唯一构造路径是 `from_env`，settings 里没有 telemetry 命名空间

- 会话初始化只做 `OtlpExporter::from_env().ok().flatten()`（`crates/kiana-session/src/agent_session/core_init.rs:278`），完全不读配置。
- `crates/kiana-config/src/settings/schema.rs:829` 明确「61 个顶层字段的声明顺序」，其中没有 `telemetry`/`updates`/`diagnostics`/`budget`；按输入键分派校验的已知键清单（`validate_settings_schema`，`schema.rs:1046-1154`）也不含它们。未知键直接放行，所以新键必须同时进 `SettingsInput` 与该校验表。另有 `crates/kiana-config/tests/config_schemas.rs:710` 的 `settings_input_mirrors_the_61_top_level_properties` 把键表与数量写死，新增两个命名空间必须同步。
- 唯一相关环境变量是 `KIANA_TELEMETRY`（默认值文档 `crates/kiana-config/src/defaults.rs:14/32/137`，读取在 `:144`，defined 即覆盖 settings，仅 `1/true/yes` 为真，无 trim）。

### 3. 只在 teardown flush，且 flush 是全量重读 → 重复导出

- 生产路径只有两处 `session.flush_telemetry().await`（`crates/kiana-session/src/agent_session_runtime.rs:567/1187`），入口在 `crates/kiana-session/src/agent_session/accessors.rs:51`。
- `SessionTelemetry::flush`（`crates/kiana-agent-core/src/session_telemetry.rs:991-1017`）：`let spans = self.recorded_spans().await; exporter.enqueue_spans(spans)`，然后 `memory.get_metrics()` 再 enqueue，日志用 `std::mem::take`（只有日志是消费式）。`recorded_spans()`（`:970-988`）走 `InMemoryTelemetryContext::find_traces`（`crates/kiana-telemetry/src/memory.rs:760`）且 `limit: Some(100)`——既重读历史（二次 flush 重复导出），超过 100 条 trace 的部分还会被静默丢弃；metrics 走 `get_metrics`（`memory.rs:634`）同样重读。`InMemoryTelemetryContext`（`memory.rs:554`）没有 drain/clear/reset（grep 为空）。结论：第二次 flush 会把历史重复入队；周期性导出按现状实现必然爆量。
- 埋点入口齐备：`begin_turn`/`record_api_call`/`record_tool_call`（`crates/kiana-session/src/agent_session/agent_events.rs:297/345/373`），`record_log`/`record_turn`（`session_telemetry.rs:507/584`）。

### 4. 资源属性只有 3 个，且没有 service.version / env / host

- `convert.rs` 的 `resource(service_name)`（`crates/kiana-telemetry/src/otel/convert.rs:168-185`）只写 `service.name`、`telemetry.sdk.name`、`telemetry.sdk.language`。
- 版本常量已存在：`VERSION`（`crates/kiana-core/src/config.rs:168`）。

### 5. OTLP JSON body 绕过 `kiana_json`（硬约束违规）

- `exporter.rs:505/539/573` 三处 `serde_json::to_vec(...)` 直接生成 traces/metrics/logs 的 HTTP JSON 请求体。键序、数字格式、转义均不受 `kiana-json` 保证。

### 6. 指标名 14 个但只有部分发出；内容采集是死代码；日志无桥

- 指标名清单与 `ALL_METRIC_NAMES`（`crates/kiana-telemetry/src/names.rs:16-42/52`），`tool_kind`（`:73`）；`TypedMetrics`（`crates/kiana-telemetry/src/metrics.rs:223`）与 counter/updown/histogram 类型（`:78/87/96`）齐备。
- 内容采集默认关闭（`crates/kiana-telemetry/src/capture.rs:5-13/17/27-38`，只有 `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true` 打开），`set_content_attributes`（`session_telemetry.rs:942`）**没有生产调用方**（特性缺口审计 `/tmp/kplan/feature-gap/20-ops.md` 已记录）。
- 日志只有全局文件 logger：`log_path`（`crates/kiana-config/src/logging.rs:133`）、`RollingLog`（`:233`）、`GLOBAL_LOGGER: Mutex<Option<GlobalLogger>>`、`log`（`:416`）；没有 callback/sink trait。

### 7. 版本检查存在但有语义缺陷，且无缓存文件

- 检查入口 `check_for_new_kiana_version`（`crates/kiana-core/src/changelog.rs:978`）在 `env_is_truthy("KIANA_SKIP_VERSION_CHECK")` 时跳过；`env_is_truthy`（`:991`）是「defined 且非空即真」，所以 `KIANA_SKIP_VERSION_CHECK=0` 也会跳过。
- 请求实现 `get_latest_kiana_release`（`changelog.rs:849`）依赖私有 `latest_version_url`（`:618`，测试覆盖优先，否则 `get_api_url("api/latest-version")`，`config.rs:1592`）。它本身**有**区分：`Result<Option<LatestKianaRelease>, FetchError>`，`Ok(None)` = 离线/未配置/non-OK/缺字段，`Err` = 传输或解析失败；`is_version_check_configured`（`:627`）可判「未配置」。真正的语义塌缩在启动入口 `check_for_new_kiana_version`（`:978-990`，doc 明说「失败模式全部归并为 `None`」）：调用方拿不到「未配置 / 失败 / 无更新」的区别。返回结构 `LatestKianaRelease`（`changelog.rs:634`）只有 version + 可选 packageName/note。
- 交互启动时无条件发起检查（`crates/kiana-interactive/src/interactive_mode.rs:3359-3371`），**不看** `KIANA_OFFLINE`（同文件 `:3341-3358` 的模型目录刷新与 `:3565-3568` 的包更新检查都看），也没有任何磁盘缓存，每次启动都打网络。
- 结果只走 `show_new_version_notification`（`crates/kiana-interactive/src/interactive_mode/render.rs:1464`，文案头 `"Update Available"` `:1483`），没有安装方式、没有可选动作、没有「不再提醒」。

### 8. 更新与安装只有 managed npm 一条路

- `PackageCommand::Update`（`crates/kiana-coding-agent/src/package_manager_cli.rs:153`）、`installer_api_base`（`:226`）、`MANAGED_RELEASE_VERSION_RE`（`:238`）、`current-version`（`:575`）、`update.lock`（`:801/844`）、`run_managed_self_update`（定义 `:905`，契约见 `:895-901`）——模块头部契约（`:64-74`）明确「目录锁 + `current-version` temp+rename + 失败保留旧 release」，但这是托管 npm 布局，不适用于独立二进制。`kiana update --self` **已经存在**：`--self` 是 `update` 的合法 flag（`parse_package_command` `:1198`，`--self` 分支在 `:1244`），其后走 `get_self_update_plan`（`:1653`）与 `run_managed_self_update`（`:905`），与 `--extensions/--models/--all/--force` 有既有冲突规则（模块内解析测试 `:2771-2840`）；集成层有 18 处 `update --self` 用例在 `crates/kiana-coding-agent/tests/package_command_paths.rs`，`docs/release/release-process.md:105-124` 记录了它的两条 npm 路径。WP19 只在这条既有命令上追加独立二进制分支，不是新造命令。
- 发布流程自认：自更新闭环未实现（`docs/release/release-process.md:105` 的「## 7. 未实现：自更新闭环」；`:4/14`），工件清单与 SHA256SUMS 已有约定（`:69/76`）；TS/npm 路径不兼容（`:118`）；签名/公证是启用前置（`:129-130`），macOS 工件当前未签名未公证（`docs/guide/getting-started.md:108-109`）。

### 9. 没有 `/stats`、`/release-notes`；25 个内建命令清单被 fixture 锁定

- 内建命令表 `BUILTIN_SLASH_COMMANDS`（`crates/kiana-core/src/slash_commands.rs:114`）共 25 项（文档 `:103`，`builtin_slash_commands()` `:174`），无 `stats`/`release-notes`；派发是 `dispatch_submit` 的 if 链（`crates/kiana-interactive/src/interactive_mode/commands/mod.rs:881` 起）。
- 启动时 CHANGELOG 展示只在「无消息」时发生，并且顺手写 `lastChangelogVersion` 与安装遥测（`interactive_mode.rs:3614-3645`），安装遥测只在「首次安装或新条目」时触发（调用点 `:3626/3634`，定义 `:3648-3669`）；CHANGELOG 不存在时这条路径整体失效（`get_changelog_path` 固定 `<packageDir>/CHANGELOG.md`，`crates/kiana-core/src/config.rs:1301`）。

### 10. 成本/用量数据齐全，但只服务单会话展示，没有聚合与跨会话统计

- `SessionStats`（`crates/kiana-session/src/agent_session/types.rs:563-590`，camelCase、键序被 ca-rpc-print §2.5.4 固定）与 `SessionStatsTokens`（`:591-612`）。
- 成本分解 `get_usage_cost_breakdown`（`crates/kiana-session-core/src/usage_totals.rs:283`）与 `UsageTotals`（`:61`）；cache 浪费 `compute_cache_waste`（`crates/kiana-session-core/src/cache_stats.rs:536`，`CacheWasteTotals` `:113`）。
- 现有 `/cost` 文案在 `crates/kiana-interactive/src/interactive_mode/commands/session.rs:267-315`（`js_to_fixed(stats.cost, 3)`、per-model 行、`Cache Re-billed`）。
- 会话文件是 jsonl，`SessionEntry` 枚举在 `crates/kiana-session-core/src/session_manager.rs:1330`（含 `Unknown` 变体）；目录 `<agentDir>/sessions`（`config.rs:1686`，`get_agent_dir` `:1638`）。
- API 时长可取自 `AssistantMessage.duration_ms`（`crates/kiana-ai/src/types.rs:1027`，结构 `:977`）；增删行数只能从编辑工具 `details` 推（`crates/kiana-tools/src/edit.rs:569-577`，`patch` 在 `:574`）。

### 11. 状态/诊断没有单一快照，安装方式无法判定

- footer 数据来自 `FooterDataProvider`（`crates/kiana-resources/src/footer_data_provider.rs:362`，`get_git_branch` `:407`、`get_extension_statuses` `:417`、`get_available_provider_count` `:469`），`FooterSession` trait（`crates/kiana-interactive/src/components/footer.rs:188`）、`from_parts`（`:503`）——都是 UI 侧拼装，没有可复用 JSON 快照。
- doctor 的检查模型是 `CheckStatus::{Ok,Warn,Fail}`（`crates/kiana-coding-agent/src/doctor.rs:68`）与 `Check { name, status, detail, hint }`（`:99`），入口 `collect_checks`（`:1210`），帮助只有 `--help`（`DOCTOR_HELP` `:1309`）；没有 `updates`/`telemetry` 检查。
- CLI 环境变量帮助的 Kiana 专有项只列 6 个（`crates/kiana-coding-agent/src/cli/args.rs:925-930`），`OTEL_*`/`KIANA_LOG` 未列；budget 参数能解析（`:173-184/434-463`）但帮助里没有。
- 另有一个 `kiana-json` 违规可顺手修：`crates/kiana-coding-agent/src/cli/auth_check.rs:348` 用 `serde_json::to_string`。

---

## 可抄来源

路径均相对 `/home/ctyun/code/kiana/reference_project/`；许可按各项目 LICENSE 原文（ClaudeCode 目录内没有任何 LICENSE/COPYING 文件，记“无”；codex 与 goose 为 Apache-2.0；Kiana 自身为 MIT）。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `codex/codex-rs/otel/src/config.rs:15-134` | Apache-2.0 | `resolve_exporter`（仅 Statsig→`OtlpHttp` 默认映射，**不含** signal env 解析）、`validate_span_attributes`、`OtelSettings`、`OtelHeadersHelper`（Debug 打 `[REDACTED]`）、`OtelHttpProtocol`、`OtelTlsConfig`、`OtelExporter` | 只抄类型形状与 header 脱敏；**不要**把这里当 env 优先级来源（见下一行的 goose/otel-rust）；TLS 只保留 `insecure`/CA 文件两项（Q7） | `crates/kiana-telemetry/src/otel/exporter.rs` |
| `goose/crates/goose/src/otel/otlp.rs:205-276` | Apache-2.0 | `signal_protocol_is_http`（signal-specific `OTEL_EXPORTER_OTLP_{SIGNAL}_PROTOCOL` > generic，默认 http/protobuf）、`signal_exporter`（`OTEL_SDK_DISABLED`、`OTEL_{SIGNAL}_EXPORTER=none`、signal endpoint > generic）、`promote_config_to_env`（配置→env 且 env 优先） | 与 D2 同构的 Rust 实现，最贴近 Kiana 现状（单 endpoint → per-signal）；直接映射 `OtlpSignalConfig`，去掉 opentelemetry SDK 依赖 | `crates/kiana-telemetry/src/otel/exporter.rs` |
| `opentelemetry-rust/opentelemetry-otlp/src/exporter/http/mod.rs:762-795` | Apache-2.0 | `resolve_http_endpoint`：programmatic > signal env（原样使用）> generic env（追加 `/v1/{signal}`）> 默认；规范链接在 `:761` | 抄「signal endpoint 不追加路径、generic 才追加」，校正 Kiana `signal_url` 的 `ends_with` 兜底 | `crates/kiana-telemetry/src/otel/exporter.rs` |
| `qwen-code/packages/core/src/telemetry/config.ts:252-268` | Apache-2.0 | 每信号 endpoint 三层：`QWEN_TELEMETRY_*` > `OTEL_EXPORTER_OTLP_{SIGNAL}_ENDPOINT` > settings，注释写明优先级 | 只作 D2 三层优先级的旁证与测试矩阵清单（同构 TS 参照） | `crates/kiana-telemetry/src/otel/exporter.rs`（测试矩阵） |
| `codex/codex-rs/otel/src/provider.rs:109-208,226-364,448-478` | Apache-2.0 | per-signal exporter 构建、无 exporter 时清空全局、`shutdown_with_timeout`、`make_resource`/`resource_attributes`（service.version、env；host 仅 logs） | Kiana 没有全局 provider，抄「每信号决策表 + 资源属性集合 + 带超时关闭」；resource 属性按 AC03 的键集合固化并快照 | `crates/kiana-telemetry/src/otel/exporter.rs`、`crates/kiana-telemetry/src/otel/convert.rs:168-185` |
| `codex/codex-rs/install-context/src/lib.rs:48-207` | Apache-2.0 | `InstallMethod`（Standalone/Npm/Bun/Pnpm/VitePlus/Brew/Other）+ `from_exe` 探测、`package_manifest`、`bundled_resource` | 改为 Kiana 布局探测：`current` 存在 → Standalone；`KIANA_PACKAGE_DIR`/npm 全局前缀命中 → Npm；brew prefix → Brew；其余 Other | `crates/kiana-coding-agent/src/install_context.rs`（新） |
| `codex/codex-rs/tui/src/updates.rs:27-152` | Apache-2.0 | 更新检查入口（GitHub latest release、Homebrew cask API）、`get_upgrade_version_for_popup` | 首选 Kiana `api/latest-version`（`changelog.rs:618/849`）；GitHub Releases 作为可选源（Q1）；保留 20h 语义在缓存层 | `crates/kiana-core/src/updates.rs`（新） |
| `codex/codex-rs/tui/src/updates_cache.rs:9-51` | Apache-2.0 | `version.json`：`VersionInfo { latest_version, last_checked_at, dismissed_version }`、读/写、`dismiss_version` | 改 camelCase + `schemaVersion`，`kiana_json` + temp+rename；时间 RFC3339；路径 `<agentDir>/version.json` | `crates/kiana-core/src/updates.rs` |
| `codex/codex-rs/tui/src/update_action.rs:10-90` | Apache-2.0 | `UpdateAction`、`from_install_context`、`command_args`、`command_str` | 按 `InstallMethod` 产出命令：Standalone→`kiana update --self`；Npm/Bun/Pnpm→包管理器 + 精确版本；Brew→`brew upgrade kiana`；Other→文档 URL | `crates/kiana-coding-agent/src/self_update/action.rs`（新） |
| `codex/codex-rs/tui/src/update_versions.rs:2-58` | Apache-2.0 | `is_newer`、`extract_version_from_latest_tag`、`is_source_build_version`、`parse_version` | 与 `is_newer_package_version`（`changelog.rs:829`）合并；source build 用 `KIANA_SOURCE_BUILD` 或 git describe 缺失判定；保留 D9 白名单 | `crates/kiana-core/src/updates.rs` |
| `codex/codex-rs/tui/src/update_prompt.rs:42-109` | Apache-2.0 | 三选项提示与 `UpdatePromptOutcome`、`UpdateSelection` | 接 TUI 模态（组件由 WP15 提供）；Don't remind 写 `dismissedVersion`；Not now 只本次忽略 | `crates/kiana-interactive/src/interactive_mode/update_prompt.rs`（新） |
| `codex/codex-rs/cli/src/doctor/updates.rs:53-94` | Apache-2.0 | doctor `updates.status`（Ok/Warn/Fail + details，latest-version 探测失败降级 Warning） | 复用 `Check`（`doctor.rs:99`）；网络失败不得 Fail；detail 含当前/最新/安装方式 | `crates/kiana-coding-agent/src/doctor.rs`（新增 check 模块） |
| `ClaudeCode/src/utils/stats.ts:117-200,374-440,640-712,718-1061` | 无 | 跨会话 jsonl 扫描→日活、按模型 token、streak、会话统计；批量 20 并行读、mtime 预过滤（>64 KiB 先读起始日期）、坏文件跳过 | 用公开的 `parse_session_entries`（`session_manager.rs:2377` → `Vec<FileEntry>`，`FileEntry` `:1602`）替代 TS `Entry`；`Unknown` 跳过；日期用本地时区；并发用 `tokio::task::JoinSet::spawn_local`（保持 `!Send`，不新增依赖） | `crates/kiana-session-core/src/stats.rs`（新） |
| `ClaudeCode/src/utils/statsCache.ts:14-16,27-51,53-81,107-214,260-434` | 无 | 版本化 `stats-cache.json`（VERSION=3、MIN_MIGRATABLE=1）、promise 锁、加载/迁移/保存、与新增统计合并 | `schemaVersion: 1` 起；锁用 `kiana_core::file_lock::FileLock`（`crates/kiana-core/src/file_lock.rs:39`）；迁移失败留 `.bak` 并重建（D8） | `crates/kiana-session-core/src/stats_cache.rs`（新） |
| `ClaudeCode/src/components/Stats.tsx:27-53,82-121,315-355,356-715` | 无 | `/stats` 的日期范围（Today/7d/30d/All）、Overview/Models 两页信息结构、ANSI 复制 | 只抄信息结构与文案标签；输出走 Kiana TUI 既有渲染（WP15 风格）；`--json` 是主要契约 | `crates/kiana-interactive/src/interactive_mode/commands/stats.rs`（新） |
| `ClaudeCode/src/cost-tracker.ts:143-152,177-244,250-323` | 无 | `saveCurrentSessionCosts`（持久化字段）、`formatCost`/`formatModelUsage`、`formatTotalCost()`（`Total cost:` / `Total duration (API):` / `Total duration (wall):` / `Total code changes: N lines added, M lines removed`）、per-model 累加 | 只抄**字段与文案骨架**；数字来源换 Kiana `UsageTotals`（`usage_totals.rs:283`）、`AssistantMessage.duration_ms`、edit `details.patch` 计数 | `crates/kiana-session-core/src/cost_summary.rs`（新） |
| `ClaudeCode/src/utils/releaseNotes.ts:13-39,82-149,156-276,287-360` | 无 | changelog 获取/缓存/解析（`## x.y.z - date` + bullet）、最近 N 条、按上次版本窗口过滤、`MAX_RELEASE_NOTES_SHOWN=5` | 优先本地 `CHANGELOG.md`（`parse_changelog`/`get_new_entries`，`changelog.rs:408/543`）；网络只作 fallback；缓存 `<agentDir>/cache/changelog.md` | `crates/kiana-core/src/release_notes.rs`（新） |
| `ClaudeCode/src/utils/autoUpdater.ts:168-249,254-317,319-354,456-547` | 无 | 安装前缀与写权限检查、`update.lock` 获取/释放（竞争返回 `in_progress`）、npm/bun 全局安装、finally 释放 | 锁改用 `FileLock`（Unix flock：进程退出/被杀即释放，无 stale 清理；非 Unix 崩溃遗留的 `install.exclusive` 由 `self_update` 按 mtime 清理，见 D11），与既有 `update.lock`（`package_manager_cli.rs:801/844`）共用路径语义；安装命令改为 `UpdateAction`；既有 18 处 `update --self` 用例（`crates/kiana-coding-agent/tests/package_command_paths.rs`）必须保持绿 | `crates/kiana-coding-agent/src/self_update/mod.rs`（新） |
| `goose/crates/goose-cli/src/commands/update.rs:24-612` | Apache-2.0 | asset 命名、sha256、SLSA attestation 验证、zip/tar 解包 + zip-slip 防护、运行中二进制替换（rename→`.old`→copy→失败恢复→chmod 0755） | 抄 `replace_binary`（ETXTBSY 规避）与 `validate_entry_path`；解压调用外部 `tar`（`tar -tf` 预扫描 + `tar -xf`，先例 `crates/kiana-core/src/tools_manager.rs:65-69`），校验用 `sha2` 直接边（版本已 pin，不新增版本，不引入 tar/zip crate）；attestation 部分默认关闭（Q2），只保留 SHA256SUMS 强校验 | `crates/kiana-coding-agent/src/self_update/install.rs`（新） |
| `codex/scripts/install/install.sh:53-70,115-210,211-556,688-753,858-1010,1133-1270,1352` | Apache-2.0 | 版本规范化/校验、curl/wget 下载降级、release 元数据解析与 asset 选择、SHA256 校验、安装锁 + stale 清理、staged release + `current` 链接、冲突安装检测、清理 | 保留 bash；改名 `KIANA_*`、URL 改用 `KIANA_INSTALL_BASE_URL`（默认真实域名）；四平台 platform 标签（`linux-x86_64`/`macos-aarch64`/`macos-x86_64`/`windows-x86_64`，与 `release.yml:73-93` 一致）；禁止 `curl | sh` 内嵌；脚本自身用系统 `tar`（`crates/kiana-core/src/tools_manager.rs:65-69` 同样选择外部 `tar`，不引入 tar crate） | `scripts/install.sh`（新） |
| `codex/scripts/install/install.ps1`（全文件） | Apache-2.0 | Windows 安装器：下载、SHA256、`Expand-Archive`、PATH 提示、锁 | 与 install.sh 同布局（`releases\<version>` + `current` junction/回退覆盖）；签名是前置（未签名时打印警告，Q2） | `scripts/install.ps1`（新） |
| `goose/download_cli.sh`、`goose/download_cli.ps1` | Apache-2.0 | 薄安装脚本：依赖检查、`GOOSE_VERSION` semver 校验、OS/arch 探测、PATH 提示 | 作为 install.sh 的「最小依赖」对照：Kiana 保留 codex 的 staged 布局，但依赖检查与错误文案可抄 | `scripts/install.sh`（参考） |
| `ClaudeCode/src/components/StatusLine.tsx:36-127,185-236` | 无 | statusLine stdin payload（model / cost / context_window）、300 ms 防抖 + AbortController | **只**用于设计可选 `ops` 块的字段来源；不接管 WP15 payload；`includeOps=false` 时不输出任何新键 | WP15 statusLine payload 构建（仅追加 `ops`） |
| `ClaudeCode/src/utils/hooks.ts:4584-4655`、`src/utils/settings/types.ts:548-562` | 无 | 命令型 statusLine 的 5 s 超时/信任门/输出规整；settings 形状 | 只作边界参考（WP15 已消费，避免重复实现） | 不落点（WP15） |
| Kiana 内部既有实现：`crates/kiana-session/src/permission_audit.rs:27-31`、`crates/kiana-core/src/file_lock.rs:25-101`、`crates/kiana-core/src/changelog.rs:408/543/618/627/722/829/849/978`、`crates/kiana-session-core/src/usage_totals.rs:283`、`crates/kiana-session-core/src/cache_stats.rs:536` | MIT | 锁 + jsonl 审计、版本检查/变更日志解析、成本分解、cache 浪费 | 直接复用，不重写；锁语义作为 `install.lock`/`update.lock`/stats cache 锁的统一底座 | 多处 |

---

## 验收条件

通用约定：所有新增 JSON 输出经 `kiana_json`（`js_object::stringify` 单行 + 结尾 `\n`；`--pretty` 用 `stringify_pretty(_, 2)`），键名 camelCase；所有测试用 `cargo nextest run -p <crate> -E 'test(<name>)'`（nextest filterset 只有 `&`、`|`、`not`，**不写 `+`**；多名字用 `-E 'test(a) | test(b)'`）；快照用 insta（`*.snap` 提交，`*.snap.new` 不入库）。需要快照的 crate 在对应切片里显式加 dev-only `insta`（见依赖口径），不要假设它已存在。需要抓 OTLP HTTP 请求的测试把手写 TCP collector 放共享模块（`tests/common/`，集成测试二进制之间不能互相 import，也不引入 wiremock）。负例（非法输入、未授权、超时、崩溃恢复、旧数据迁移/回滚）与兼容例（旧配置/旧会话文件可读）必须同时存在，不允许只测 happy path。

### A. OTel 全信号导出

**WP19-AC01 按信号的 exporter 解析矩阵**
- 场景：给定 signal-specific env、generic env、settings、默认四层输入，当解析 traces/metrics/logs 时，则每个信号独立得到 endpoint/protocol/timeout；任一信号 endpoint 非法时只禁用该信号。
- 验证：`TelemetrySettings`/`OtlpSignalConfig` 定义在新增 `crates/kiana-telemetry/src/otel/settings.rs`（telemetry 自有类型，不依赖 `kiana-config`，测试直接构造）；`crates/kiana-telemetry/tests/exporter_config.rs::per_signal_precedence_matrix`（12 行表驱动：3 信号 × {signal env, generic env, settings, 默认}，每行同时断言 endpoint/protocol/headers/timeout）、`::invalid_endpoint_disables_only_that_signal`、`::signal_endpoint_used_verbatim`（signal env 带自定义路径时不再追加 `/v1/{signal}`；generic env 才追加）、`::sdk_disabled_and_per_signal_none`（`OTEL_SDK_DISABLED=true` 全关；`OTEL_METRICS_EXPORTER=none` 只关 metrics）；insta 快照 `exporter_config__matrix.snap`（本 WP 给 `kiana-telemetry` 增加 dev-only insta）。
- 通过：`cargo nextest run -p kiana-telemetry -E 'test(per_signal_precedence_matrix) | test(invalid_endpoint_disables_only_that_signal) | test(signal_endpoint_used_verbatim) | test(sdk_disabled_and_per_signal_none)'` 退出码 0，快照无 diff；非法行断言 `enabled=false` 且其 `error` 非空、其它信号 `enabled=true`。

**WP19-AC02 `telemetry` 设置命名空间与旧行为兼容**
- 场景：给定旧 settings（无任何 `telemetry` 键；用 `SettingsManager::in_memory(Settings::default())` 构造，走的是 `serialize → migrate_settings`（`migrations.rs:75`）→ 落盘形态 → 合并 的真实加载路径）与新 settings（`telemetry.traces.endpoint` 等），当会话启动时，则旧配置映射结果与 `OtlpConfig::default()` 对应字段一致（三个信号分别比 endpoint/protocol/timeout_ms/headers，另比 `service_name == "kiana"`；不引用尚不存在的 HEAD 快照），新配置按 settings 生效；`KIANA_TELEMETRY=0` 仍能整体关闭。
- 验证：接线测试放 `crates/kiana-session/tests/telemetry_settings.rs`——只有 `kiana-session` 同时依赖 `kiana-config` 与 `kiana-telemetry`，而 `kiana-telemetry` 不能反向依赖 `kiana-config`（依赖边 config → agent-core → telemetry，反向不成立）：`::legacy_settings_unchanged`（insta 快照映射后的 `TelemetrySettings`）、`::settings_values_apply`、`::kiana_telemetry_env_override`；映射实现在新增 `crates/kiana-session/src/agent_session/telemetry_settings.rs`（合并后的 `Settings` → `TelemetrySettings` 纯函数，无 IO；入参取自 `SettingsManager::get_settings()`，`crates/kiana-config/src/settings/mod.rs:1348`，不是原始 `SettingsInput`）。schema 侧 `telemetry`/`updates` 必须同时加进 `SettingsInput`（`schema.rs:838`）与运行期 `Settings`（`schema.rs:913`）两个 `settings_object!` 块，否则合并后的键会落进 `Settings.extra`。注册断言加到既有文件 `crates/kiana-config/tests/config_schemas.rs::telemetry_and_updates_keys_registered`，并把 `settings_input_mirrors_the_61_top_level_properties`（`config_schemas.rs:710`）的期望键表与计数从 61 改为 63（`telemetry`、`updates`，`:776`），同时把 `Settings::known_keys()` 的 59 改为 61（`:785`，`expected_runtime` 在 `:779-784`），并同步 `crates/kiana-config/src/settings/schema.rs:829` 的「61 个顶层字段」与 `:837-838` 的「只有 tests/config_schemas.rs 直接使用本类型」两处注释。
- 通过：四条测试全绿；`legacy_settings_unchanged` 在同一测试内断言映射结果与 `OtlpConfig::default()` 逐字段相同（三个信号分别比 endpoint/protocol/timeout_ms/headers，`service_name == "kiana"`）；`telemetry_and_updates_keys_registered` 逐键断言 `SettingsInput` **与** `Settings` 都含 `telemetry.enabled`、`telemetry.exportIntervalMs`、三个信号的 `endpoint/protocol/timeoutMs/headers/maxQueuedPerSignal`（不依赖尚不存在的 `kiana config schema` 子命令）。

**WP19-AC03 resource 属性集合固定且不含隐私字段**
- 场景：当导出任一种信号时，则 resource 至少含 `service.name`（默认 `kiana`，`OTEL_SERVICE_NAME` 可覆盖）、`service.version`（由 `resource(service_name, service_version)` 的参数传入，调用方传 `env!("CARGO_PKG_VERSION")`——`version.workspace = true` 使其与 `kiana_core::config::VERSION` 恒等，而 `kiana-telemetry` 不能反向依赖 kiana-core）、`deployment.environment`（仅设置了才出现）；`host.name` 只在 logs 且 `telemetry.includeHostname=true` 时出现。
- 验证：`crates/kiana-telemetry/src/otel/convert.rs:168-185` 的 `resource` 增加 `service_version: &str` 参数、`exporter.rs` 传 `env!("CARGO_PKG_VERSION")`；`crates/kiana-telemetry/tests/resource_attributes.rs::resource_keys_matrix`，快照 `resource__matrix.snap`（需 telemetry 的 dev-only insta）；负例 `::no_cwd_or_user_in_resource` 断言序列化结果不含当前 cwd、`$USER`、`$HOME`。
- 通过：测试退出码 0；快照键集合与上句逐项一致；负例断言命中数为 0。

**WP19-AC04 OTLP HTTP JSON body 由 `kiana_json` 生成且字节稳定**
- 场景：同一批 spans/metrics/logs 连续导出两次，当网络与时钟固定时，则两次请求体逐字节相同；所有 JSON 体不含 `serde_json` 生成的痕迹（键序按 OTLP 字段顺序）。
- 验证：新增纯函数 `otel::encode_trace_body/encode_metrics_body/encode_logs_body`（`#[doc(hidden)] pub`，`-> Vec<u8>`）供直接断言；`crates/kiana-telemetry/tests/otlp_json_stability.rs::body_byte_identical` 同批数据两次调用 `assert_eq!` 字节；HTTP 路径要捕获 body，先把 `tests/otlp_export.rs:44` 的 `spawn_collector` 抽到共享模块 `crates/kiana-telemetry/tests/common/collector.rs`（新建 `tests/common/mod.rs`，内含 `pub mod collector;` 与 `#![allow(dead_code)]`，各测试文件用 `mod common;` 引入），原文件改用它（不引入 wiremock）；`::golden_bodies`（insta 文本快照）；新增守卫测试 `crates/kiana-telemetry/tests/no_serde_json_write.rs::telemetry_src_has_no_serde_json_writes` 扫描 `src/otel/**` 禁止 `serde_json::to_vec|to_string|to_writer`（允许 `from_*`）。
- 通过：`cargo nextest run -p kiana-telemetry -E 'test(body_byte_identical) | test(golden_bodies) | test(telemetry_src_has_no_serde_json_writes)'` 退出码 0；守卫测试扫描 0 命中（白名单只有读路径 `from_*`/`to_value`）。

**WP19-AC05 周期导出不重复、teardown 只导出剩余量**
- 场景：给定 `telemetry.exportIntervalMs=1000` 且产生 3 个 span、2 个 metric、1 条 log，当显式驱动 3 个导出 tick 后 teardown，则每个信号端点恰好收到 3 个 span/2 个 metric/1 条 log（不重复、不丢）；第 4 个 tick 不再产生请求。
- 验证：把周期任务主体抽成 `SessionTelemetry::export_tick()`（`#[doc(hidden)] pub`，interval 任务只调它）；把 `crates/kiana-session/tests/telemetry_wiring.rs:25` 的本地 `spawn_collector` 抽到 `crates/kiana-session/tests/common/telemetry.rs`（`tests/common/mod.rs` 已存在且已有 `#![allow(dead_code)]`，加一行 `pub mod telemetry;`；集成测试二进制不能互相 import）；`crates/kiana-session/tests/telemetry_export_loop.rs::periodic_export_counts`（用共享 collector 计数）与 `::flush_does_not_duplicate`（先手调 `export_tick` 再 teardown，计数不增）；`#[tokio::test(start_paused = true)]` 的 `::interval_fires_at_configured_period` 只 `advance(1000ms)` 验证调度（`kiana-session` 的 tokio 已开 `test-util`），不跑网络。涉及 `spawn_local` 的用例必须包在 `tokio::task::LocalSet::new().run_until(...)` 里（先例 `crates/kiana-session/tests/common/mod.rs:43-46` 的 `run()`），否则 `spawn_local` 直接 panic。
- 通过：`cargo nextest run -p kiana-session -E 'test(periodic_export_counts) | test(flush_does_not_duplicate) | test(interval_fires_at_configured_period)'` 退出码 0；请求计数精确相等（`==`，不是 `>=`）；第二次 flush 后 `kiana.telemetry.dropped` 不增加。

**WP19-AC06 有界队列与丢弃计数（负例：洪泛）**
- 场景：当单信号瞬时入队 5000 条且上限为 2048 时，则队列长度不超过 2048，超出部分计入 `kiana.telemetry.dropped{signal="traces",reason="queue_full"}`，入队 API 不等待、不阻塞调用方。
- 验证：`crates/kiana-telemetry/tests/queue_bounds.rs::flood_drops_and_counts`（普通 `#[test]`，不是 `#[tokio::test]`：`kiana-telemetry` 的 tokio 未开 `test-util`，不能用 `start_paused`；对同步的 `try_enqueue_*` 循环 5000 次；若实现改成 async，该测试直接编译失败，这正是「入队不阻塞调用方」的编译期守卫）与 `::drop_counter_exported`。
- 通过：退出码 0；实际入队数 ≤ 2048；`dropped + 入队数 == 5000` 精确相等；不设 wall-clock 阈值。

**WP19-AC07 单信号失败隔离、timeout 生效（负例：500/超时）**
- 场景：当 traces 端点返回 500 或挂起超过 `telemetry.traces.timeoutMs`（默认 5000）、而 metrics/logs 正常时，则 metrics/logs 成功导出，traces 记录一次失败（重试至多 1 次）并进入 `lastExportError`，会话不中断、不 panic。
- 验证：`crates/kiana-telemetry/tests/otlp_failure.rs::traces_500_does_not_block_others`、`::timeout_is_configurable`（设 200 ms，挂起端点在 400 ms 内返回失败）与 `::retry_at_most_once`（手写 TCP collector 记录请求次数 = 2；不用 wiremock）。
- 通过：退出码 0；断言 metrics/logs 请求各 1 次、traces 请求 2 次、错误文本含信号名与状态码/超时；总耗时 < 5 s（仅作挂死保护，不作语义判据）；超时行断言错误为 timeout 变体。

**WP19-AC08 取消语义（负例：会话取消）**
- 场景：当导出循环收到 `CancellationToken` 取消时，则 2 s 内退出，不 panic、不写坏队列；已成功批次不重复发送，未发送批次按 D4 计 `reason="cancelled"`。
- 验证：`crates/kiana-session/tests/telemetry_export_loop.rs::cancel_stops_exporter`（在 `common::run` 的 `LocalSet` 内 `spawn_local` 导出任务；取消后 `tokio::time::timeout(Duration::from_secs(2), join)` 断言未超时）。
- 通过：退出码 0；取消后无新请求（collector 计数不再增长）；无 `panic` 输出。

**WP19-AC09 内容采集默认关闭（隐私负例）**
- 场景：当 `telemetry.contentCapture` 与 `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` 都未设置（默认）时，则任何消息体、工具输出、文件内容都不出现在 span/log 属性中；显式设为 `true` 时才有，且单字段截断到 `telemetry.contentCaptureMaxChars`（默认 4096）；既有 env 变量仍可单独打开（env > settings）。
- 验证：`crates/kiana-telemetry/tests/content_capture.rs::off_by_default`（产出一次带 8 KiB 输出的 turn，序列化全部 span，断言 8 KiB 子串不出现）、`::on_truncates`（断言属性长度 ≤ 4096 且含 `truncated=true`）、`::legacy_env_still_enables`（只设 env、不设 settings 时开启）。
- 通过：退出码 0；off 用例命中 0；on 用例截断与标记均成立；legacy env 用例开启。

**WP19-AC10 日志桥默认关闭、开启后关联 trace（负例：既有日志文件不变）**
- 场景：当 `telemetry.logs.bridge=false`（默认）时，则日志文件字节与旧实现完全一致、logs 端点收不到日志；当为 `true` 时，每条日志成为 LogRecord，severity 映射正确，若在 span 内则携带 `trace_id`/`span_id`。
- 验证：`crates/kiana-config/tests/logging_sink.rs::default_no_sink`（`LogSink` trait 与 `RollingLog` 都在 `kiana-config/src/logging.rs`，测试留在 config）+ `crates/kiana-session/tests/log_bridge.rs::bridge_emits_records_with_trace_context`（insta 快照 LogRecord 字段）。桥接实现新增 `crates/kiana-session/src/logging_bridge.rs`：只有 `kiana-session` 同时依赖 `kiana-config`（`LogSink`）与 `kiana-agent-core`（`SessionTelemetry`），`kiana-agent-core` 没有 kiana-config 依赖，测试不能放那里。
- 通过：退出码 0；默认路径下 `LogSink` 为 `None` 且 `RollingLog` 写入字节与 fixture 一致；桥接记录 severity 数值符合 OTel（ERROR=17/WARN=13/INFO=9/DEBUG=5）。

**WP19-AC11 离线与未配置（兼容/负例）**
- 场景：当 `--offline` / `KIANA_OFFLINE` 为真时，则 OTLP 与版本检查都不发起任何网络请求；当 endpoint 未配置（无 env 且 settings 未设）时，默认行为与现状一致（默认 `http://localhost:4318`）；连接失败不中断会话（现状是静默忽略），只写入 `telemetry.lastError` 并停止该信号的后续导出（见 AC15）。
- 验证：`crates/kiana-telemetry/tests/offline.rs::no_requests_when_offline`（手写 collector 请求计数 0）、`::default_endpoint_when_unconfigured`（断言三个信号解析结果的 endpoint/protocol/timeout_ms/headers 与 `OtlpConfig::default()` 对应字段逐个相等；不引用尚不存在的 `exporter_config__default.snap`）、`crates/kiana-core/tests/version_check.rs::offline_skips`、`crates/kiana-coding-agent/tests/ops_status.rs::disabled_reason_offline`。
- 通过：四条退出码 0；collector 请求计数 = 0；`disabledReason == "offline"`（在 coding-agent 的 ops_status 测试里断言，不在 kiana-telemetry 里跨 crate 引用）。

### B. 成本 / 用量 / 状态数据提供者

**WP19-AC12 `CostSummary` JSON 契约**
- 场景：给定一个包含 2 个模型、3 次 API 调用、2 次 edit 的会话，当生成 `CostSummary` 时，则输出含 `totalCostUsd`、`apiDurationMs`、`wallDurationMs`、`linesAdded`、`linesRemoved`、`models[]{model,costUsd,tokens}`，键序固定、数字格式稳定。
- 验证：`crates/kiana-session-core/tests/cost_summary.rs::json_contract`（insta `cost_summary__json.snap`；本 WP 给 `kiana-session-core` 增加 dev-only insta）+ `::totals_match_session_stats`（与 `SessionStats`/`get_usage_cost_breakdown` 对账）。
- 通过：退出码 0；快照无 diff；对账断言 `totalCostUsd == stats.cost` 且 `apiDurationMs == Σ AssistantMessage.duration_ms`。

**WP19-AC13 增删行数只从工具证据推导**
- 场景：当会话里有 edit（`details.patch`）与 write 工具时，则 `linesAdded/linesRemoved` 等于各 `patch` 中 `+`/`-` 行数之和（排除 `+++`/`---` 头）；截断或无 patch 的工具贡献 0 并记 `linesUnknownTools`。
- 验证：`crates/kiana-session-core/tests/cost_summary_lines.rs::counts_plus_minus`（fixture 从 `crates/kiana-tools/src/edit.rs:569-577` 的真实 details 形状构造）+ `::missing_patch_is_unknown`。
- 通过：退出码 0；计数与手工标注 fixture 完全相等；`linesUnknownTools` 精确等于缺 patch 的调用数。

**WP19-AC14 `UsageSummary` 与既有 `/cost` 数字一致**
- 场景：当对同一会话生成 `UsageSummary` 时，则 token、per-model 成本、cache 浪费、预算余量与现有 `/cost` 处理器（`crates/kiana-interactive/src/interactive_mode/commands/session.rs:267-315`，成本行由抽出的 `format_cost_lines` 生成）展示的数字一致。
- 验证：分两层——`kiana-session-core` 不能依赖 `kiana-interactive`（依赖边相反），且 `handle_session_command` 是 `pub(crate)`，不能跨 crate 调用：(1) `crates/kiana-session-core/tests/usage_summary.rs::matches_cost_helpers`（`cacheWasteCost`/per-model 成本与 `compute_cache_waste`、`get_usage_cost_breakdown` 逐位对账；insta `usage_summary__json.snap`，需 session-core 的 dev-only insta）；(2) `crates/kiana-interactive/tests/usage_command.rs::cost_command_uses_usage_summary`（把 `commands/session.rs:267-315` 的成本行拼装抽成 `pub(crate) fn format_cost_lines(&UsageSummary) -> Vec<String>`，纯函数、无主题，`/cost` 用 `fg(ThemeColor::Dim, line)` 渲染；测试用手写 `strip_ansi`（约 20 行状态机，不新增依赖）比较 `/cost` 输出与 `format_cost_lines` 的行序列；需 interactive 的 dev-only insta）。
- 通过：两测试退出码 0；`cacheWasteCost` 与 `compute_cache_waste` 返回值逐位相等；`/cost` 的行序列与 `format_cost_lines` 逐行相等且快照无 diff。

**WP19-AC15 `OpsStatusSnapshot` 是 `/status` 与 statusLine 的唯一数据源**
- 场景：当请求状态快照时，则输出 `version`、`installMethod`、`telemetry{enabled,lastExportAt,lastError,disabledReason}`、`updates{latestVersion,lastCheckedAt,dismissedVersion,status}`、`paths{agentDir,logPath,sessionsDir}`、`configFingerprint`、`sessionId`，且任何字段缺失都用 `null` 而不是省略（键集合固定）。
- 验证：`crates/kiana-coding-agent/tests/ops_status.rs::snapshot_contract`（insta `ops_status__json.snap`）+ `::null_fields_present`。
- 通过：退出码 0；快照键集合逐字节固定；`configFingerprint` 与 `ConfigLayers::fingerprint`（`crates/kiana-config/src/settings/layers.rs:618`）一致。

### C. 版本检查、提示与 doctor

**WP19-AC16 `version.json` 缓存：20 h 内不重复请求、损坏可恢复（负例）**
- 场景：当首次检查成功时，则写入 `<agentDir>/version.json`（temp+rename）；20 h 内再次启动不发起网络请求；文件损坏/缺 `schemaVersion`/时间不可解析时视为无缓存并重建，不崩溃。
- 验证：`crates/kiana-core/tests/version_cache.rs::cached_within_ttl`（wiremock `received_requests().len() == 1`；`kiana-core` 的 dev-deps 已有 wiremock）、`::stale_refreshes`（21 h 后 `received_requests().len() == 2`）、`::corrupt_file_rebuilt`（写入半截 JSON 后断言重建且旧文件备份为 `.bak`）。
- 通过：三条退出码 0；请求计数精确等于断言；重建后 `latestVersion` 正确且无 panic。

**WP19-AC17 跳过条件矩阵与 `"0"` 语义修正（负例）**
- 场景：当 `KIANA_OFFLINE=1`、`KIANA_SKIP_VERSION_CHECK` 为 `1/true/yes/on`（大小写不敏感、可带空白）、或 source build 时，则不检查；当 `KIANA_SKIP_VERSION_CHECK=0/false` 且非离线时，则**照常检查**；`KIANA_OFFLINE=0` 仍视为离线（保持现状语义）；当 API base 未配置时，则静默跳过并在快照里标 `unconfigured`。
- 验证：`crates/kiana-core/tests/version_check.rs::skip_matrix`（表驱动 11 行，判据是 wiremock `received_requests().len()`）+ `::zero_does_not_skip`（回归 `KIANA_SKIP_VERSION_CHECK=0` 现状缺陷）。
- 通过：退出码 0；矩阵每行期望计数与实测相等；`KIANA_SKIP_VERSION_CHECK=0` 行计数 = 1，`KIANA_OFFLINE=0` 行计数 = 0；未知值（`maybe`）按非 truthy 处理（计数 = 1）。

**WP19-AC18 版本比较与三选项提示状态机**
- 场景：当最新版本为 `1.2.10`、当前 `1.2.9` 时，则提示可用；选择 Update now → 执行 `UpdateAction`；Not now → 本次忽略且下次启动仍提示；Don't remind → 写 `dismissedVersion=1.2.10`，同版本不再提示，出现 `1.2.11` 再提示。版本白名单：`1.2.3`、`1.2.3-beta.1`、`v1.2.3`（单个小写前导 v 允许）、`1.2.3-beta.1+build.5`（build 忽略）合法；`1.2`、`1.2.3.4`、`V1.2.3`、`=1.2.3`、`1.2.3; rm -rf /`、空串非法且不提示。`v1.2.3` 可以参与比较，但交给 `UpdateAction`/托管安装前必须先归一化为 `1.2.3`：`MANAGED_RELEASE_VERSION_RE`（`package_manager_cli.rs:238`，测试 `:3002` 断言它不匹配 `v1.2.3`）不接受前导 `v`。
- 验证：`crates/kiana-core/tests/update_versions.rs::is_newer_matrix`（含 prerelease：`1.2.3-beta < 1.2.3`，并覆盖上表每个合法/非法串）+ `::normalizes_v_prefix`（`v1.2.3` 归一化为 `1.2.3`，且归一化结果满足 `MANAGED_RELEASE_VERSION_RE`）+ `crates/kiana-interactive/tests/update_prompt.rs::three_outcomes`（insta 快照 `update_prompt__outcomes.snap`；需 interactive 的 dev-only insta）；状态机是 `crates/kiana-core/src/updates.rs` 的纯函数，TUI 只做渲染。
- 通过：退出码 0；状态迁移快照无 diff；`dismissedVersion` 断言写入并与 `version.json` 内容一致。

**WP19-AC19 安装方式 → `UpdateAction` 映射，且命令不可注入**
- 场景：当安装方式为 Standalone/Npm/Bun/Pnpm/VitePlus/Brew/Other 时，则各产出预期命令；版本号必须是 D9 白名单通过的字符串并去掉前导 `v`（`MANAGED_RELEASE_VERSION_RE` 不接受 `v1.2.3`，见 AC18），恶意版本（`1.2.3; rm -rf /`）被拒绝。
- 验证：`crates/kiana-coding-agent/tests/update_action.rs::matrix`（insta `update_action__matrix.snap`）+ `::rejects_unsafe_version`。
- 通过：退出码 0；快照无 diff；恶意版本返回 `Err` 且不生成任何命令字符串。

**WP19-AC20 doctor `updates` 检查（负例：网络失败不得 Fail）**
- 场景：当网络正常且有新版本时，则 `updates.status=Ok` 且 detail 含当前/最新版本；网络失败或超时时 `Warn` 并含错误摘要（同 codex 的降级语义：更新新鲜度不得掩盖更直接的安装/配置错误）；安装目录不可写时 `Fail` 并给 hint——不可写用 `classify(&UpdateProbe)` 的 `install_writable: Err(PermissionDenied)` 输入覆盖，不探测 uid、不要求 root，也不引入 `libc`；`telemetry` check 由 `OpsStatusSnapshot.telemetry` 派生（enabled 且无 lastError → Ok；disabledReason 非空 → Warn；lastError 非空 → Warn）。
- 验证：实现拆成 `probe_updates()`（读 settings/版本缓存并复用 WP19-AC17 的跳过矩阵）与 `classify(&UpdateProbe) -> Check`（纯函数），`telemetry` check 同样由纯函数 `classify_telemetry(&OpsStatusSnapshot) -> Check` 产出；`crates/kiana-coding-agent/tests/doctor_updates.rs::classify_matrix`（Ok/Warn/Fail 三态 + 快照 `doctor_updates__classify.snap`）、`::network_error_is_warn`（`set_latest_version_url_for_tests` 指向 wiremock 500；该覆盖是进程级全局，本文件用 `TEST_LOCK` 串行）、`::telemetry_check_status`、`::check_order_and_count`。
- 通过：退出码 0；`classify_matrix` 的 `CheckStatus` 与期望逐项相等；`collect_checks`（`doctor.rs:1210`）返回的 name 序列精确等于 13 项 `["version","terminal","settings.global","settings.project","models","auth","session_dir","disk","sandbox","crashes","logging","updates","telemetry"]`（新项追加在 `logging` 之后；只对纯函数结果与 name 序列做 `assert_eq!`，不对含动态 detail 的整表做快照）；其余 11 项的名称与顺序不变。

### D. 自更新与分发安装

**WP19-AC21 `kiana update --self` 的 JSON 与退出码矩阵（headless 契约）**
- 场景：当以 `--check`/`--yes`/`--dry-run`/`--json` 组合运行 `kiana update --self` 时，则输出固定 schema 的 JSON；退出码：0 = 已是最新或更新成功，10 = `--check` 发现可用更新，1 = 失败（下载/校验/替换）。这组 flag 是**追加**在今天已有的 `update --self` 上（现状见 §8）：只要出现 `--install-root` 或 `--manifest` 就走独立二进制分支；没有它们且安装方式为托管 npm 时，`update --self` 保持现有行为与 0/1 退出码，新增 flag 在该分支上报错并退出 1（不做半套）；`--check` 与 `--yes`、`--dry-run` 与 `--yes` 同时出现归入既有 `conflicting_options` 一类（`parse_package_command`），退出码 1。`--json` 不是全局 flag，package 分支在 `parse_args`（`app.rs:363`）之前就返回（`app.rs:315-327`），不与 `parse_args` 冲突。
- 验证：`crates/kiana-coding-agent/tests/self_update.rs::exit_code_matrix`（6 种组合：`--check`、`--check --json`、`--yes`、`--yes --json`、`--dry-run`、`--dry-run --json`；每个用例都传 `--install-root <tempdir>` 与 `--manifest <file://fixture>`，`--json` 输出快照 `self_update__check.snap`）+ 既有回归：`cargo nextest run -p kiana-coding-agent -E 'test(package_command_paths)'` 全部 40 例保持绿（含 18 处 `update --self`）。
- 通过：退出码与矩阵逐项相等；JSON 键集合固定且经 `kiana_json`；`--dry-run` 不改变磁盘（替换前后目录树 hash 相同）；托管 npm 路径的退出码仍为 0/1（不出现 10），未知 flag 诊断文案与顺序不变。

**WP19-AC22 SHA256SUMS 强校验（负例：篡改）**
- 场景：当下载的归档与 `SHA256SUMS` 不匹配时，则中止安装、保留旧二进制、退出码 1，错误含 expected/actual；当 `SHA256SUMS` 缺失或没有当前平台条目时，同样中止（不降级为「跳过校验」）。
- 验证：`crates/kiana-coding-agent/tests/self_update_install.rs::checksum_mismatch_keeps_old`、`::missing_sums_aborts`、`::sums_without_platform_aborts`。
- 通过：三测试退出码 0；替换后 `current/bin/kiana --version` 仍为旧版本；错误文本含两个 64 位 hex。

**WP19-AC23 原子替换与失败恢复（负例：运行中/中途失败）**
- 场景：当目标二进制正在运行（ETXTBSY）时，则走 rename→`.old`→copy→chmod 0755→成功后删除 `.old`；当 copy 中途失败时，旧二进制恢复且可执行；当解包遇 `../` 路径时拒绝（zip-slip）。
- 验证：`crates/kiana-coding-agent/tests/self_update_install.rs::replace_running_binary`（`#[cfg(unix)]`：把 `/bin/sleep` 复制为 `<tmp>/bin/kiana`，spawn 它 `sleep 30` 保持运行，再替换同一路径；断言返回 Ok、文件内容已更新、子进程仍存活）、`::copy_failure_restores`（`self_update::install` 暴露 `#[doc(hidden)] pub fn replace_binary_with_hook(src, dst, before_copy: impl FnOnce() -> io::Result<()>)`，正常路径传 no-op，测试传返回 `io::Error::other("injected")` 的闭包）、`::copy_permission_denied_restores`（同一 hook 返回 `io::ErrorKind::PermissionDenied`，任意 uid 下结果一致，不做 uid 探测）、`::rejects_path_traversal`（预扫描 `tar -tf` 的条目列表，发现绝对路径或 `..` 即拒绝）。
- 通过：退出码 0；替换后仍在运行的子进程正常结束；恢复后目标文件 sha256 等于原值；恶意归档被拒绝且目标目录无 `../` 产物。

**WP19-AC24 锁与并发（负例：两个更新同时开始）**
- 场景：当两个进程同时执行 `update --self` 时，则后到者得到 `status="in_progress"`（锁被占）、不下载/不替换、退出码 0，归档只下载一次；当持锁进程被 `kill -9`（SIGKILL）时，Unix 的 `flock` 由内核随 fd 关闭自动释放，下一次尝试立即成功（不存在 stale 等待，也没有按 mtime 判定的锁过期设置）；仅非 Unix 的 `create_new` 回退会留下 `<installRoot>/install.exclusive`（`install.lock` 的 `Path::with_extension("exclusive")` 形态，`file_lock.rs:74`），由 `self_update` 按 mtime 10 min 清理（纯函数可测），`FileLock` 本身不改；崩溃遗留的 `.old` 在下次启动被清理。
- 验证：`crates/kiana-coding-agent/tests/self_update_lock.rs::second_process_is_in_progress`（父测试进程用 `kiana_core::file_lock::FileLock::try_acquire_exclusive(<installRoot>/install.lock)` 持锁，子进程 `env!("CARGO_BIN_EXE_kiana") update --self --yes --install-root <tmp> --manifest <file://…> --json` 必须报 `in_progress`、退出码 0、零下载）、`::concurrent_updates_download_once`（wiremock 的归档响应 `set_delay(2s)`；先 spawn 子进程 A，轮询 `received_requests` 直到 A 的 manifest 请求到达，再 spawn B；断言归档请求计数 == 1 且 `releases/` 下只有一个版本）、`::sigkill_releases_flock`（wiremock 归档响应挂起 60 s；子进程 A 在下载中持锁，父进程轮询到归档请求后 `child.kill()` 发 SIGKILL，随后 `try_acquire_exclusive` 必须立即返回 `Some`；Unix 断言无 `.exclusive` 残留）、`::non_unix_stale_exclusive_cleaned`（对 `is_stale_exclusive(modified, now, 10 min)` 纯函数与清理 helper 测边界，任何平台可跑；断言被清理的路径是 `install.exclusive`，`install.lock` 本身不动）、`::leftover_old_cleaned`。
- 通过：退出码 0；in_progress 用例的归档下载计数 = 0；并发用例归档下载计数 = 1 且安装树只有 1 个 release；SIGKILL 后无需等待即可持锁；`.old` 被删除。

**WP19-AC25 staged 布局与 prune**
- 场景：当从 1.0.0 升级到 1.0.1 时，则出现 `releases/1.0.0`、`releases/1.0.1`，`current` 指向 1.0.1，`current/bin/kiana --version` 为 1.0.1；prune 保留 `current` 指向的 release + 最近 1 个旧 release；删除失败（Windows 文件占用/权限）只记 Warn，不失败、不破坏 `current`（Unix 允许删除正在运行的二进制，因此不以「运行中」为判据）。
- 验证：`crates/kiana-coding-agent/tests/self_update_layout.rs::layout_and_current`、`::prune_keeps_current_and_one`、`::prune_failure_is_warn`（用 `#[doc(hidden)] pub fn prune_releases_with_hook(root, keep, remove_dir: impl Fn(&Path) -> io::Result<()>)` 注入返回 `PermissionDenied` 的闭包，断言退出码 0、只记 Warn、`current/bin/kiana --version` 仍可执行）。
- 通过：退出码 0；目录清单与快照一致；prune 后恰好剩 2 个 release 且 `current/bin/kiana --version` 仍为 1.0.1。

**WP19-AC26 `scripts/install.sh` 本地 manifest 端到端（bash 测试）**
- 场景：当以 `file://` fixture（`kiana-0.0.1-fixture-linux-x86_64.tar.gz` + 预生成 `SHA256SUMS`，资产名取自 `release.yml:73-93` 的 `kiana-<tag>-<platform>` 规则；归档内是可执行的 shell 脚本 `kiana`，不依赖编译产物）在临时目录安装时，则产出 staged 布局与 `current`，`current/bin/kiana --version` 输出 fixture 版本；重复执行幂等（目标树字节不变、退出码 0）；指定不存在的版本时退出码非 0 且不写任何文件。
- 验证：`crates/kiana-coding-agent/tests/install_scripts.rs::install_sh_local_manifest`（`#[cfg(unix)]`；`Command::new("bash")` 跑 `env!("CARGO_MANIFEST_DIR")/../../scripts/install.sh` 加 `--version 0.0.1`（`--version` 由 S12 定义），env `KIANA_INSTALL_BASE_URL=file://<fixtures>`、`KIANA_INSTALL_ROOT=<tempdir>`）、`::install_sh_idempotent`、`::install_sh_unknown_version_fails_clean`、`::install_sh_uncreatable_prefix_fails_clean`（`KIANA_INSTALL_ROOT=<tempdir>/regular-file/sub`，父路径是普通文件 → `mkdir` 必然失败，root 用户也一样；退出码非 0 且不写文件）；fixture 在 `crates/kiana-coding-agent/tests/fixtures/install/`，`SHA256SUMS` 随归档一并提交（不在测试里现算）。
- 通过：四条退出码 0；`install_sh_idempotent` 第二次运行前后目标目录树的递归 sha256（按相对路径排序，含文件内容）相同且无新增临时文件；不可创建前缀失败后目标目录内普通文件数 = 0。

**WP19-AC27 `scripts/install.ps1` 静态契约**
- 场景：当检查 Windows 安装脚本时，则脚本包含 SHA256 校验、`install.lock`、`Expand-Archive`、版本白名单、`releases\<version>` + `current` 布局，且 PowerShell 语法可解析（有 pwsh 的环境）。
- 验证：`crates/kiana-coding-agent/tests/install_scripts.rs::powershell_tokens`（读取文件断言 6 个必需 token：`SHA256`、`install.lock`、`Expand-Archive`、`releases`、`current`、版本白名单正则）；`::powershell_parses` 标 `#[ignore]`（`pwsh -NoProfile -Command "[System.Management.Automation.Language.Parser]::ParseFile(...)"`），不进主门禁，CI 的 windows job 用 `cargo nextest run -p kiana-coding-agent --run-ignored only -E 'test(powershell_parses)'` 必跑。
- 通过：token 测试退出码 0 且 6 个 token 全部命中；`--run-ignored only` 的解析测试在 windows job 退出码 0（记录在 CI 日志）；非 Windows 本地不跑该测试不算失败。

**WP19-AC28 发布工件与 CHANGELOG 打包**
- 场景：当运行 `python3 scripts/check_release_artifacts.py <fixture-dist>` 时，则校验四平台归档名（`kiana-<tag>-linux-x86_64.tar.gz`、`kiana-<tag>-macos-{aarch64,x86_64}.tar.gz`、`kiana-<tag>-windows-x86_64.zip`）、`SHA256SUMS` 格式与内容、每个归档内含 `CHANGELOG.md`；`sha256sum -c` 全通过；发布工作流新增了 CHANGELOG 打包步骤；`docs/release/release-process.md` 的「未实现：自更新闭环」章节改为已实现路径并标注签名前置。
- 验证：新增 `scripts/check_release_artifacts.py`（S13 自写）与 `crates/kiana-coding-agent/tests/release_artifacts.rs::manifest_matches_workflow`（纯文本解析 `.github/workflows/release.yml`，断言四个平台资产名、`sha256sum` 步骤、`CHANGELOG.md` 打包步骤存在）、`::fixture_dist_passes`（在 `tests/fixtures/dist/` 上跑脚本，退出码 0）、`::missing_changelog_fails`（去掉 CHANGELOG 的 fixture 退出码非 0）、`::release_doc_updated`（读取 `docs/release/release-process.md`，断言不含 `## 7. 未实现：自更新闭环` 且含 `## 7. 自更新闭环`）。
- 通过：四个测试退出码 0；fixture 上 `sha256sum -c SHA256SUMS` 退出码 0；文档字符串断言命中/不命中与期望一致（不使用 `git diff --stat` 人工确认）。

**WP19-AC29 安装遥测触发与 CHANGELOG 解耦，且尊重开关（负例）**
- 场景：当首次安装（无 `CHANGELOG.md`）时，则仍触发一次 `api/report-install?version=` 并写本地 stamp `<agentDir>/.install-telemetry-sent`（内容为版本）；第二次启动不再触发；当 `enableInstallTelemetry=false`、`KIANA_OFFLINE` 或 `KIANA_API_BASE_URL` 未配置时，则不触发且不写 stamp；失败静默不打断启动。
- 验证：`crates/kiana-coding-agent/tests/install_telemetry.rs::triggers_without_changelog`（wiremock `received_requests().len() == 1`）、`::second_start_is_silent`（同一目录再启动一次，`received_requests().len()` 仍为 1）、`::disabled_env_and_flag`（三种条件各 0 且无 stamp）、`::failure_is_silent`（500 响应，启动成功且不写 stamp）。
- 通过：退出码 0；计数与期望精确相等；stamp 只在成功触发后写入；`/status` 的 `telemetry.disabledReason` 与条件对应。

### E. `/stats` 与 `/release-notes`

**WP19-AC30 `/stats` 文本输出与命令注册**
- 场景：给定 fixture sessions 目录（3 个会话、跨 2 天、2 个模型、含 1 个损坏 jsonl 与 1 个未知 entry），当执行 `/stats` 时，则输出日活消息数、模型 token、连续天数、会话数；损坏文件跳过并计 `skippedFiles`；命令出现在内建表且有帮助文本。
- 验证：`crates/kiana-interactive/tests/stats_command.rs::text_output`（insta `stats_command__text.snap`；需 interactive 的 dev-only insta）+ `crates/kiana-core/tests/slash_commands.rs::stats_registered`；既有表测试实际名为 `builtin_table_matches_the_ts_golden_fixture`（`crates/kiana-core/tests/slash_commands.rs:20`，fixture `crates/kiana-core/tests/fixtures/builtin_slash_commands.json`，`:23` 的 `expected.len() == 25`），本 WP 把 fixture 更新到 27 项（`stats`/`release-notes` 插在 `session` 的 `diff` 之后，顺序即 UI 顺序）并把长度断言改为 27（测试名不变）。同一改动必须同步 `crates/kiana-core/src/slash_commands.rs` 的五处「25」：模块文档 `:1`、`:12`（`:12-14` 的「24 项来自 TS + 差异原生」措辞随之调整）、`:32`、`:103`，以及模块内测试 `:183` `table_has_the_25_builtin_entries_in_order`（它逐项列出 25 个名字，必须插两项，测试名同时去掉「25」）；已 grep 全仓库，无其它引用，改名安全。
- 通过：退出码 0；文本快照无 diff；`skippedFiles == 1`；`BUILTIN_SLASH_COMMANDS` 长度与 fixture 一致。

**WP19-AC31 `/stats --json` 与 `kiana stats --json` 同字节，日期过滤生效**
- 场景：当同一数据分别从 TUI 与 headless 取 `--json` 时，则两份输出逐字节相同；`--since/--until` 过滤只统计区间内会话；区间非法（`since > until`）退出码 2 且输出错误 JSON。退出码 2 由库层返回 `Err(CliExit { code: 2 })`（`crates/kiana-coding-agent/src/cli/setup.rs:51`），由二进制入口统一 `std::process::exit`——不在库代码里直接退出，也不用 `panic`。
- 验证：三层：(1) `crates/kiana-interactive/tests/stats_command.rs::json_same_as_encoder`（TUI `/stats --json` 字节 == `kiana_session_core::stats::report_to_json(&report)`）+ `::date_filter`（fixture 日期边界）+ `::invalid_range_exit_2`；(2) `crates/kiana-coding-agent/tests/stats_json.rs::json_same_as_tui`（`env!("CARGO_BIN_EXE_kiana") stats --json` 子进程 stdout 字节 == 同一 fixture 的 `report_to_json`；跨进程测试必须放 coding-agent，`kiana-interactive` 的测试拿不到 `CARGO_BIN_EXE_kiana`）；(3) 子命令解析与分派：`stats` 不是 package/config 子命令（`handle_package_command` 对它返回 `NOT_HANDLED`，`package_manager_cli.rs:2272`；`handle_config_command` 只认 `config`），因此要在 `app.rs` 新增 `handle_stats_command` 分支（参照 `:228-235` 的 doctor 早返回与 `:315/:329` 的 package/config 调用点），否则 `kiana stats --json` 会被当成普通 prompt 进入 TUI。
- 通过：退出码 0；字节相等；过滤后的 session 数与手工标注一致；非法区间退出码 = 2 且 JSON 含 `error.code="invalid_range"`。

**WP19-AC32 stats-cache 迁移、回滚与损坏恢复（兼容/负例）**
- 场景：`stats-cache.json` 当前只有 `schemaVersion: 1`。当文件缺 `schemaVersion` 或为 `schemaVersion: 0`（早期开发格式 fixture）时，则备份为 `<path>.bak` 并全量重建（不迁移）；当 `schemaVersion: 1` 但缺可选字段时，则迁移补齐，统计结果与「无缓存全量扫描」逐字段相等；当 `schemaVersion` 高于当前（如 2，未来版本写下的文件）时，则不读不写、报 `cache_future_version` 并按全量扫描输出；当缓存锁被占（另一个 `kiana stats` 正在写）或存在未过期的 `<agentDir>/stats-cache.exclusive` 残留时，则不阻塞、不等待：读旧缓存（可读时）或直接全量扫描，跳过本次缓存写入，结果正常输出、退出码 0，并在报告里标 `cache_locked`；`--no-cache` 不读写缓存。
- 验证：`crates/kiana-session-core/tests/stats_cache.rs::v1_partial_migrates_matches_full_scan`、`::v0_or_missing_version_backed_up_and_rebuilt`、`::future_version_not_destroyed`、`::no_cache_mode_touches_nothing`（前后目录 mtime/hash 不变）、`::lock_held_falls_back_to_scan`（父进程用 `FileLock::try_acquire_exclusive(<agentDir>/stats-cache.lock)` 持锁；扫描走 `spawn_local`，测试体包在 `tokio::task::LocalSet::new().run_until(...)` 里；调用方 1 s 内返回，结果等于全量扫描，缓存文件字节不变）。
- 通过：五条退出码 0；迁移后结果与全量扫描快照无 diff；`.bak` 内容等于迁移前字节；未来版本文件 hash 不变且输出 `cache_future_version`；持锁用例无阻塞、缓存文件未被改写。

**WP19-AC33 `/release-notes` 版本选择、缺失降级与 `--json`**
- 场景：当有本地 `CHANGELOG.md` 时，则默认显示当前版本条目，`all` 显示全部（最旧在前），指定不存在版本时明确提示且退出码 0；当无 CHANGELOG 时，则降级到 `LatestKianaRelease.note`（无 note 时给内置文案），不 panic。
- 验证：`crates/kiana-interactive/tests/release_notes_command.rs::current_and_all`（insta `release_notes__text.snap`）、`::missing_version_is_friendly`、`::json_contract`（insta `release_notes__json.snap`；需 interactive 的 dev-only insta）、`crates/kiana-core/tests/release_notes.rs::fallback_without_changelog`（纯断言；`kiana-core` 无 insta dev-dep，不放快照）。
- 通过：退出码 0；文本/JSON 快照无 diff；不存在版本提示含请求版本号；降级路径 `source="api_note"`。

**WP19-AC34 旧数据兼容矩阵（兼容例）**
- 场景：当依次加载「无 `stats-cache.json`」「无 `version.json`」「旧 settings（无 telemetry/updates 键）」「含 `Unknown` 变体的旧 session jsonl」时，则全部可读、行为有定义（跳过/重建/取默认），不 panic、不写坏文件。
- 验证：`crates/kiana-coding-agent/tests/compat_old_data.rs::matrix`（4 行，每行断言结果对象与磁盘副作用；必须放 coding-agent——它同时依赖 kiana-config/kiana-session-core/kiana-core，而 `kiana-session-core` 不能依赖 `kiana-config`，读不了 `Settings`/`SettingsInput`）+ 与 WP15 的 statusLine 联合用例 `crates/kiana-interactive/tests/status_line.rs::command_stdin_json`（WP15 未落地时该文件不存在，本 AC 记为 pending，由 WP15 落地后补跑；WP19 自己的 AC36 覆盖同样的键集合）。
- 通过：退出码 0；4 行结果均符合期望；`command_stdin_json` 无 diff（`includeOps` 默认 false）。

### F. 完成定义（DoD）

**WP19-AC35 全量门禁**
- 场景：当本 WP 全部切片合入后，则工作区构建与全量测试通过、无新增 clippy 警告、格式只校验不修改、文档同步。
- 验证：`cargo build -p kiana-env && cargo nextest run --workspace --profile ci`（已知时序 flake 重试两次，仍失败即失败）；`cargo clippy --workspace --all-targets`；`cargo fmt --check`（**只校验**）；文档：`ARCHITECTURE.md`（新 crate/模块；附录 A 登记三处 dev-only `insta` 与 `kiana-coding-agent` 的 `sha2` 直接边，**无新增版本、无 tar/zip crate**）、`docs/release/release-process.md`、`docs/guide/getting-started.md`（安装脚本与签名状态）、配置键参考（`telemetry.*`/`updates.*`/`statusLine.includeOps`；`StatusLineSettings` 由 WP15 在 `crates/kiana-config/src/settings/schema.rs` 定义，`includeOps` 由 WP19 追加并负责文档，默认 false）。
- 通过：全量测试 0 失败；clippy warning 数 ≤ 基线（命令 `cargo clippy --workspace --all-targets --message-format short 2>&1 | grep -c ': warning'`，基线在 `master` 上同命令记录；不使用 `git stash` 改动工作区）；`cargo fmt --check` 退出码 0；`git diff --name-only master...HEAD` 中 `ARCHITECTURE.md`、`docs/release/release-process.md`、`docs/guide/getting-started.md` 三行 grep 全部命中（不做人工 `git diff --stat` 审阅）。

**WP19-AC36 与 WP15 的联合边界**
- 场景：当 WP15 落地后，则 `/usage` `/cost` `/status` 与 statusLine 的既有 AC 全部保持绿色，只消费 WP19 的 provider；`statusLine.includeOps=true`（D14：WP19 在 WP15 的 `StatusLineSettings` 上追加，默认 false）时 payload 恰为既有键集合 + `ops`。
- 验证：`cargo nextest run -p kiana-interactive -E 'test(/status_line|usage_command|cost_command|status_command/)'`；新增 `crates/kiana-interactive/tests/status_line_ops.rs::ops_block_off_by_default` 与 `::ops_block_additive`；既有键集合以 WP15 的 `command_stdin_json`（WP15-AC20）为准。
- 通过：全部退出码 0；off 时 JSON 键集合逐键等于 `["model","provider","cwd","sessionId","contextUsedPercent"]`；on 时多且仅多 `ops`；`/cost` 的输出与 AC14 的 `format_cost_lines`/`UsageSummary` 对账一致。

---

## 任务切片

### S1 telemetry 设置命名空间 + per-signal exporter 解析（1.5 d）

- **目标**：`telemetry.*` 可配，三信号独立 endpoint/protocol/headers/timeout，env 优先级按 D2，非法配置只禁用对应信号。
- **抄**：`goose/crates/goose/src/otel/otlp.rs:205-276`（per-signal env 解析与优先级，最贴近）；`opentelemetry-rust/opentelemetry-otlp/src/exporter/http/mod.rs:762-795`（endpoint 路径语义）；`codex/codex-rs/otel/src/config.rs:15-134`（exporter/settings 类型与 header 脱敏）；现有 `crates/kiana-telemetry/src/otel/exporter.rs:91-115/154-330`（`OtlpConfig` 与两个 `from_env`）。
- **改**：新增 `crates/kiana-telemetry/src/otel/settings.rs`（`TelemetrySettings`/`OtlpSignalConfig`，不依赖 kiana-config）与 `exporter.rs` 的 `resolve_signal`；新增桥接 `crates/kiana-session/src/agent_session/telemetry_settings.rs`（合并后的 `Settings` → `TelemetrySettings` 纯函数，入参取自 `SettingsManager::get_settings()`，`settings/mod.rs:1348`）并在 `crates/kiana-session/src/agent_session/core_init.rs:278` 注入；`crates/kiana-config/src/settings/schema.rs` 给 `SettingsInput`（`:838`）与 `Settings`（`:913`）两个块都加 `telemetry`/`updates` 字段（D12）、把 `:829` 的 61 改为 63、更新 `:837-838`「只有 tests/config_schemas.rs 直接使用本类型」的注释；`crates/kiana-config/tests/config_schemas.rs` 的 `SettingsInput` 键表/61（`:776`）与 `Settings` 键表/59（`:785`）同步；`crates/kiana-telemetry/Cargo.toml` 增 dev-only insta（`kiana-session` 已有）。
- **AC**：AC01、AC02。
- **前置**：无（WP01 未落地时按 D12 走 `SettingsManager`）。

### S2 resource 属性 + OTLP JSON 走 `kiana_json`（1.5 d）

- **目标**：resource 键集合固定；三种信号的 HTTP JSON body 字节稳定；清除 `serde_json::to_vec`。
- **抄**：`codex/codex-rs/otel/src/provider.rs:448-478`（resource 集合）；Kiana `crates/kiana-json/src/js_object.rs:232/253`（`stringify`/`stringify_pretty`）。
- **改**：`crates/kiana-telemetry/src/otel/convert.rs:168-185`（`resource` 增 `service_version: &str` 参数）、`otel/exporter.rs:505/539/573`；`tests/otlp_export.rs:44` 的 collector 抽到 `tests/common/collector.rs`；新增守卫测试与快照测试。
- **AC**：AC03、AC04。
- **前置**：S1。

### S3 drain API + 周期导出去重（2 d）

- **目标**：`InMemoryTelemetryContext` 增加 drain；`SessionTelemetry::flush` 消费 drain；`interval` 驱动周期导出；teardown 只发剩余。
- **抄**：`codex/codex-rs/otel/src/provider.rs:109-208`（`shutdown`/`shutdown_with_timeout` 的收尾语义）。
- **改**：`crates/kiana-telemetry/src/memory.rs:554-760`（drain）、`crates/kiana-agent-core/src/session_telemetry.rs:970-1017`（`flush` 消费 drain；新增 `#[doc(hidden)] pub export_tick()`）、`crates/kiana-session/src/agent_session/core_init.rs`（订阅 `CancellationToken`）、`agent_session_runtime.rs:567/1187`；`crates/kiana-session/tests/common/mod.rs` 增 `pub mod telemetry;`，`telemetry_wiring.rs` 改用共享 collector。
- **AC**：AC05。
- **前置**：S1。

### S4 队列上限、丢弃计数、失败隔离、超时、取消、离线（2 d）

- **目标**：D4/D5 的全部负例行为；`--offline` 零请求。
- **抄**：`codex/codex-rs/otel/src/provider.rs:226-364`（无 exporter 清空/失败隔离思路）。
- **改**：`exporter.rs` 队列与重试；`metrics.rs` 增 `kiana.telemetry.dropped`；`agent_session_runtime.rs` 传入 `CancellationToken`；新增测试 `crates/kiana-telemetry/tests/{queue_bounds,otlp_failure,offline}.rs`、`crates/kiana-core/tests/version_check.rs::offline_skips`、`crates/kiana-coding-agent/tests/ops_status.rs`。
- **AC**：AC06、AC07、AC08、AC11。
- **前置**：S3。

### S5 内容采集开关 + 日志桥（1.5 d）

- **目标**：默认零内容外泄；`LogSink` opt-in 桥接。
- **抄**：现有 `crates/kiana-telemetry/src/capture.rs:5-13/17/27-38`、`session_telemetry.rs:942`（接线而非重写）；`codex` 的 `SpanAttributesProcessor`（`provider.rs:508-528`）只作属性过滤参考。
- **改**：`crates/kiana-config/src/logging.rs:350-430` 增 `LogSink`（trait + 全局注册）；新增 `crates/kiana-session/src/logging_bridge.rs`（实现 `LogSink`，把记录转 LogRecord → `SessionTelemetry::record_log`；只有 kiana-session 同时依赖 config 与 agent-core）；`capture.rs` 增 maxChars；`convert.rs` 增 LogRecord 构造；测试 `crates/kiana-config/tests/logging_sink.rs`、`crates/kiana-session/tests/log_bridge.rs`。
- **AC**：AC09、AC10。
- **前置**：S2。

### S6 `CostSummary` + 行数统计（1.5 d）

- **目标**：成本/时长/增删行稳定 JSON。
- **抄**：`ClaudeCode/src/cost-tracker.ts:143-152,177-244,250-323`（字段与文案骨架）。
- **改**：新增 `crates/kiana-session-core/src/cost_summary.rs`；消费 `usage_totals.rs:283`、`ai/types.rs:1027`；行数只按 `details.patch` 文本统计——`kiana-session-core` 不依赖 `kiana-tools`，`crates/kiana-tools/src/edit.rs:569-577` 只作为 fixture 的 details 形状参考，不产生代码依赖；`crates/kiana-session-core/Cargo.toml` 增 dev-only insta。
- **AC**：AC12、AC13。
- **前置**：无（可与 S1–S5 并行）。

### S7 `UsageSummary` + `OpsStatusSnapshot`（1 d）

- **目标**：WP15 需要的两个 provider 冻结。
- **抄**：`ClaudeCode/src/components/StatusLine.tsx:36-127`（字段来源清单，只取字段）；Kiana `footer_data_provider.rs:362-510`（现有状态拼装）。**自写**：`OpsStatusSnapshot` 的 JSON 契约与 null 字段规则（Kiana 特有，无上游对照）。
- **改**：新增 `crates/kiana-session-core/src/usage_summary.rs`、`crates/kiana-coding-agent/src/ops_status.rs`；把 `crates/kiana-interactive/src/interactive_mode/commands/session.rs:267-315` 的成本行拼装抽成 `pub(crate) fn format_cost_lines(&UsageSummary) -> Vec<String>`（`/cost` 仍负责着色）；测试 `crates/kiana-session-core/tests/usage_summary.rs`、`crates/kiana-interactive/tests/usage_command.rs`、`crates/kiana-coding-agent/tests/ops_status.rs`。
- **AC**：AC14、AC15。
- **前置**：S6（CostSummary 复用）。

### S8 版本检查缓存 + 跳过矩阵（1.5 d）

- **目标**：`version.json` 20 h 缓存、损坏恢复、`"0"` 语义修正、offline 全跳过。
- **抄**：`codex/codex-rs/tui/src/updates_cache.rs:9-51`、`updates.rs:74-152`、`update_versions.rs:2-58`。
- **改**：新增 `crates/kiana-core/src/updates.rs`；接 `changelog.rs:978-990`（新 helper 替换跳过判定；`:991` 原语义保留给 `KIANA_OFFLINE`）；`interactive_mode.rs:3359-3371` 改走新入口。
- **AC**：AC16、AC17。
- **前置**：S1（settings `updates.*`）。

### S9 提示三选项 + `UpdateAction` + doctor（2 d）

- **目标**：安装方式识别、动作映射、提示状态机、doctor 检查。
- **抄**：`codex/codex-rs/install-context/src/lib.rs:48-207`、`update_action.rs:10-90`、`update_prompt.rs:42-109`、`cli/src/doctor/updates.rs:53-94`。
- **改**：新增 `crates/kiana-coding-agent/src/install_context.rs`、`self_update/action.rs`、`crates/kiana-interactive/src/interactive_mode/update_prompt.rs`；`doctor.rs` 注册两个 check（追加在 `logging` 之后）并拆出 `probe_updates()`/`classify(&UpdateProbe)`/`classify_telemetry(&OpsStatusSnapshot)` 纯函数；替换 `render.rs:1464-1483` 的通知路径为三选项状态机；测试 `crates/kiana-coding-agent/tests/{doctor_updates,update_action}.rs`、`crates/kiana-interactive/tests/update_prompt.rs`。
- **AC**：AC18、AC19、AC20。
- **前置**：S8。

### S10 `kiana update --self` 核心：manifest、SHA256、替换、回滚（2 d）

- **目标**：单机自更新闭环，任何失败保留旧二进制。
- **抄**：`goose/crates/goose-cli/src/commands/update.rs:82-111,404-612`（sha256、zip-slip、`replace_binary`）。
- **改**：新增 `crates/kiana-coding-agent/src/self_update/{mod,install}.rs`；扩展既有 `update --self`：flag 解析与冲突规则加在 `package_manager_cli.rs::parse_package_command`（`:1198`，`--self` 在 `:1244`），独立二进制分支在 `app.rs` 的 package 分派处（`:315`，与 `:329` 的 config 分派同款）决定，托管 npm 路径行为不变；新增 `--install-root <path>`（默认由 `current_exe()` 推断）、`--manifest <path|file://|http://>`；`crates/kiana-coding-agent/Cargo.toml` 增加直接依赖边 `sha2 = { workspace = true }`（版本沿用 pin，登记为「新增边」）；归档解压调用外部 `tar`（`tar -tf` 预扫描 + `tar -xf`，先例 `crates/kiana-core/src/tools_manager.rs:65-69`），不引入 tar/zip crate；`replace_binary_with_hook`/`prune_releases_with_hook` 作为 `#[doc(hidden)] pub` 注入点；测试 `crates/kiana-coding-agent/tests/{self_update,self_update_install}.rs`。
- **AC**：AC21、AC22、AC23。
- **前置**：S9（action/install method）。

### S11 锁、并发、staged 布局与 prune（1.5 d）

- **目标**：`install.lock` + `FileLock`（Unix flock：内核随进程退出/被杀释放，无 stale 锁；非 Unix 的 `install.exclusive` 残留由 `self_update` 按 mtime 10 min 清理，`FileLock` 不改）、`releases/<version>` + `current`、prune（保留 current + 最近 1 个旧 release）。
- **抄**：`codex/scripts/install/install.sh:688-753,858-1010,1230-1270`（锁与 release 目录语义）；`ClaudeCode/src/utils/autoUpdater.ts:168-317`（权限与锁竞争返回 `in_progress`）。
- **改**：`self_update/mod.rs`（锁、staged 布局、`current`、prune）；复用 `crates/kiana-core/src/file_lock.rs:25-101`（`try_acquire_exclusive` 返回 `io::Result<Option<Self>>`，非 Unix 实际落盘为 `<stem>.exclusive`，`:74`；崩溃残留由本切片清理，见 AC24）；与 `package_manager_cli.rs:801/844` 的 `update.lock` 路径语义对齐（同一 root 下互斥）；测试 `crates/kiana-coding-agent/tests/{self_update_lock,self_update_layout}.rs`。
- **AC**：AC24、AC25。
- **前置**：S10。

### S12 `scripts/install.sh` + `scripts/install.ps1`（2 d）

- **目标**：两平台安装器端到端；本地 fixture 可测。
- **抄**：`codex/scripts/install/install.sh:53-70,115-210,211-556,1133-1270,1352`、`install.ps1`（1266 行全文件）；`goose/download_cli.sh`、`goose/download_cli.ps1` 的依赖检查与错误文案。**自写**：资产名统一为 `release.yml` 的 `kiana-<tag>-<platform>` 四平台标签（而不是 codex 的 target triple）。
- **改**：新增两个脚本与 `crates/kiana-coding-agent/tests/fixtures/install/`（含归档与预生成 `SHA256SUMS`）、`tests/install_scripts.rs`；`install.sh` 增加 `--version <tag>`（AC26 依赖）、`KIANA_INSTALL_ROOT`、`KIANA_INSTALL_BASE_URL`（支持 `file://`）；错误路径不留半成品。
- **AC**：AC26、AC27。
- **前置**：S11（布局冻结）。

### S13 发布工件、CHANGELOG 打包、安装遥测解耦、文档（1.5 d）

- **目标**：发布清单与自更新一致；安装遥测不再依赖 CHANGELOG；release 文档更新。
- **抄**：`ClaudeCode/src/utils/releaseNotes.ts:37-119`（缓存与拉取）；现有 `changelog.rs:181/408/543` 与 `interactive_mode.rs:3614-3669`；**自写**：`scripts/check_release_artifacts.py` 与 `.github/workflows/release.yml` 的 CHANGELOG 打包步骤（上游 workflow 未打包 CHANGELOG）。
- **改**：`scripts/check_release_artifacts.py`（新）、`.github/workflows/release.yml`、`docs/release/release-process.md`、`docs/guide/getting-started.md`；`crates/kiana-coding-agent/src/cli/auth_check.rs:348` 顺手改 `kiana_json`；安装遥测触发条件改为本地 stamp `<agentDir>/.install-telemetry-sent`；测试 `crates/kiana-coding-agent/tests/{release_artifacts,install_telemetry}.rs`。
- **AC**：AC28、AC29。
- **前置**：S12。

### S14 `/stats`：扫描、缓存、命令、JSON（2 d）

- **目标**：跨会话统计可用、可缓存、可迁移、可过滤。
- **抄**：`ClaudeCode/src/utils/stats.ts:117-200,374-440,640-712,718-1061`、`statsCache.ts:14-16,27-51,53-81,107-214,260-434`、`components/Stats.tsx:27-53,82-121,315-355,356-715`；**自写**：`--json` 契约与 TUI 文本渲染（ClaudeCode 是 React/Ink，只抄字段与信息结构）。
- **改**：新增 `crates/kiana-session-core/src/stats.rs`（含 `report_to_json`）、`stats_cache.rs`、`crates/kiana-interactive/src/interactive_mode/commands/stats.rs`；`stats.rs` 用 `std::fs::read_dir` 遍历 `<agentDir>/sessions/*.jsonl`，每文件调公开的 `parse_session_entries`（`crates/kiana-session-core/src/session_manager.rs:2377`，返回 `Vec<FileEntry>`，`FileEntry` 在 `:1602`）——**不**用 `SessionManager::list`（`:5525`，只给会话元数据，拿不到逐条 entry），也不改私有 `list_sessions_from_dir`（`:4646`）；并发扫描用 `tokio::task::JoinSet::spawn_local`（保持 `!Send`，硬约束 #4），因此只能在 `LocalSet` 内跑（先例 `crates/kiana-session/tests/common/mod.rs:43-46`）；headless 入口在 `crates/kiana-coding-agent/src/cli/args.rs` 增 `stats` 子命令、在 `app.rs` 新增早处理分支（参照 `:228-235` 的 doctor 早返回与 `:315/:329` 的 package/config 调用点；`handle_package_command` 对 `stats` 返回 `NOT_HANDLED`，不早处理就会变成 prompt），跨进程测试只能放 coding-agent（见 AC31）；`crates/kiana-core/src/slash_commands.rs:114` 注册 `stats`/`release-notes` 并同步 fixture 与五处「25」文档（见 AC30）；测试 `crates/kiana-session-core/tests/{stats,stats_cache}.rs`、`crates/kiana-interactive/tests/stats_command.rs`、`crates/kiana-coding-agent/tests/stats_json.rs`。
- **AC**：AC30、AC31、AC32。
- **前置**：S6（行/token 口径一致）。

### S15 `/release-notes` + 兼容矩阵 + DoD（1.5 d）

- **目标**：release notes 命令、旧数据兼容矩阵、全量门禁与文档。
- **抄**：`ClaudeCode/src/utils/releaseNotes.ts:13-39,82-149,156-276,287-360`（与上表一致）；**自写**：命令注册、文本渲染与兼容矩阵测试。
- **改**：新增 `crates/kiana-core/src/release_notes.rs` 与 `crates/kiana-interactive/src/interactive_mode/commands/release_notes.rs`；`stats`/`release-notes` 的表项已在 S14 注册（含 fixture 与文档），S15 只接线 `/release-notes` 的处理函数，不重复加表项；`crates/kiana-coding-agent/tests/compat_old_data.rs`（AC34）；补 `ARCHITECTURE.md` 与配置键文档（含 `statusLine.includeOps`）。
- **AC**：AC33、AC34、AC35、AC36。
- **前置**：S13、S14。

---

## 依赖与开放问题

### 对其它 WP 的依赖

| WP | 依赖性质 | 说明 |
|---|---|---|
| WP01 config-single-source | 强依赖（可降级） | `telemetry.*` / `updates.*` 必须从**合并后**的配置读，否则「写了不生效」。WP01 未落地时按 D12 走 `SettingsManager` 并在 WP03 schema 登记；WP01 落地后移除临时读取路径 |
| WP03 config-diagnostics-hotreload | 弱依赖 | 新键的 schema 校验、`kiana config explain` 与未知键告警由 WP03 统一；WP19 只提供字段定义与默认值 |
| WP05 shell-runtime | 弱依赖 | `UpdateAction` 的命令执行（npm/bun/brew）走 WP05 的 shell 运行时与超时，不自建进程执行 |
| WP13 headless-sdk | 契约依赖 | `kiana stats/release-notes/update --json` 的退出码与 JSON 稳定性需与 WP13 的 headless 单结果契约一致；若 WP13 后落地，WP19 先用自己的 `--json` 约定（AC21/AC31），WP13 再统一包装 |
| WP14 sessions-checkpoint | 数据边界 | `/stats` 扫描 `<agentDir>/sessions` 的布局与 `SessionEntry` 由 WP14/`session_manager` 定义；会话 GC/retention 落地后 `/stats` 需明示「已 GC 会话不计入」 |
| WP15 commands-tui | 强协调（边界见上） | `/usage` `/cost` `/status` 入口与 statusLine 全部归 WP15；WP19 提供 `CostSummary`/`UsageSummary`/`OpsStatusSnapshot`。命令表从 25 增至 27 的 fixture 由 WP19 改（`stats`、`release-notes`），WP15 改自己那批；`statusLine.includeOps` 由 WP19 在 WP15 的 `StatusLineSettings` 上追加（D14，默认 false）并负责文档，WP15 不必实现该键 |
| WP18 models-auth | 数据来源 | 模型显示名与 provider 名称取自 WP18 的模型目录；`/stats` 按模型的展示名跟随该目录 |
| WP22/WP23 desktop | 排除项 | 桌面端更新通道与安装器不在本 WP；`OpsStatusSnapshot` 可作为未来输入 |

### 开放问题（需要用户拍板）

1. **更新源**：`api/latest-version` 是否扩展返回 `assets[]{name,url,sha256}`（自托管友好），还是自更新与安装脚本改走 GitHub Releases + `SHA256SUMS`（`docs/release/release-process.md:69/76` 已有工件约定）？二者都实现会翻倍测试面。
2. **自更新启用前置**：macOS 未签名未公证（`docs/guide/getting-started.md:108-109`）、Windows 无代码签名。未签名阶段是否只允许 `kiana update --check` 与安装脚本，禁止 `--self` 原地替换？（建议：是）
3. **statusLine `ops` 块**：D14 决定由 WP19 在 WP15 的 `StatusLineSettings` 上追加 `statusLine.includeOps`（默认 false），请确认认可该归属；若改为完全由 WP15 的 segment 模型承载，则 AC36 的 `ops` 断言需随之移出本 WP。
4. **settings 键归属**：`telemetry` / `updates` 由 WP19 直接在 `settings_object!` 里声明，还是并入 WP01 的统一注册表（避免两边各写一次）？
5. **日志桥实现**：接受在 `crates/kiana-config/src/logging.rs` 增加 opt-in `LogSink` 回调（改动全局 logger 结构），还是引入 `tracing` subscriber 只桥接 `tracing` 调用点（`Cargo.toml:138/139` 已 pin，但需要改 `kiana-extensions` 之外的调用路径）？
6. **OTLP temporality 与 start_time**：现有 `TelemetryCounter`/`TelemetryUpDownCounter` 是累计值；导出应固定 `cumulative` 还是提供 `delta`？`start_time_unix_nano` 用进程启动时间还是首次记录时间？
7. **资源属性隐私**：`host.name` 是否仅 logs 且默认关闭？`deployment.environment` 的取值来源（`KIANA_ENV` 还是 `telemetry.environment` 设置）？
8. **`/stats` 范围**：是否统计子代理会话文件与「非当前项目」的会话？是否需要在输出中显示「已排除 N 个会话」以满足隐私与性能上限？
9. **分析/安装遥测默认值**：`enable_install_telemetry`、`enable_analytics` 保持现有默认（并明确文档），还是改为显式 opt-in？（涉及企业可用性，但会降低数据回收）
10. **安装锁位置与多用户**：`install.lock` 放 `<installRoot>`（多用户共用需要写权限）还是 `<agentDir>`（每用户一份但无法阻止共享目录并发）？建议 `<installRoot>` 且只读安装时报明确错误。
11. **`/stats` 缓存落点**：`<agentDir>/stats-cache.json`（ClaudeCode 在 cache 目录）还是 `<agentDir>/cache/stats-cache.json`？后者与 `releaseNotes` 缓存一致，但与现有 `<agentDir>` 顶层文件风格不同。
12. **`/release-notes` 数据源优先级**：本地 `CHANGELOG.md` 优先已定；但在「本地版本高于 CHANGELOG 最新条目」或「CHANGELOG 损坏」时，是否允许走网络 fallback（会引入外部依赖与离线差异）？
