# W18-S1 执行结果

`kiana-session` 的四条验收命令均返回 `0`。Nextest 在 201 个测试二进制中运行 1,579 项测试，全部通过，默认配置另跳过 7 项。格式检查、严格 Clippy、架构行数限制和序列化检查均通过。

## 实现与回归覆盖

| 项目 | 实现和验证 |
| --- | --- |
| KS-01 会话线程桥接 | 将任务工厂经会话线程绑定的 MPSC 通道投递给所属 `LocalSet`。`BridgeError` 区分驱动停止、任务 panic、取消和超时，正常 `None` 仍可单独返回。两个上下文转换钩子在桥接故障时保留原始消息，并在有取消令牌时终止当前请求。异步任务排队最多等待 2 秒，已开始的任务按自身取消令牌收尾。同步回退最多等待 1 秒。回归覆盖跨线程投递、故障时保留上下文、同步超时、取消和收尾。 |
| KS-02 持久目录和进程身份 | 持久目录及工作区所有权使用原生 `File::try_lock()`。Unix 通过 `kill(pid, 0)` 探测，Windows 使用 Win32 进程句柄，结果不确定时保守保留所有权。工作区、`owner.json` 与后台任务记录保存可选启动令牌，旧记录可继续加载。回归覆盖加锁互斥、释放后再次加锁、存活进程保护和 PID 复用。 |
| KS-04 Worker 执行 | 模型请求执行溢出预检并压缩发送给模型的历史，保留完整 transcript 和工具调用与结果的配对。可重试的瞬时故障最多额外尝试两次，退避为 200 ms 和 400 ms，均可取消。父子使用同一预算账本，Worker 有独立的读取作用域，继承文本读取配置并预加载所选技能正文。Worker 退出时取消其附属后台 Bash，后台派发会在父会话记录子会话链接。回归覆盖预检、溢出恢复、重试上限、取消、读记录隔离、技能正文及预算扣减。 |
| KS-05 Work 续聊和隔离回报 | 可用 `task` 的 `resumable: true` 持久化子会话。对可续聊终态调用 `task_resume` 或 `task_send`，会保留 Work ID 和 transcript，追加新 Run，并校验最新 Run、配置及隔离路径。任务返回可用的隔离路径、后端和保留状态，后台任务可在终态等待结果中读取这些字段。回归覆盖前后台委派、终态续聊、隔离回报和干净工作区重新创建。 |

- **L3 独立 Critic**（`verification/critic.rs`，297 行）。每路评审使用新的上下文和三个固定的内存证据视图。支持 1–4 路并行、多数或全票通过，并可触发至多一轮定向修订。回归验证并行、只读权限、结构化投票和修订上限。[研究背景](https://arxiv.org/abs/2610.34577)
- **ClaimRecord**（`subagent/claims.rs`，152 行）。默认 `Optional` 保留无重叠和一致的观测，按路径与符号聚合跨 Worker 的矛盾断言和基线冲突，输出可供父会话仲裁的报告。回归覆盖无冲突合并、过时观测和必需重叠。[研究背景](https://arxiv.org/abs/2611.22245)
- **签名 ToolReceipt**（`receipt.rs`，71 行）。用 `kiana-json` 规范编码签名荷载，再用预置的 Ed25519 实现签名和严格验签。测试验证全部九个字段的篡改、错误公钥及保留整数精度的时间戳。验签公钥由审计调用方的可信密钥配置提供。[研究背景](https://arxiv.org/abs/2603.20953)

## 验收记录

| 任务指定命令 | 退出码 | 最终结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-session -- --check` | 0 | 格式通过 |
| `cargo clippy -p kiana-session --all-targets -- -D warnings` | 0 | 无告警 |
| `cargo nextest run -p kiana-session --test-threads 4` | 0 | 1,579 通过，0 失败，7 跳过，耗时 496.985 秒。运行 ID 为 `f3631e57-42ed-496d-bb06-47431a883c13` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 两项通过，各扫描 2,034 个源文件 |

Cargo 三条命令均使用任务指定环境。Nextest 额外使用临时 `KIANA_CODING_AGENT_DIR`，以避开只读用户目录，并设 `RUST_MIN_STACK=16777216` 为调试构建的测试线程提供足够栈空间。受管沙箱拒绝回环监听，遥测用例执行了无网络失败处理、分信号计数和去重断言。遥测定向复核另有 7 项通过。

~~~bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-session -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-session --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-session --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
~~~

## 验证边界

- 文件锁与进程身份的完整测试在 Linux 运行。Windows 的锁与 Win32 探测片段通过了 `x86_64-pc-windows-msvc` 编译检查，Windows 实机行为未经验证。
- `tools.read` 已接线文本行号、未变更提示、文件大小、输出大小、输出 token 数与编码配置。上游公开的 `ReadToolOptions` 缺少 PDF 专项配置入口，PDF 专项参数仍使用上游默认处理。
- 旧后台记录的 JSON 可直接读取。工作区级测试构建仍需留意切片外 `crates/kiana-interactive/tests/components_tasks_dialog.rs:102` 的 `BackgroundTaskRecord` 字面量缺少新字段。此次验收范围为 `kiana-session`。
- 源码和测试变更位于 `crates/kiana-session`。核对了 Cargo 清单和锁文件的哈希。测试构建期间为释放空间暂移了增量缓存，验收后移除了 116 个临时链接，缓存副本位于 `/tmp/kiana-w18-incremental-58dkyh4i`。
