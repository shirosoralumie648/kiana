# W15-S7 实施与验收结果

完成了 `kiana-env-client` 的四项切片改动。实施依据为[任务书](W15-S7_task.md)、[客户端审计](../../../reports/crate-gap-audit/kiana-env-client.md)和[前沿审计的 SWE-ReX 第 4 节](../../../reports/crate-gap-audit/01-frontier-papers-and-new-repos.md#4-swe-rex统一部署抽象与持久化有状态-shell-运行时)。生产代码和测试改动位于 `crates/kiana-env-client`。根 `Cargo.toml`、`Cargo.lock` 与架构基线的 SHA-256 均与开工时相同。Git 操作限于状态和差异检查。

## 实施结果

| 任务 | 实现和验证 |
| --- | --- |
| ENV-CLI-003 连接与远端资源清理 | `Connection` 拥有连接状态并在 Drop 时关闭会话，后台任务通过 `Weak<Inner>` 访问连接。子进程由 `tokio::select!` 等待 `child.wait()` 或关闭通知。Unix 先发 SIGTERM，等待 2 秒后仍未退出则发 SIGKILL 并回收。SSH 探测超时复用同一终止逻辑。文件、目录和 Reader 共享句柄的关闭守卫，取消打开后迟到的句柄也按原会话关闭。Watcher 和 Terminal 丢弃时发送取消，Watcher 同时停止重连。缺失 `ready` 或 `started` 时返回 `EPROTO`。远端收到取消后迟迟未结算时，客户端在 2 秒宽限后拆除会话。 |
| ENV-CLI-002 沙箱声明与凭据脱敏 | 在 protocol 1 的 `hello.features` 中识别 `sandbox.exec.v1`，在同一已协商会话的 `exec.sandbox` 中发送 `writableRoots`、`readOnlySubpaths`、`denyNetwork` 和 `failClosed`。配置入口为 `RemoteExecutionEnvOptions::with_sandbox_policy(...).build()`，保留现有结构体字面量及 `RemoteExecutionEnv::new`。策略默认启用 `failClosed`。远端未声明能力时，严格策略在发送 `exec` 前拒绝。显式关闭严格模式时允许旧 daemon 执行。默认 `inheritEnv=false`，并从显式传入的环境覆盖中清除 `LD_PRELOAD`、`AWS_SECRET_ACCESS_KEY`、`OPENAI_API_KEY` 等变量。已有调用方仍可显式选择继承 daemon 环境。 |
| ENV-CLI-004/007 EOF、发送边界与背压 | stdout EOF 或读取失败会主动拆除会话并结算待处理请求。握手阶段最多等待 50 毫秒收集子进程退出诊断。发送前检查 `9 + JSON 字节数 + payload 字节数 <= 16 MiB`，超限本地返回 `EINVAL`，不会启动 daemon 或发送该请求。请求 ID 回绕跨过 `0`，并跳过当前会话的在途 ID。stdin 队列最多容纳 4,096 帧并设 64 MiB 字节上限，最多登记 8,192 个在途请求，exec 输出事件队列容量为 4。异步请求等待队列槽位，槽位满时仍可在入队前响应取消。同步入队遇满返回 `EAGAIN`。无法入队的强制清理会结束会话，以回收远端资源。终端输入保持原有同步入口，达到本地队列限制且无法继续入队时通过 `exited()` 报告连接丢失。 |
| SWE-ReX Deployment | 新增对象安全的异步 `Deployment` trait、四种 `DeploymentKind` 和生命周期钩子。SSH 实现通过现有引导路径启动，握手成功后提供连接。停止时关闭连接并等待回收。测试涵盖并发启动合并、重复停止、重启、Drop 撤销已取得的连接及钩子顺序。 |

主要实现见 [连接会话](../../../crates/kiana-env-client/src/connection/session.rs)、[帧收发](../../../crates/kiana-env-client/src/connection/wire.rs)、[进程监督](../../../crates/kiana-env-client/src/connection/start.rs)、[沙箱策略](../../../crates/kiana-env-client/src/remote_env/sandbox.rs)和[部署抽象](../../../crates/kiana-env-client/src/deployment.rs)。

配套 daemon 的真实握手只声明 `listFiles`。当前切片验证了客户端严格拒绝和能力协商后的策略透传。可写根、只读路径和禁网的操作系统级强制执行需要实现该能力的 daemon，当前 daemon 无法进行这项验收。执行命令的沙箱声明覆盖 `exec`。独立文件 RPC 的服务端隔离属于本切片之外。

## 验收环境

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

## 五条指定命令的最终结果

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-env-client -- --check` | 0 | 通过。无输出。 |
| `cargo check -p kiana-env-client --all-targets` | 0 | 通过。 |
| `cargo clippy -p kiana-env-client --lib --bins --no-deps -- -D warnings` | 0 | 通过。 |
| `cargo nextest run -p kiana-env-client --test-threads 4` | 100 | 146 个测试中 144 个通过、2 个失败。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 通过。全仓 ratchet 和 serde 均通过。 |

`cargo check` 原始输出

```text
    Checking kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 6.48s
```

`cargo clippy` 原始输出

```text
    Checking kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 5.68s
```

Nextest 运行编号和结算输出

```text
 Nextest run ID 0e79afc5-d6ba-46d6-91a3-f76b46e2a523 with nextest profile: default
    Starting 146 tests across 9 binaries
     Summary [   7.598s] 146 tests run: 144 passed, 2 failed, 0 skipped
        FAIL [   1.691s] ( 83/146) kiana-env-client::conformance local_execution_env
        FAIL [   2.239s] ( 88/146) kiana-env-client::conformance remote_execution_env_over_a_pipe
error: test run failed
```

最终全仓架构检查原始输出

```text
[PASS] ratchet (scanned_files=1930, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1930)
Architecture checks: PASS (2/2)
```

开工前的全仓检查曾报告 `kiana-agent-core/src/session_telemetry.rs` 的内联测试行数为 360，超过原基线 356。最终复跑时，共享工作树已不再出现该错误。W15-S7 对本 crate 使用原有基线验收。

全量用例输出与定向检查日志保存在 `/tmp/kiana-w15-s7-acceptance/`。

## 验收边界与故障定位

- 守护进程由 `cargo build -p kiana-env --bin kiana-env` 从当前源码构建。本机的真实 daemon 用于文件操作、shell、PTY 和环境变量测试。
- `local_execution_env` 和 `remote_execution_env_over_a_pipe` 都在 `out/x.js listed before .git exists` 断言失败。两套用例共用 daemon 的 `listFiles`。在独立临时目录中绕过客户端，直接发送 protocol 1 帧，也得到以下结果。

```text
hello.features: ['listFiles']
listFiles (gitignore=True).kind: 2 body: b'{"count":1,"truncated":false}' payload: b'f.gitignore\x00'
listFiles (gitignore=False).kind: 2 body: b'{"count":3,"truncated":false}' payload: b'f.gitignore\x00dout\x00fout/x.js\x00'
fixture has .git: False
ancestor .git exists: True
ancestor .git/HEAD exists: False
```

  沙箱的 `/tmp/.git` 是临时目录的祖先。`ignore 0.4.33` 以祖先存在 `.git` 判定 Git 工作树，因此在该环境中已应用测试目录自己的 `.gitignore`。
- 本机没有 `sshd`，外部 SSH 测试也未配置 `KIANA_ENV_SSH_HOST`。这些测试函数按原逻辑提前返回，Nextest 将其记为通过。新增部署测试使用本地 daemon 和 SSH 替身覆盖连接引导与回收。
- 使用架构脚本对本 crate 的 38 个 Rust 源文件单独检查，ratchet 和 serde 检查均通过。`deployment.rs` 为 142 生产行，最长函数为 17 行。`connection.rs` 为 389 生产行，最长函数为 20 行，均在其原基线内。连接层新增模块最长 488 生产行，最长函数 54 行。全 crate 搜索确认没有 `serde_json::to_string` 调用。

## 重点回归

- 连接用例验证 stdout 关闭但子进程尚存活时，在途请求在 1 秒内收到丢失错误。连接 Drop 和 SSH 探测超时用例均验证了忽略 SIGTERM 的进程最终被强制终止并回收。
- 帧用例验证 16 MiB 边界、超限时不启动 daemon、ID 回绕避开零和在途 ID、有界队列的帧数与字节限制，以及等待入队时可以取消。资源用例覆盖迟到的 64 位句柄、Reader 幂等关闭、PTY 和 Watch 在打开期间或启动后的取消，以及 Watch 丢弃后不再重连。
- 终端顺序用例在早期复跑中曾耗尽帧数上限。改用帧数和字节数双重限制后，连续 4,000 次小写入的原有用例通过全量测试及额外的五次压力复跑。

```bash
cargo nextest run -p kiana-env-client --test terminal -E 'test(=keeps_input_in_order)' --test-threads 4 --stress-count 5
```

```text
 Nextest run ID 8f5453d3-4b11-49be-b2d8-a403441291cf with nextest profile: default
     Summary [   1.135s] 5/5 stress run iterations: 5 passed
```
