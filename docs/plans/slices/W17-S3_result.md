# W17-S3 结果报告

切片实现和定向回归已完成。指定的四条命令均已执行。格式、严格 Clippy、架构棘轮和序列化检查通过。全量 Nextest 有 889 项通过，10 项真实回环 TCP 用例受当前沙箱限制而失败，全部通过的验收条件尚未达到。

## 实现与回归覆盖

| 项目 | 实现与验证范围 |
| --- | --- |
| EXT-01 JS 能力与沙箱 | `ExtensionHost` 和 `Generation` 默认使用最小权限。`JsHostConfig` 接收宿主已批准的 `ExtensionCapabilities`，并可用 `restrict_to_manifest` 将授予权限与扩展清单取交集。JS 的敏感会话动作、Shell、provider、MCP 和终端输入经过能力判断，内部可信夹具显式使用兼容配置。文件访问规范化路径并校验根目录，Linux 在文件访问边界固定目录描述符并防止跟随符号链接。环境变量按白名单过滤且剥离凭据键。虚拟 cwd 和子进程所有权按扩展依赖图识别。已允许的网络目标仍需通过元数据屏蔽、地址校验和 DNS 解析后的地址固定。解压读取有硬上限，标准输出流写入诊断通道。包入口必须解析为包目录内的文件，四个关键 JS 桥完成初始化后冻结。测试覆盖越界读写、符号链接、cwd 隔离、任意 PID 与其他扩展拥有的 PID 拒绝、元数据拒绝、超限解压和桥接覆写拒绝。 |
| EXT-01 UI 对话框 | `UiPromptContext::dialog_delegate` 将计划审批、结构化提问和工具权限卡转发给实际的 UI 实现。回归测试验证请求进入内部 UI，并取得各自的返回值。 |
| EXT-02 代际驱动与重载 | `LocalSet` 上的后台驱动根据活动通知和最近定时器运行宿主完成事件、JS 微任务、GC 和错误上报。完成队列的借用只覆盖取出已有事件，多个 Promise 等待者可同时等待活动。由 Rust 消费的 Promise 会在 QuickJS 中标记为已观察，避免将同一失败再次当作未处理拒绝报告。重载先构建并自检候选代，随后发布缓存与 TLS 登记并退役旧代。晚期校验失败测试验证旧引擎、缓存、TLS 和定时器仍工作。成功切换测试验证仍被引用的旧代引擎已收到关闭信号且定时器已取消。 |
| EXT-03 看门狗 | 扩展入口及静态文件依赖在阻塞工作线程读盘和转译，模块求值和工厂同步段使用 10 秒预算。QuickJS 同步加载钩子在动态解析、读盘和转译期间补偿看门狗，对 `fsSync`、`spawnSync` 等同步宿主 I/O 也采用同样的补偿。每个宿主完成事件和异步续体按各自的事务执行，渲染继续使用 `EngineConfig.watchdog` 的短预算。回归覆盖较大的 TypeScript 依赖、超过 100 毫秒的顶层求值、耗时同步宿主调用和独立完成事件预算。 |
| EXT-04 代际清理 | 保留回调位于引擎共享状态，QuickJS runtime 释放前清理。旧 WebAssembly JS 适配器中的导入回调随实例和 Store 释放而注销。引擎销毁与正常退役都会取消代际令牌并清队列。watch 由通道驱动，watch、listen、connect、spawn 和 fetch 在取消后退出，listen 错误路径清理服务表。异步文件操作使用阻塞线程。Unix 子进程使用私有进程组并在退役时终止和回收。已移除析构阶段的客体微任务执行，并按拥有者注销旧代的事件订阅与渲染回调。 |
| 原生 `WasmPluginHost` | 新模块在 `webassembly` 下可用，直接使用工作区已有的 Wasmtime 50。`WasmPluginManifest` 声明字节码、页数、调用超时、允许网络主机、只读文件映射和配置。共享引擎一次编译，信号量限制并发实例槽，每次调用用独立 Store 和实例。`WasmCancelHandle` 和 epoch 中断约束死循环、启动函数与调用期限，`StoreLimits` 拒绝超额内存。ABI 提供有长度边界的只读配置、显式文件快照和受控 HTTP GET。通过动态编译最小 WAT，验证往返、多线程调用、取消隔离、超时、内存上限与 ABI 权限。 |

验证使用 Linux 和 Tokio `LocalSet`。在无 `LocalSet` 的同步调用路径，仍可使用显式 Promise 泵。W16-S8 的底层契约以 `fs_read_roots`、`fs_write_roots`、`shell_exec`、`allowed_hosts` 和 `env_read` 表示授权，逐键环境白名单和解压字节上限位于本 crate 的 `JsHostConfig`。调用方负责批准和传入清单，扩展自身提交的声明不会增加权限。非 Linux 平台使用规范路径校验，本轮未做跨平台并发路径替换验证。

原生 Wasm 的调用预算包含等待实例槽、等待阻塞线程、启动函数和导出函数调用。模块编译和文件快照准备在调用预算之外。epoch 驱动的标称周期为 2 毫秒，实际中断还取决于线程调度和 Wasmtime 检查点。文件快照读取宿主配置的路径，授权路径由宿主控制，客体仅能访问已声明的文件别名。HTTP 测试覆盖发起 I/O 前的拒绝路径。

## 验收命令

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-extensions -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-extensions --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-extensions --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-extensions -- --check` | 0 | 通过。 |
| `cargo clippy -p kiana-extensions --all-targets -- -D warnings` | 0 | 通过，零告警。 |
| `cargo nextest run -p kiana-extensions --test-threads 4` | 100 | 899 项执行，889 项通过，10 项失败，0 项跳过。本切片新增的原生 Wasm 9 项、后台驱动与重载、权限拒绝、审批转发和资源清理回归均通过。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 棘轮和 serde 检查均通过，共扫描 1996 个文件。 |

## 回环套接字限制

独立探针在创建 IPv4 TCP 套接字时返回 `EPERM`（errno 1）。以下 `node_shims` 用例仍按真实 TCP 运行。前五项直接看到 `listen` 或 `connect` 的权限错误，后五项在等待只有实际监听成功后才会发生的回调时超时。

| 表现 | 用例 |
| --- | --- |
| `EPERM` | `fetch_reads_text_and_json_from_a_local_server`、`http_connect_upgrades_the_socket_to_a_tunnel`、`http_server_answers_request_with_body_and_headers`、`net_connection_error_matches_node_shape`、`net_server_and_client_echo_over_real_tcp` |
| 超时 | `fetch_body_init_content_type_clone_and_data_urls`、`head_requests_have_no_body_on_both_sides`、`http_header_joining_connection_and_client_defaults`、`http_zero_length_messages_complete_and_proxy_roundtrip`、`net_socket_lifecycle_and_error_shape` |

代际重复卸载用例在具体套接字探针返回权限错误时只运行文件监视器和子进程分支。文件监视器、Unix 子进程组、Wasm 导入回调和旧代引擎持有者的清理覆盖已有独立通过证据。真实 TCP 监听器的成功创建和回收仍需在允许回环套接字的环境验证。

验收中同时将测试涉及的禁用 JSON 序列化入口换成 `kiana-json`，将模型注册表夹具改用内存凭证库，将颜色用例放到具有确定终端能力的子进程，并更新了 W17-S2 的工具并行属性和当前 syntect 的高亮断言。

本次编辑限于 `crates/kiana-extensions/**` 与本报告。通过 SHA-256 比较核对根 `Cargo.toml`、`Cargo.lock` 及 `crates/kiana-extensions/Cargo.toml`。未执行 Git 写操作。
