# W7-P6 验收报告

`kiana-env` 的 `exec` 目录模块拆分已完成。格式、Linux 全目标、Windows MSVC 交叉编译和架构棘轮检查通过，两项编译检查均无警告。Linux 补充测试共通过 27 项。任务书中含 `--lib` 的两条命令均已执行，由于该 crate 只有二进制和集成测试目标，两条命令均以 101 退出。

## 改动与结构

以拆分前磁盘上的 976 行 `crates/kiana-env/src/exec.rs` 为基准，SHA-256 为 `987efe77c5985cc040b5715e875bad79e4efd0d3d46d000943a111477d8cc4d0`。旧单文件已移除，新目录为 `crates/kiana-env/src/exec/`。

| 文件 | 职责 | 文件行数 | 最长生产函数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 原模块文档、子模块声明和符号重导出 | 64 | — |
| `control.rs` | 进程组集合、执行消息、取消标记和通知 | 86 | 14 |
| `request.rs` | `ExecRequest` 和协议字段解析 | 93 | 51 |
| `process.rs` | 子进程启动、管道线程、等待、终止和进程组清理 | 199 | 102 |
| `run.rs` | 输出解码、窗口投递、事件循环和结果判定 | 324 | 114 |
| `spill.rs` | 原始输出溢写与临时文件名生成 | 112 | 23 |
| `tests.rs` | 原有 11 个单元测试，保留 `exec::exec_tests` 模块名 | 242 | — |

最长生产文件为 324 行，最长生产函数为 `receive_messages`（114 行），符合 600 行和 120 行限制。

- 经 `exec` 重导出 `Control`、`ExecRequest`、`Groups`、`Message`、`kill_group` 和 `run`，原调用路径、签名和字段可见性保持一致。
- 比对拆分前后的源码，核对了 251 行原注释以及四处既有 `PoisonError::into_inner`，覆盖取消消息发送端锁的获取和绑定，以及进程组 PID 的登记和移除。
- Unix 和 Windows 的 `cfg` 分发仍由 `sys` 模块负责。子进程仍默认隔离协议 stdin，旧版 WSL shell 仍通过管道接收命令，进程组登记、超时、读取线程中断和最终输出的先后顺序均保留。结果仍依次判断超时、abort、溢写失败、等待失败和退出码。
- 拆分目录之外的 41 个相关文件在任务前后的 SHA-256 一致，覆盖 `kiana-env` 其余文件、工作区清单、锁文件和架构棘轮基线。本次未执行 Git 写操作，未引入依赖，新增源码中未发现任务书禁止的四个 `serde_json` 序列化 API。

## 指定验收命令

以下命令统一使用任务书给定的环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

工具链为 `rustc 1.99.1`，`cargo-nextest 0.9.151`。

### 1. 格式检查

```bash
cargo fmt -p kiana-env -- --check
```

退出码 `0`，通过。该命令没有输出。

### 2. Linux 全目标检查

```bash
cargo check -p kiana-env --all-targets
```

退出码 `0`，通过。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 13s
```

### 3. Windows MSVC 交叉检查

```bash
cargo check -p kiana-env --target x86_64-pc-windows-msvc
```

退出码 `0`，通过。

```text
    Blocking waiting for file lock on build directory
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 16s
```

### 4. Clippy

```bash
cargo clippy -p kiana-env --lib --bins -- -D warnings
```

退出码 `101`，目标选择失败。

```text
error: no library targets found in package `kiana-env`
```

### 5. Nextest 执行模块单元测试

```bash
cargo nextest run -p kiana-env --lib exec --test-threads 4
```

退出码 `101`，目标选择失败。

```text
error: no library targets found in package `kiana-env`
error: command `/home/ctyun/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/cargo '--color=auto' test --no-run '--message-format=json-render-diagnostics' '--package=kiana-env' --lib` exited with code 101
```

### 6. 架构棘轮

```bash
python3 scripts/check_architecture.py --check-ratchet
```

退出码 `0`，通过。

```text
[PASS] ratchet (scanned_files=1610, baseline_entries=533, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
```

## 补充验收

`cargo metadata --no-deps` 确认该 crate 的程序目标为 `kiana-env` 二进制，`exec` 另有集成测试目标。以下为采用实际目标的补验，沿用上述四项环境变量。Windows 验收覆盖交叉编译，运行测试在 Linux 上完成。

### 二进制单元测试

```bash
cargo nextest run -p kiana-env --bin kiana-env exec --test-threads 4
```

退出码 `0`。命令过滤后匹配 12 项，包括迁移的全部 11 项和一项 Unix 程序解析测试。

```text
 Nextest run ID 4ce5dc87-bf12-486c-a655-a12cbb14ee02 with nextest profile: default
    Starting 12 tests across 1 binary (92 tests skipped)
     Summary [   0.033s] 12 tests run: 12 passed, 92 skipped
```

### 端到端执行集成测试

```bash
cargo nextest run -p kiana-env --test exec --test-threads 4
```

退出码 `0`。15 项覆盖 shell 执行、环境变量、双流输出与顺序、溢写关联、窗口裁剪与计数、启动错误、超时、abort 和 kill。

```text
 Nextest run ID 4a4d9fea-d0e4-4e91-a032-8996c4b07999 with nextest profile: default
    Starting 15 tests across 1 binary
     Summary [   0.656s] 15 tests run: 15 passed, 0 skipped
```

### 二进制 Clippy

```bash
cargo clippy -p kiana-env --bins -- -D warnings
```

退出码 `101`。六处 `clippy::doc_lazy_continuation` 诊断均位于原有的 `pty` 和 `watch` 文档注释，拆分前后的文件校验和一致。诊断摘要如下。

```text
error: doc list item without indentation
   --> crates/kiana-env/src/pty/mod.rs:294:5
error: doc list item without indentation
   --> crates/kiana-env/src/pty/mod.rs:295:5
error: doc list item without indentation
  --> crates/kiana-env/src/watch/native.rs:24:9
error: doc list item without indentation
   --> crates/kiana-env/src/watch/native.rs:182:9
error: doc list item without indentation
   --> crates/kiana-env/src/watch/scan.rs:286:9
error: doc list item without indentation
   --> crates/kiana-env/src/watch/mod.rs:393:9
error: could not compile `kiana-env` (bin "kiana-env") due to 6 previous errors
```

保留 `-D warnings` 并仅临时放行这一个文档 lint 后，退出码为 `0`。该运行用于诊断其余 lint。

```bash
cargo clippy -p kiana-env --bins -- -D warnings -A clippy::doc_lazy_continuation
```

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 27s
```
