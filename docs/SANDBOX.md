# kiana-sandbox

`kiana-sandbox` 把 `bash` 命令包进一个受控的执行环境。它只回答「这条命令在什么沙箱里跑」，
不回答「用户是否允许」；审批与 per-tool 规则由 `kiana-policy` 负责。

## 策略

| 策略 | 读 | 写 | 网络 |
|---|---|---|---|
| `SandboxPolicy::read_only()` | 可读取未受保护的宿主路径 | bubblewrap 的私有 `/tmp` 或 Seatbelt、Landlock 的会话临时目录 | 禁止 |
| `SandboxPolicy::workspace_write(root)` | 可读取未受保护的宿主路径 | 配置的可写根和沙箱临时目录。bubblewrap 与 Seatbelt 强制保护只读子路径 | 禁止 |
| `SandboxPolicy::danger_full_access()` | 全盘 | 全盘 | 允许 |

`read_only_with_network()` 与 `.with_network_access(true)` 可以打开网络。
`workspace_write_with_roots(vec![...])` 支持多个可写根。Landlock 后端没有减法规则，
`.git` / `.kiana` 的只读保护在 bubblewrap 和 Seatbelt 生效；可用
`SandboxManager::enforces_read_only_subpaths()` 检查。

## 配置与入口

| 设置 | 默认值 | 取值或行为 |
|---|---|---|
| `sandbox.mode` | `auto` | `auto`、`read-only`、`workspace-write`、`danger-full-access` |
| `sandbox.backend` | `auto` | `auto`、`bubblewrap`、`landlock`、`seatbelt`、`none` |
| `sandbox.bwrapPath` | `null` | bubblewrap 可执行文件的绝对路径 |
| `sandbox.filesystem.writableRoots` | `[]` | 附加可写根，使用绝对路径。与工作区及 `--add-dir` 合并去重 |
| `sandbox.filesystem.readOnlySubpaths` | `[]` | 额外只读子路径，使用绝对路径，跨层合并去重 |
| `sandbox.filesystem.protectDefaults` | `true` | 为每个可写根保护 `.git` 和 `.kiana`。任一配置层显式设置 `true` 即生效 |
| `sandbox.network.enabled` | `false` | 允许后端的网络访问。任一配置层显式设置 `false` 即生效 |

System、Managed、Enterprise 层可以收紧策略。只读权限模式始终把有效模式限制为
`read-only`。Project 和 Local 层只在项目受信时参与合并。所有有效层均无 `sandbox`
键时，才读取旧的 `KIANA_SANDBOX_POLICY`、`KIANA_SANDBOX` 和 `KIANA_BWRAP`。

- `--sandbox <mode>` 选择模式，`--sandbox-backend <backend>` 选择后端。
- `--no-sandbox` 等价于 `--sandbox danger-full-access --sandbox-backend none`，与这两个选项互斥。
- `/sandbox status` 查看有效策略，`/sandbox mode <mode>`、`/sandbox backend <backend>` 写入
  会话覆盖，`/sandbox reset` 清除覆盖。会话覆盖只在内存中生效。
- `kiana doctor` 报告有效模式、后端、平台与配置来源。

## 平台与后端

| 平台 | `auto` 且需要隔离时 | 显式后端 |
|---|---|---|
| Linux | bubblewrap → Landlock。两者都不可用时拒绝执行 | bubblewrap、Landlock 各自探测 |
| macOS | Seatbelt，通过固定的 `/usr/bin/sandbox-exec` 启动 | Seatbelt |
| Windows / 其他 | 需要 OS 沙箱时拒绝执行。Windows 用户可在 WSL2 中运行 Linux 版 Kiana | Windows 无原生后端 |

显式选定的后端不可用时会拒绝执行。`sandbox.backend=none` 需要有效模式为
`danger-full-access`，权限审批仍按所选权限模式执行。

Linux 自动选用 Landlock 时，进程向 stderr 打印一次降级警告。只有显式配置了沙箱的
会话才广播 `sandbox_degraded`。负载记录 `policy`、`expected`、`actual` 和
`unprotectedSubpaths`，与上一次广播相同的负载会被去重。该事件只在运行时广播，不写入会话 JSONL。

### bubblewrap

bubblewrap 探针最多阻塞 500 毫秒。成功结果在进程内缓存，失败结果 2 秒后可重试。

