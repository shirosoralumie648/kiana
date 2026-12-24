# kiana-sandbox

`kiana-sandbox` 把 `bash` 命令包进一个受控的执行环境。它只回答「这条命令在什么沙箱里跑」，
不回答「用户是否允许」；审批与 per-tool 规则由 `kiana-policy` 负责。

## 策略

| 策略 | 读 | 写 | 网络 |
|---|---|---|---|
| `SandboxPolicy::read_only()` | 受保护路径之外的可读宿主文件 | bubblewrap 私有 `/tmp`。Seatbelt 和 Landlock 提供会话临时目录 | 禁止 |
| `SandboxPolicy::workspace_write(root)` | 受保护路径之外的可读宿主文件 | 配置的可写根和沙箱临时目录。bubblewrap 与 Seatbelt 强制保护只读子路径 | 禁止 |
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

System、Managed、Enterprise 层可以收紧策略。只读权限模式把执行策略限制为
`read-only`。Project 和 Local 层只在项目受信时参与合并。没有配置 `sandbox.*` 或选择沙箱参数时，
才读取旧的 `KIANA_SANDBOX_POLICY`、`KIANA_SANDBOX` 和 `KIANA_BWRAP`。兼容旧配置而关闭 OS 后端时，
报告会显示相应警告，进程内权限及写入门禁仍继续执行。

- `--sandbox <mode>` 选择模式，`--sandbox-backend <backend>` 选择后端。
- `--no-sandbox` 等价于 `--sandbox danger-full-access --sandbox-backend none`，与这两个选项互斥。
- 原生终端使用 `/permissions report`。文本打印模式的 `/sandbox status` 查看有效策略，
  `/sandbox mode <mode>`、`/sandbox backend <backend>` 写入会话覆盖，`/sandbox reset` 清除覆盖。
  会话覆盖只在内存中生效。
- `kiana doctor` 报告有效模式、后端、平台与配置来源。

## 平台与后端

| 平台 | `auto` 且需要隔离时 | 显式后端 |
|---|---|---|
| Linux | bubblewrap → Landlock。两者都不可用时拒绝执行 | bubblewrap、Landlock 各自探测 |
| macOS | Seatbelt，通过固定的 `/usr/bin/sandbox-exec` 启动 | Seatbelt |
| Windows / 其他 | 需要 OS 沙箱时拒绝执行 | Windows relay 使用 Job Object 监督子进程，原生 Windows 无 OS 沙箱后端 |
| WSL | WSL2 使用 Linux 后端并保护 `/run/WSL` 与 `/mnt/wslg/distro` | WSL1 拒绝需要隔离的命令 |

显式选定的后端不可用时会拒绝执行。`sandbox.backend=none` 需要有效模式为
`danger-full-access`，权限审批仍按所选权限模式执行。

Linux 自动从 bubblewrap 降级到 Landlock 时，沙箱报告列出原后端、有效后端和失去只读保护的子路径。
显式配置了沙箱的会话还会广播 `sandbox_degraded`。负载记录 `policy`、`expected`、`actual` 和
`unprotectedSubpaths`，与上一次广播相同的负载会被去重。该事件只在运行时广播，不写入会话 JSONL。

### bubblewrap

- `--ro-bind / /` 让整个文件系统只读；
- `--bind <root> <root>` 逐层打开可写根；
- `--ro-bind <subpath> <subpath>` 重新保护 `.git` / `.kiana`；
- `--tmpfs /tmp` 提供命令私有临时目录；
- `--unshare-user --unshare-pid --unshare-ipc`，禁止网络时加 `--unshare-net`；
- `--new-session` 让命令脱离调用方终端（防止终端转义/TIOCSTI 注入）；
- `--cap-drop ALL`。默认凭据与守护进程套接字通过受保护挂载隐藏。Linux seccomp 限制危险系统调用和禁网策略所涉及的套接字操作。

### Landlock

- 读取规则排除默认凭据、已知守护进程套接字和其他配置的受保护路径。写入使用可写根白名单；
- ruleset 在**每次 `spawn`** 时按当时的策略重建，构造 manager 之后才创建/替换的
  可写根仍然可写；
- 写掩码包含 `MAKE_CHAR` / `MAKE_BLOCK`，但可写根的 path rule 不授予它们，
  因此可写根内也不能 `mknod` 设备节点；
- ABI 5+ 还处理 `IOCTL_DEV`：只有标准设备（`/dev/null` 等）显式放行 ioctl；
- `read_only` 策略仍有管理器提供的私有会话临时目录，`TMPDIR`、`TMP` 与 `TEMP` 指向同一处；
- ABI 4+ 处理 `BIND_TCP` / `CONNECT_TCP`，策略禁止网络时不添加网络规则；
- ABI < 4 且策略禁止网络时拒绝启用（fail-closed）；
- Landlock 网络规则针对 TCP。禁网下还有 seccomp 套接字限制。bubblewrap 提供独立网络命名空间。

### macOS Seatbelt

Seatbelt 强制执行可写根、只读子路径和凭据路径规则。管理器在 `/private/tmp/.kiana-sandbox-XXXXXX`
创建会话私有临时目录，通过 `TMPDIR`、`TMP`、`TEMP` 注入子进程，并在释放时尝试清理。系统共享的
`/private/tmp` 与 `/private/var/tmp` 受到额外规则约束。平台取舍见 [ADR-017](../decisions/ADR-017-SANDBOX-PLATFORM.md)。

### 托管网络代理

宿主调用 `SandboxPolicy::with_managed_proxy` 配置代理规则。当前传输限于通过探测的 Linux bubblewrap
隔离网络。子进程使用专用 loopback 代理，目标由宿主校验和拨号。下层不能满足隔离或传输条件时拒绝启动。
应用进程的普通 HTTP 代理设置与这条沙箱出口独立。见 [ADR-W09](../decisions/ADR-W09.md)。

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

- `read_only` 与 `workspace_write` 按后端限制已知凭据和 IPC 路径，例如 SSH/AWS、Kiana 凭据和 Docker 套接字。其余允许读取的宿主文件仍可见，读取范围不会自动收窄到工作区。
- 接入 `ExecutionPolicy` 读取门禁时，受保护的读取会返回 `UNREADABLE_PATH`。凭据文件名匹配和后端 OS 路径约束的区别见 [用户指南](../user/sandbox.md#受保护的读取路径)。
- `.git` 与 `.kiana` 的只读保护在 bubblewrap 与 Seatbelt 生效。Landlock 无法在已授权的可写根里再按子路径扣减写权限。用 `SandboxManager::enforces_read_only_subpaths()` 查询有效后端。
- `kiana-policy` 负责审批、命令前缀和工具规则。沙箱处理已解析的执行、文件路径与网络约束。

## 测试

```bash
cargo nextest run -p kiana-sandbox
cargo nextest run -p kiana-tools --tests -- bash_sandbox::
```

集成测试会真实启动 `bwrap` / Landlock；后端不可用时打印原因并跳过。

## 参考

bubblewrap 的挂载顺序与「先只读绑定 `/`，再逐层打开可写根」的模型来自
`reference_project/codex/codex-rs/sandboxing` 与 `linux-sandbox`（Apache-2.0）。
Kiana 侧重新实现了策略模型与命令构造，没有直接复制 Codex 的 permission profile 类型。
