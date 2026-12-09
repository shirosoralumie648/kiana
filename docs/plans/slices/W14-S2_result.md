# W14-S2 执行结果

已按任务书实施 `kiana-sandbox` 加固并执行全部六条指定验收命令。格式检查、Linux 全目标编译、Windows MSVC 交叉编译、严格 Clippy 和 Nextest 均通过。全仓架构检查退出码为 `1`，报告 7 项切片范围外的行数超限。`kiana-sandbox` 的架构及序列化约束单独复核均通过。

## 实现

| 项目 | 本切片交付 |
| --- | --- |
| `SANDBOX-01` 敏感路径 | `SandboxPolicy::unreadable_paths()` 统一提供默认凭证与 daemon socket 清单，支持追加路径。清单包含 `~/.ssh`、`~/.aws`、`~/.gnupg`、`~/.kube`、`~/.kiana/auth.json`、Docker/containerd/Podman socket 和 `SSH_AUTH_SOCK` 等。自定义相对路径绑定策略工作目录，单次启动切换 cwd 不会改写保护位置。Bubblewrap 在可写绑定之后屏蔽敏感路径，对 `NotFound` 以外的解析错误返回诊断。Seatbelt 生成文件与 Unix socket 拒绝规则。Landlock 通过读取白名单排除敏感路径，遇到与敏感分支重叠的可写根时拒绝启动。进程内 `ExecutionPolicy::resolve(FileRead)` 检查逻辑路径、解析后的路径和符号链接别名。 |
| `SANDBOX-02` Linux 与 WSL | `seccompiler` 生成 BPF，Bubblewrap 消费继承的只读过滤器描述符，Landlock 在子进程执行前安装过滤器。覆盖 `io_uring_*`、`ptrace`、`process_vm_*`、`pidfd_getfd`、`bpf`、`kexec_load`、挂载与命名空间相关调用，受限策略禁止 `AF_VSOCK`，禁网策略进一步限制 socket 和 connect。WSL1 返回诊断，WSL2 生成 `/run/WSL` 和 `/mnt/wslg/distro` 屏蔽规则，并拒绝指向 WSLg distro 的路径参数。 |
| `SANDBOX-03` Relay 与临时目录 | Unix Relay 使用匿名状态通道。Bubblewrap、Seatbelt 和直通 Unix 路径使用 pipe，Landlock 使用匿名 Unix socketpair，避免通过共享 procfs 重新打开状态端点。子命令启动前关闭状态写端，父进程从私有读端解析退出状态。macOS Seatbelt 为每个 manager 分配权限为 `0700` 的私有临时目录，通过 `TMPDIR`、`TMP` 和 `TEMP` 传给子进程。宿主临时目录的例外按显式工作区及私有目录收窄。 |
| `SANDBOX-04`、`05`、`06`、`08` | Bubblewrap 候选路径在探测和启动时校验，拒绝 cwd、可写根和当前用户可替换的位置。显式路径不可信时返回错误。Seatbelt 校验可写根的符号链接和只读子路径的解析目标，并放行 `com.apple.TrustEvaluationAgent`。Windows Relay 先挂起创建进程，将其加入关闭时终止进程树的 Job Object，再恢复运行，退出码由内核进程句柄提供。进程加固入口支持 `LD_*`／`DYLD_*` 清理、Linux `PR_SET_DUMPABLE=0` 和 Unix `RLIMIT_CORE=0`，启动链路同时过滤加载器及 shell 注入变量。 |
| `SANDBOX-07` 出网分类 | `DestinationGroup` 区分宿主、元数据、回环、私网、链路本地、组播及公网地址，覆盖 IPv4、IPv6、IPv4-mapped IPv6 和 `64:ff9b::/96` NAT64 投影。`ProxyOnly` 拨号先校验整组解析结果，再直用通过校验的数字地址连接。`169.254.169.254`、其映射与投影地址、各类内网目标和混合公共／内部 DNS 结果均被拒绝。`NetworkPolicy` 提供 `Disabled`、`ProxyOnly` 和 `FullAccess`，原有 `network_access()` 继续反映是否允许直连。 |