- `--ro-bind / /` 让整个文件系统只读；
- `--bind <root> <root>` 逐层打开可写根；
- `--ro-bind <subpath> <subpath>` 重新保护 `.git` / `.kiana`；
- `--tmpfs /tmp` 提供命令私有临时目录；
- `--unshare-user --unshare-pid --unshare-ipc`，禁止网络时加 `--unshare-net`；
- `--new-session` 让命令脱离调用方终端（防止终端转义/TIOCSTI 注入）；
- `--cap-drop ALL`。

挂载命名空间遮蔽 `HOME_CREDENTIALS` 与 `DAEMON_PATHS` 中的默认路径，包括 `~/.kiana/keys`、`~/.cache/kiana/codemode`、Docker、Podman 和 containerd 的套接字，以及从环境变量定位的凭据与套接字。 [默认不可读路径](../crates/kiana-sandbox/src/unreadable.rs)

### Landlock

- 按路径白名单限制读取与写入，默认排除凭据与守护进程套接字等受保护路径；
- ruleset 在**每次 `spawn`** 时按当时的策略重建，构造 manager 之后才创建/替换的
  可写根仍然可写；
- 写掩码包含 `MAKE_CHAR` / `MAKE_BLOCK`，但可写根的 path rule 不授予它们，
  因此可写根内也不能 `mknod` 设备节点；
- ABI 5+ 还处理 `IOCTL_DEV`：只有标准设备（`/dev/null` 等）显式放行 ioctl；
- `TMPDIR`、`TMP`、`TEMP` 指向 `/tmp/.kiana-landlock-<uid>/session-XXXXXX` 下的同一会话临时目录。`read_only` 策略也为这个目录保留写权限，沙箱管理器释放时尝试清理；
- ABI 4+ 处理 `BIND_TCP` / `CONNECT_TCP`，策略禁止网络时不添加网络规则；
- ABI < 4 且策略禁止网络时拒绝启用（fail-closed）；
- Landlock 的网络规则处理 TCP bind/connect，禁网策略还使用 seccomp 限制创建 socket。

### macOS Seatbelt

Seatbelt 强制执行指定的可写根与只读子路径。沙箱管理器创建 `/private/tmp/.kiana-sandbox-XXXXXX` 下的会话临时目录，设置 `TMPDIR`、`TMP`、`TEMP` 并在释放时尝试清理。平台取舍见
[ADR-017](implementation/kiana-v1/ADR-017-SANDBOX-PLATFORM.md)。

## 使用

```bash
kiana --sandbox workspace-write --add-dir /data/shared
```

程序化：

```rust
use std::sync::Arc;
use kiana_sandbox::{SandboxManager, SandboxPolicy};
use kiana_tools::bash::{BashToolOptions, create_bash_tool_definition};

let cwd = std::env::current_dir()?;
let sandbox = Arc::new(SandboxManager::new(
    SandboxPolicy::workspace_write(&cwd),
    cwd.clone(),
));
let definition = create_bash_tool_definition(
    cwd.to_string_lossy().into_owned(),
    Some(BashToolOptions {
        sandbox: Some(sandbox),
        ..Default::default()
    }),
);
```

## 已知边界

- `read_only` / `workspace_write` 允许读取工作区外未受保护的宿主路径。已知敏感路径由后端按默认遮蔽或不可读规则排除。
- `.git` / `.kiana` 的保护在 bubblewrap 每次 `spawn` 构造参数时检查存在性；Landlock
  不支持减法规则，不会施加这层保护。
- **Landlock 不支持减法规则**：它只能「允许写某些根」，不能在允许写整个根之后再把
  `.git` 挖成只读。因此 `.git` / `.kiana` 保护在 bubblewrap 与 Seatbelt 下生效。Landlock
  回退只保证可写根之外的写被拒绝。可用 `SandboxManager::enforces_read_only_subpaths()`
  检查当前后端是否支持。
- 该 crate 不处理审批、命令前缀匹配、网络代理或 per-tool 规则。

## 测试

```bash
cargo nextest run -p kiana-sandbox
cargo nextest run -p kiana-tools --test bash_sandbox
```

集成测试会真实启动 `bwrap` / Landlock；后端不可用时打印原因并跳过。

## 参考

bubblewrap 的挂载顺序与「先只读绑定 `/`，再逐层打开可写根」的模型来自
`reference_project/codex/codex-rs/sandboxing` 与 `linux-sandbox`（Apache-2.0）。
Kiana 侧重新实现了策略模型与命令构造，没有直接复制 Codex 的 permission profile 类型。
