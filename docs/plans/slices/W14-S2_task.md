# Slice W14-S2: `kiana-sandbox` — 清零 3 项安全 P0 (`SANDBOX-01/02/03`) + Linux `seccomp-bpf` + WSL2 封堵 + `microsandbox` 出网目标分类 + Windows Relay/加固

## 背景与范围
- 负责 crate：`crates/kiana-sandbox`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；`seccompiler = "=0.5.0"` 已预置在 Linux target 依赖，`windows-sys` 已预置在 Windows target 依赖）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-sandbox.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§3 `microsandbox`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`SANDBOX-01` [P0]：统一 `SandboxPolicy::unreadable_paths` 跨后端 + 进程内读取防护**
   - 在 `SandboxPolicy` 引入统一的 `unreadable_paths`（内置默认敏感凭证/私钥/Docker & SSH daemon socket 清单，含 `~/.ssh`、`~/.aws`、`~/.gnupg`、`~/.kube`、`/var/run/docker.sock`、`~/.kiana/auth.json` 等）；
   - 修复 `bwrap.rs` 中“路径位于 `$HOME`/`/` 可写根下则跳过全部屏蔽”的高危豁免，并消除非 `NotFound` canonicalize 静默失败；
   - 在 macOS `seatbelt/profile.rs` 与进程内 `ExecutionPolicy::resolve`（`FileRead`）中统一执行同一份 `unreadable_paths` 拒绝策略（消除 bwrap/Seatbelt/Landlock/进程内 read 断层！）。
2. **`SANDBOX-02` [P0]：Linux `seccomp-bpf` 纵深防御 + 封堵 WSL2 逃逸面**
   - 在 `bwrap.rs` 检测 WSL/WSLg 环境并强制屏蔽 `/run/WSL` 与 `/mnt/wslg/distro`（拒绝指向 `/mnt/wslg/distro` 的路径参数），解析 `/proc/version` 显式识别并拒绝 WSL1；
   - 基于已引入的 `seccompiler` 新增 `crates/kiana-sandbox/src/seccomp.rs`（`#[cfg(target_os = "linux")]`，≤ 300 行）：构建默认纵深 seccomp-bpf 过滤器（拦截 `io_uring_setup`/`io_uring_enter`/`io_uring_register`、`ptrace`、`process_vm_readv`/`process_vm_writev`、`bpf`、`kexec_load`、`mount`/`unshare`/`pivot_root`、以及无网络时的 `AF_VSOCK` socket 创建等高危 syscall），提供可测试的 BPF 编译/应用接口并接入沙箱启动路径（注意在无权限/容器环境可诊断返回清晰 `SandboxError` 或受控回退，不破坏既有测试）。
3. **`SANDBOX-03` [P0]：消除 `spawn_relayed` 状态文件伪造与 Seatbelt 宿主 `/tmp` 共享**
   - 将 Unix `spawn_relayed` 状态传递改造为**匿名管道 / `pipe` FD**（仅 relay 持有写端，子命令关闭写端 FD，父进程从读端读取，彻底消除 `/tmp` 状态文件篡改面！）；
   - 在 Seatbelt 配置中禁止无约束共享宿主 `/tmp`（隔离私有临时目录并补 `com.apple.TrustEvaluationAgent` TLS 信任与可写根 symlink 校验，同步覆盖 `SANDBOX-05`）。
4. **`SANDBOX-04`/`06`/`07`/`08` [P1] + `microsandbox` 出网目标分类器**：
   - 新增 `crates/kiana-sandbox/src/network_policy.rs`（≤ 280 行）：借鉴 `microsandbox` 实现 `DestinationGroup::{Host, Metadata, Loopback, Private, LinkLocal, Multicast, Public}` 分类器（覆盖 IPv4、IPv6、IPv4-mapped IPv6 与 NAT64 `64:ff9b::/96` 投影，强制阻断 `169.254.169.254` 云元数据 SSRF 与内网 CIDR！）与 `NetworkPolicy::{Disabled, ProxyOnly { ... }, FullAccess}`（保留既有 `network_access()` 向后兼容方法）；
   - 加固 `bwrap::candidates()` 拒绝位于 `cwd`/可写根/用户可写目录内的 `bwrap` 候选（防预沙箱劫持）；
   - 提供 `pre_main_hardening()` / `disable_process_dumping()`（`PR_SET_DUMPABLE=0` / `RLIMIT_CORE=0` / 剥离 `LD_*`/`DYLD_*`）并补齐 Windows `#[cfg(windows)]` 编译通畅的 `spawn_relayed` 监督器。
5. **安全红队测试**：新增 `crates/kiana-sandbox/tests/security_redteam.rs` 覆盖 `$HOME` 工作区凭证屏蔽、进程内 `FileRead` 拒绝敏感路径、WSL2 `/run/WSL` & `/mnt/wslg/distro` 规则、Linux seccomp-bpf 过滤器编译校验、relay 匿名管道抗伪造、NAT64/IMDS 目标阻断与预沙箱路径劫持拒绝。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-sandbox -- --check
cargo check -p kiana-sandbox --all-targets
cargo check -p kiana-sandbox --target x86_64-pc-windows-msvc
cargo clippy -p kiana-sandbox --all-targets --no-deps -- -D warnings
cargo nextest run -p kiana-sandbox --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S2_result.md`。
