# Rust 和测试怎么写

这一页只写编译器、rustfmt、Clippy 和现有脚本查不到的写法，每条一句话，写成“用什么，不用什么”。格式、`kiana-json`（R01）、`LocalSet` 与 `CancellationToken`（R03）、文件和函数规模（R05）、环境变量登记（R09）以及注释规范（[注释标准](comment-standards.md)）已有检查或专页管，这里不重复。

## 报错与忽略

- 报错类型：库模块用 `thiserror` 定义自己的错误枚举返回 `Result<T, 具体错误>`，只在 CLI、TUI、RPC 等用户边界转成用户可读文字，不把 `String` 或 `anyhow::Error` 当库的公开错误契约（靠人看，R20）。
- 错误来源：底层 `io::Error`、解析错误用 `#[source]` 挂在错误变体上并附带路径、字段等定位信息，不用 `map_err(|e| e.to_string())` 抹平错误类型，调用方也无法按错误种类决定重试还是报错（靠人看，R20）。
- 忽略错误：失败确需忽略或降级时要留下痕迹——记一条带上下文的 `tracing::debug!`/`warn!`、发降级事件，或像召回扫描的 `Manifest` 那样把错误收进返回值的 `errors` 字段；不值得记日志的收尾清理写明原因注释，不用裸 `let _ =`、`.ok()` 或 `Err(_) =>` 悄悄吞掉（靠人看，R21）。

## 容易出事的调用（`clippy.toml`）

根目录 `clippy.toml` 的 `disallowed-methods` 禁用下面五类写法，CI 的 Clippy 带 `-D warnings` 直接报错。`precheck.py --fast` 不跑 Clippy，本地以 `scripts/check_*` 和 CI 为准；需要按 crate 分批开关时等 #514 的 workspace lints，当前配置全局生效。

- 写文件：用 `kiana_core::atomic_file::write_atomic`（及 `write_atomic_with`/`replace_atomic_with`），不用 `std::fs::write`；需要保留非原子语义或入口依赖不满足时写函数级 `#[expect(clippy::disallowed_methods, reason = "...")]`。
- 起进程：用 `kiana_core::child_process::spawn_process`/`spawn_process_sync`/`spawn_process_sync_bytes` 或 `kiana_core::exec::exec_command`，不用 `std::process::Command::new` 与 `tokio::process::Command::new`；不依赖 `kiana-core` 的 crate 保留 `Command` 并逐函数写 `expect`，reason 说明环境清理、stdio 或进程组语义为何不能换入口。
- 通道：用有界 `tokio::sync::mpsc::channel(N)`，不用 `unbounded_channel`；同步回调（notify、JS 回调、宿主更新等）用 `try_send`，满了按语义合并、丢弃或置溢出标志，异步上下文用 `send(...).await` 传递背压。确实不能丢也不能阻塞时保留无界队列，并在构造点写 `expect`，reason 写清队列为什么不会随数据流堆积以及剩余风险。
- 进程环境：不在运行中调 `std::env::set_var`/`remove_var`；只在任何线程和 runtime 启动前由现有 `configure_*`、pre-main 钩子设置，其余位置写 `expect` 说明边界。
- 退出进程：库和普通函数返回退出码或 `ExitCode`、通过 `CancellationToken` 收尾，不用 `std::process::exit`；只有独立 CLI `main`、Node `process.exit` 兼容边界或 `shutdown_process` 这类返回 `!` 的强制退出保留并写 `expect`，reason 说明为何不能等待。

`#[expect(clippy::disallowed_methods, reason = "...")]` 用中文写清替代入口为什么不适用、保留了什么语义、如何避免堆积或剩余风险，不只写“历史原因/迁移遗留”；不要用 crate 级 `#![allow]` 或 `#![expect]` 兜底，同一函数多个命中合并成一个函数级 `expect`，并放在实际编译出调用的 cfg 作用域内。改动有界通道或慢接收方行为时，补一个“快发送方 + 慢/暂停接收方”的集成测试，断言完成、队列上限生效且消费恢复后结果正确。

## 后台任务与异步

- 后台任务收尾：起 `tokio::spawn` 就保存它的 `JoinHandle`（多个同类任务放进 `JoinSet`），提供 `finish()` 先取消 `CancellationToken` 再 `await` 句柄、并在 `Drop` 里取消兜底，不让任务变成没人等的孤儿、在调用方结束后还覆写状态（靠人看，R22）。
- 起任务的方式：`LocalSet` 里的 `!Send` 任务用 `tokio::task::spawn_local` 并同样持有句柄，跨线程 `Send` 任务才用 `tokio::spawn`；不为了塞进 `tokio::spawn` 把本可单线程共享的状态包成层层 `Arc<Mutex<_>>`（靠人看，R22；`LocalSet` 边界本身见 R03）。
- 阻塞操作：async 代码里做耗时磁盘读写、解压或子进程等待用 `tokio::fs`、`tokio::process` 或 `spawn_blocking` 并 `await` 句柄，不直接跑阻塞调用卡住执行器线程（靠人看，R22）。
- 磁盘批处理：删目录、复制、遍历目录、读大文件，以及会话列表的目录扫描/`metadata`、迁移备份与回滚、worktree 的建目录/加锁/ownership 读写，整段放进 `spawn_blocking`；等待句柄时用 `tokio::select! { biased; ... }` 响应 `CancellationToken`，闭包内长循环也检查取消，`JoinError` 映射成具体错误不吞掉。失败清理和回滚不接取消，避免被打断后留下半截状态。
- 小文件例外：读很小的配置、单个刚创建的临时补丁做一次 `metadata`、或者公开同步函数内部的 `read_dir`，可以留在主线程，但必须在调用点写清“只 stat 一个文件/不遍历目录/不会慢”的原因；需要异步调用时由调用方放进 `spawn_blocking` 或另开异步版本。