`tests/security_redteam.rs` 包含 8 项安全回归。Linux 上实际运行了 Bubblewrap 的 `$HOME` 凭证遮蔽测试和 Landlock 的读取白名单测试。WSL 测试使用合成内核版本和路径参数，Relay 测试检查子命令无法取得状态写端，且普通输出和临时文件不会影响可信退出码。

## 指定验收

所有 Cargo 验收使用以下环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 最终实际输出摘录 |
| --- | ---: | --- |
| `cargo fmt -p kiana-sandbox -- --check` | `0` | 无输出 |
| `cargo check -p kiana-sandbox --all-targets` | `0` | `` Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.34s `` |
| `cargo check -p kiana-sandbox --target x86_64-pc-windows-msvc` | `0` | `` Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.80s `` |
| `cargo clippy -p kiana-sandbox --all-targets --no-deps -- -D warnings` | `0` | `` Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.38s `` |
| `cargo nextest run -p kiana-sandbox --test-threads 4` | `0` | `Summary [   0.538s] 123 tests run: 123 passed, 0 skipped` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `1` | `[FAIL] ratchet`、`[PASS] serde`、`Architecture checks: FAIL (1/2)` |

全仓架构检查最终输出如下。

```text
[FAIL] ratchet (scanned_files=1878, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-codemode/src/runtime/execution/mod.rs: max_fn_lines 131 exceeds limit 130
  crates/kiana-codemode/src/runtime/inline.rs: max_fn_lines 167 exceeds limit 155
  crates/kiana-codemode/src/wasm.rs: prod_lines 762 exceeds limit 747
  crates/kiana-codemode/src/wasm.rs: inline_test_lines 363 exceeds limit 360
  crates/kiana-lsp/src/client.rs: prod_lines 720 exceeds limit 699
  crates/kiana-telemetry/src/otel/exporter.rs: max_fn_lines 87 exceeds limit 84
  crates/kiana-tui/src/components/loader.rs: prod_lines 520 exceeds limit 518
[PASS] serde (scanned_files=1878)
Architecture checks: FAIL (1/2)
```

使用同一检查器对 `kiana-sandbox` 的 30 个 Rust 文件复核，架构和序列化约束均通过。`seccomp.rs` 为 182 个生产行，`network_policy.rs` 为 178 个生产行，符合各自的 300 行和 280 行上限。`lib.rs`、`bwrap.rs` 与 `execution_policy.rs` 均满足现有基线。`git diff --check -- crates/kiana-sandbox` 退出码为 `0`。

补充执行了 `x86_64-apple-darwin` 全目标交叉检查，以及 `x86_64-pc-windows-msvc` 和 `x86_64-apple-darwin` 的全目标严格 Clippy，三条命令均退出 `0`。最终验收原始日志位于 `/tmp/kiana-W14-S2-verified.9POHsw/`，Nextest 运行 ID 为 `210007e3-2710-49b7-a349-d220d7260fc8`。根 `Cargo.toml` 与 `Cargo.lock` 的 SHA-256 在执行前后相同。源码改动仅位于 `crates/kiana-sandbox`，全程使用 Git 只读命令。

## 验证边界

- Linux 实机通过了有网模式下的 Bubblewrap 凭证遮蔽与 seccomp 启动。当前环境创建 Bubblewrap 禁网 namespace 时，`NETLINK_ROUTE` 返回 `Operation not permitted`。Landlock 禁网回归在宿主禁止创建 TCP 监听时核对了子进程的权限拒绝结果。当前宿主也未运行原生 WSL、macOS Seatbelt 或 Windows Job Object 测试，相关结果来自合成规则、Seatbelt 快照与伪后端、以及交叉检查。
- `ProxyOnly` 已提供强制地址准入与拨号入口。本切片没有提供沙箱到代理的传输实现，直接请求 `ProxyOnly` 的沙箱启动会明确拒绝。`FullAccess` 延续原来的显式直连权限。
- `FileRead` 拒绝策略已在 `kiana-sandbox` 的进程内决策入口接通。仓库现有的上层 `read` 工具尚无 `ToolInput::FileRead` 生产调用方。`pre_main_hardening()` 同样作为 crate 接口交付，跨 crate 的宿主启动入口接线留在本切片范围之外。
- Windows 的新增能力是原生 Relay 监督。请求 Windows 原生 OS 沙箱的策略仍会收到后端不可用诊断。