## 改存盘格式前（R02 管迁移，这条管每个字段怎么改）

- 新程序读旧数据：新增字段给 `Option<T>` 或 `#[serde(default = ...)]`，枚举新增取值时给读不懂新值的场景留好处理分支，不让缺字段的旧数据反序列化直接失败（靠人看，R23）。
- 旧程序读新数据：不随手删字段、改字段名或把字符串改成数字；要下线字段先保留兼容读出，确需换结构就走 R02 的带版本迁移；每个字段改动在 PR 里写清这两个方向各自怎么验证（靠人看，R23）。

## 测试怎么写

**在做**（#527，最后核对 2026-12-28）`kiana-test-support` 五样工具和最短示例已落地，其余 crate 的旧临时目录夹具还在按示例迁移。

- 等信号不等时间（与教训 test-01 呼应，这里写怎么落地）：等后台完成用 `oneshot`、`Notify`、`watch` 或 `tokio::time::timeout` 包住的条件轮询，超时断言里带上最后状态；不只靠固定 `sleep` 后看一眼，也不把 `kill -0` 这类会被僵尸进程骗过的代理信号当成唯一判据；测超时逻辑注入时钟或用 `tokio::time` 模拟时间，不让测试真等墙钟（靠人看，教训 test-01）。
- 传环境不改全局：环境变量、配置目录、工作目录通过函数参数、构造选项或 `Command::env`/`env_clear` 传给被测对象，临时文件放 `kiana_test_support::temp::TempProject`，改环境变量用 `kiana_test_support::env::EnvGuard`（持锁），不直接调 `std::env::set_var` 或 `std::env::set_current_dir` 干扰同进程并行运行的其它测试（靠人看，R24）。
- 先看现成测试：动手写测试前先按入口名和行为关键词搜 `tests/` 与模块内 `mod tests`，同一入口已有覆盖就往里补参数、断言或一组夹具，不为同一行为另起一套大段 setup 的新测试程序（靠人看，R25）。
- 单元测试还是完整流程测试（承接 #470 第 4 点，取舍只写在这里）：纯函数、解析器、计算规则和状态机的分支边界写单元测试（模块内 `#[cfg(test)]` 或轻量单测目标）；跨模块接线、协议编解码与兼容、权限到落盘、CLI/会话/工具入口行为写完整流程测试，从公开入口跑到外部可观察结果，不把内部函数串起来冒充端到端（靠人看，R26）。
- 共用测试工具箱 `kiana-test-support`（只能写进 `[dev-dependencies]`，`scripts/check_architecture.py` 的 DAG 检查守着）：新测试先用它，不要另写一份。五个模块的最短示例：
  - 临时用户目录和项目：`let project = kiana_test_support::temp::TempProject::new(); let file = project.write_project_file("a.txt", "你好"); assert!(file.exists());`——`root()`/`home_dir()`/`agent_dir()`/`project_dir()` 建好就存在，`env()` 给出 `HOME`/`KIANA_CODING_AGENT_DIR` 两对，Drop 清理。
  - 环境变量：`let mut env = kiana_test_support::env::EnvGuard::clear(&["HOME"]); env.set_value("HOME", project.home_dir());`——守卫持有进程级锁（同线程可重入），Drop 按相反顺序恢复旧值；并发测试必须先拿 guard 或 `kiana_test_support::env::lock()`。
  - 假模型（dev-dependencies 写 `features = ["model"]`）：`let faux = kiana_test_support::model::create_faux_core(Default::default()); faux.set_responses(vec![kiana_test_support::model::reply("你好")]);`——faux 的 `disconnect("断流")` 请求阶段立即报错、`rate_limit(Some(2))` 只是 429 文本（不设 status/headers，不走重试）；要 429 + `Retry-After` 走现有重试判定用 `ScriptedProvider::new(vec![ScriptedResponse::rate_limit(Some(2)), ScriptedResponse::reply("你好")])` 加 `max_retries: Some(1)`（第 1 次 429 后按 `Retry-After: 2` 重试成功），`ScriptedResponse::disconnect("断流")` 先出一段 delta 再断流。
  - 假终端：`let mut term = kiana_test_support::terminal::TestTerminal::with_size(80, 24); term.write("你好\n"); assert!(term.screen_lines().iter().any(|line| line.contains("你好")));`——只记字节流，屏幕观察接口留给 #528 接 vt100。
  - 拨快时钟：`#[tokio::test(start_paused = true)]` 的测试里 `kiana_test_support::clock::advance(Duration::from_secs(1)).await;`——`pause()`/`advance()`/`advance_ms()`/`now()` 薄封装 tokio 时间；生产时钟注入仍走 `RunClock`/`AuthClock` 各自 trait。

## 终端界面专用（只用于界面目录）

- 渲染与不可信文本：界面绘制用 `terminal_ui` 的组件、`Theme` 样式和布局接口，不在业务代码里手拼裸 ANSI 转义序列；模型、工具或用户输入来的文本先过 `terminal_ui::clean` 再显示，避免控制字符扰乱终端（靠人看，R27）。

同一条写法三天都有人犯时，按[规则表](rules.md)里“规则怎么来，怎么走”的现有流程提出来并配自动检查，不在这页另建机制。
