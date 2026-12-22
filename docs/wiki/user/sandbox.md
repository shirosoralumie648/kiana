# 沙箱与执行隔离

本页讲 kiana 如何把 shell 命令、MCP stdio 子进程和文件写入限制在一个受控环境里，以及如何选择策略、后端和排查失败。沙箱只回答「这条命令在什么环境里跑」，不回答「用户是否允许」；审批与规则属于 [权限与审批](permissions.md)。两层可以独立开启，推荐同时使用。

## 快速开始

```bash
kiana --sandbox workspace-write
kiana --sandbox read-only
kiana --sandbox workspace-write --sandbox-backend bubblewrap
```

默认工作区权限模式为会话 shell 使用 `workspace-write`。只读权限模式会把沙箱收紧到
`read-only`，即使设置或命令行请求了更宽的模式。需要显式关闭 OS 隔离时使用
`--no-sandbox`，它与 `--sandbox`、`--sandbox-backend` 互斥。

原生终端用 `/permissions report` 查看沙箱状态。文本打印模式用 `kiana -p '/sandbox status'` 查看有效模式、后端、平台、可用性与原因。`/sandbox mode <mode>`、`/sandbox backend <backend>` 与 `/sandbox reset` 也由文本打印模式处理，覆盖只保存在该会话的内存中。

## 常用操作

### 为 shell 启用工作区隔离

```bash
kiana --sandbox workspace-write
```

这条策略同时作用于模型发起的 `bash`、`powershell`、会话接口 `execute_bash` 以及 TUI 里 `!command` 的默认本地执行路径；它们共用同一个会话级 `SandboxManager`。如果扩展通过 `user_bash` 事件提供了自己的 `operations`，执行环境由扩展负责。

### 添加可写根

```bash
kiana --sandbox workspace-write --add-dir /data/shared
```

或在 settings 里写：

```json
{
  "sandbox": {
    "mode": "workspace-write",
    "filesystem": {
      "writableRoots": ["/data/shared"],
      "readOnlySubpaths": ["/data/shared/releases"]
    }
  }
}
```

`--add-dir` 与 `permissions.addDirs` 只在 `workspace-write` 策略下扩展可写根；`read-only` 策略会忽略它们。它们同时扩展权限层 `accept-edits` 的「工作区内」范围。

### MCP stdio

MCP stdio 子进程的沙箱按下面的顺序解析：

1. 扩展显式传入的 `SandboxManager`。
2. 进程级默认沙箱；`kiana` 启动时按有效权限模式安装。
3. `SandboxManager::from_env`：`KIANA_SANDBOX_POLICY` 构造策略，`KIANA_SANDBOX` 选择后端或关闭。

按权限模式安装的默认策略：

| 权限模式 | MCP stdio 默认策略 |
| --- | --- |
| `read-only` | `read-only` |
| `workspace` | `workspace-write`（cwd 与 `--add-dir` 作为可写根） |
| `default` | `workspace-write`（cwd 与 `--add-dir` 作为可写根） |
| `accept-edits` | `workspace-write`（cwd 与 `--add-dir` 作为可写根） |
| `bypass` | `danger-full-access` |

两个覆盖规则：

- 用户显式设置了非空的 `KIANA_SANDBOX_POLICY` 时，不再安装进程级默认，直接按该环境变量构造；此时它优先于权限模式。
- `KIANA_SANDBOX=none` 会关闭沙箱安装，stdio 子进程直接启动。

进程级默认只把 CLI `--add-dir` 并入可写根；settings 的 `permissions.addDirs` 只影响会话 shell 与文件工具，不参与这次 MCP 默认策略计算。该默认值在进程内只安装一次（`OnceLock`），同一进程的后续会话沿用第一次的 manager；运行期切换权限模式**不会**更新它。SDK/嵌入式宿主不经过 `kiana` 的安装点，必须显式注入 `SandboxManager` 或设置 `KIANA_SANDBOX_POLICY`，否则 MCP stdio 按宿主权限启动（宿主责任，不属于默认安全基线覆盖范围）。

HTTP MCP 传输没有子进程，不经过这一层。后端不可用时 stdio 传输启动失败，不会静默回退到无沙箱启动。

### cron 受管脚本

cron 的受管脚本只按环境变量启动：`KIANA_SANDBOX_POLICY` 决定策略，`KIANA_SANDBOX` 决定后端。

- 设置了策略：脚本通过 `SandboxManager` 启动，并按当前平台探测后端。需要隔离而后端不可用时拒绝执行。
- 未设置策略：退化为宿主机 `sh`。

cron 是无人值守执行，没有交互式审批通道；它不读取权限模式，也不经过权限引擎的「询问」。脚本路径必须位于受管目录内，绝对路径、`..` 与符号链接逃逸会被拒绝。

### 只读会话

```bash
kiana --permission-mode read-only
```

权限模式 `read-only` 会为 bash、PowerShell、`execute_bash` 和文件写入门禁显式选择 `read-only` 沙箱策略，不依赖 `KIANA_SANDBOX_POLICY`。MCP stdio 是例外：显式的 `KIANA_SANDBOX_POLICY` 或 `KIANA_SANDBOX=none` 仍优先于权限模式。

即使 `KIANA_SANDBOX=none` 关闭了 OS 级后端，权限层仍会拒绝写与执行，文件写入门禁也继续使用只读策略，不会因为后端关闭而放行。

## 参考

### 策略

| 策略 | 读 | 写 | 网络 | 说明 |
| --- | --- | --- | --- | --- |
| `read-only` | 可读取未受保护的宿主路径 | bubblewrap 的私有 `/tmp` 或 Seatbelt、Landlock 的会话临时目录 | 禁止 | bubblewrap 的 tmpfs 随沙箱退出清理 |
| `workspace-write` | 可读取未受保护的宿主路径 | 可写根和沙箱临时目录。`.git` / `.kiana` 在 bubblewrap 和 Seatbelt 下保持只读 | 禁止 | 可写根默认包含会话 cwd，可由 `--add-dir` 或 `permissions.addDirs` 扩展 |
| `danger-full-access` | 全盘 | 全盘 | 允许 | 不做任何隔离 |

### 设置与兼容环境变量

| 设置 | 默认值 | 用途 |
| --- | --- | --- |
| `sandbox.mode` | `auto` | 模式可选 `auto`、`read-only`、`workspace-write`、`danger-full-access` |
| `sandbox.backend` | `auto` | 后端可选 `auto`、`bubblewrap`、`landlock`、`seatbelt`、`none` |
| `sandbox.bwrapPath` | `null` | bubblewrap 的绝对路径 |
| `sandbox.filesystem.writableRoots` | `[]` | 附加可写根，与权限工作区和 CLI 目录合并 |
| `sandbox.filesystem.readOnlySubpaths` | `[]` | 附加只读子路径 |
| `sandbox.filesystem.protectDefaults` | `true` | 默认保护各可写根下的 `.git` 和 `.kiana` |
| `sandbox.network.enabled` | `false` | 网络开关，覆盖范围取决于后端 |

工作区路径使用绝对路径。项目的两层设置在受信后才生效。管理员策略和只读权限模式
能够收紧会话策略，`sandbox.backend=none` 需要有效模式为 `danger-full-access`。

没有任何有效层声明 `sandbox` 时，会话兼容 `KIANA_SANDBOX_POLICY`（模式）、
`KIANA_SANDBOX`（Linux 后端或 `none`）和 `KIANA_BWRAP`（bubblewrap 路径）。
迁移后，类型化配置优先。完整配置规则见 [沙箱实现](../reference/sandbox.md)。

### 平台矩阵

| 平台 | 自动后端 | 显式后端与不可用场景 |
| --- | --- | --- |
| Linux | bubblewrap → Landlock | 显式后端不可用时拒绝执行 |
| macOS | `macos-seatbelt` | 使用固定的 `/usr/bin/sandbox-exec`，沙箱管理器使用 `/private/tmp/.kiana-sandbox-XXXXXX` 下的会话临时目录 |
| Windows / 其他 | 需要沙箱时拒绝执行 | Windows 用户可以通过 WSL2 使用 Linux 后端 |

### 自动降级到 Landlock

自动选择时，如果 bubblewrap 不可用（未安装、容器里没有 user namespace，或探针失败）而 Landlock 可用，沙箱会**降级**到 Landlock 继续执行，而不是直接拒绝命令：

- stderr 打印一次进程级警告，例如：

  ```text
  warning: sandbox degraded: `linux-bubblewrap` is unavailable, using the weaker `linux-landlock` backend for policy `workspace-write`; these protected subpaths are no longer read-only inside writable roots: `/work/.git`, `/work/.kiana`; install bubblewrap with your package manager (Debian/Ubuntu: apt install bubblewrap; Fedora: dnf install bubblewrap; Arch: pacman -S bubblewrap) for full protection, or set KIANA_SANDBOX=none to run unsandboxed (that removes all filesystem and network isolation, so only do it for commands you trust)
  ```

- 同一个进程只打印一次，不会每条命令刷屏；每个新进程（每次启动 `kiana`）会再提示一次。
- 显式配置过沙箱的会话广播 `sandbox_degraded`，字段为 `policy`、`expected`、`actual`
  与 `unprotectedSubpaths`。相同负载不会连续广播，事件不会写入会话 JSONL。未显式配置
  的会话仅有 stderr 警告。
降级的实际含义：

- `workspace-write`：可写根之外的写仍然被拒绝，但可写根内的 `.git` / `.kiana` **不再只读**。需要这层保护时应安装 bubblewrap。
- `read-only`：Landlock 仅开放会话临时目录写入，其他宿主路径保持只读或不可访问。
- 网络：Landlock 的网络规则覆盖 TCP bind/connect，禁网策略还使用 seccomp 限制创建 socket。

降级只发生在自动选择上：

- 显式选择 `sandbox.backend=bubblewrap` 时，bubblewrap 不可用会直接报错（`BackendUnavailable`），不会静默换成 Landlock。
- 显式选择 `sandbox.backend=landlock` 视为调用方已知情接受弱隔离，不会打印降级警告，也不会产生 `sandbox_degraded` 事件。
- 想消除自动降级警告：安装 bubblewrap；或在确认可以接受弱隔离后显式选择 `--sandbox-backend landlock`。

两种后端都不可用时才 fail-closed。错误文本（`BackendUnavailable` / `INVALID_CONFIG` 的 reason）会给出可操作指引：

- 安装 bubblewrap：Debian/Ubuntu `apt install bubblewrap`、Fedora `dnf install bubblewrap`、Arch `pacman -S bubblewrap`；
- 内核支持时，`--sandbox-backend landlock` 显式选择较弱的写隔离。
- `--no-sandbox` 移除 OS 级文件系统与网络隔离。

bubblewrap 探针最多阻塞 500 毫秒。成功结果在进程内缓存，失败结果 2 秒后可重试。

### bubblewrap 后端

bubblewrap 通过挂载命名空间构造环境，参数顺序大致为：

- `--ro-bind / /`：先把整个文件系统只读绑定。
- `--dev /dev`、`--proc /proc`：提供最小设备与进程视图。
- `--tmpfs /tmp`：默认给命令私有临时目录；cwd 位于 `/tmp` 时会再把真实目录挂回。
- `--bind <root> <root>`：逐个打开可写根。
- `--ro-bind <subpath> <subpath>`：重新保护 `.git` / `.kiana`；目标不存在时用只读 tmpfs 占位。
- `--unshare-user`、`--unshare-pid`、`--unshare-ipc`；禁止网络时追加 `--unshare-net`。
- `--new-session`、`--die-with-parent`、`--cap-drop ALL`、`--chdir <cwd>`。

bubblewrap 遮蔽 `HOME_CREDENTIALS` 与 `DAEMON_PATHS` 中的默认路径，包括 `~/.kiana/keys`、`~/.cache/kiana/codemode`、Docker、Podman 和 containerd 的套接字，以及从环境变量定位的凭据与套接字。其他宿主路径仍可读取。 [默认不可读路径](../../../crates/kiana-sandbox/src/unreadable.rs)

### Landlock 后端

Landlock 是 Linux 的 unprivileged LSM，使用路径白名单限制敏感文件读取与写入：

- 默认排除凭据与守护进程套接字等受保护路径，白名单中的根和会话临时目录可写。
- ruleset 在每次 `spawn` 时按当下策略重建，构造 manager 之后才创建或替换的可写根仍然可写。
- 写掩码包含设备节点创建位，但可写根不授予它们，因此可写根内也不能 `mknod`。
- 要求 ABI 3 及以上（ABI 3 才有 `TRUNCATE`）；策略禁止网络时要求 ABI 4 及以上（ABI 4 才有 TCP bind/connect 位）。不满足时拒绝启用。
- ABI 5 及以上处理 `IOCTL_DEV`，只对标准设备放行 ioctl。
- Landlock 的网络规则处理 TCP bind/connect，禁网策略还使用 seccomp 限制创建 socket。
- 没有减法规则，`.git` / `.kiana` 的只读保护在 bubblewrap 和 Seatbelt 下生效。
- `TMPDIR`、`TMP`、`TEMP` 指向 `/tmp/.kiana-landlock-<uid>/session-XXXXXX` 下的同一会话临时目录。`read-only` 策略也为这个目录保留写权限。沙箱管理器释放时尝试清理该目录。

### 权限模式与沙箱的映射

| 权限模式 | bash / powershell / `execute_bash` | `write` / `edit` / `apply_patch` 写入门禁 | MCP stdio | cron 脚本 |
| --- | --- | --- | --- | --- |
| `read-only` | 强制 `read-only` | 拒绝写入 | `read-only` | 只按环境变量 |
| `workspace` / `accept-edits` | `auto` 解析为 `workspace-write` | 限于可写根和保护规则 | `workspace-write`（cwd + `--add-dir`） | 只按环境变量 |
| `default` | 未配置沙箱时沿用工作区隔离基线 | 按会话有效沙箱策略检查 | `workspace-write`（cwd + `--add-dir`） | 只按环境变量 |
| `bypass` | `auto` 解析为 `danger-full-access`，显式模式可以收紧 | 按会话有效沙箱策略检查 | `danger-full-access` | 只按环境变量 |

补充：

- 沙箱可以比权限层更严格。权限层批准了一次写入，不代表沙箱会允许：`workspace-write` 之外的路径仍会被 `OUTSIDE_WORKSPACE` 拒绝。
- 文件写入工具本身是进程内操作，没有独立的 OS 沙箱；它们与 shell 共用同一份 `ExecutionPolicy` 做前置路径门禁。
- 修改权限模式会重算会话执行策略并重建内建工具定义，新策略对后续调用生效。

### 统一执行策略与拒绝码

`ExecutionPolicy::resolve` 是 shell、MCP 子进程与文件写入的共同入口。工具名与输入形状必须匹配，否则 fail-closed：

| 工具名 | 输入形状 |
| --- | --- |
| `bash` / `powershell` / `execute_bash` | shell |
| `mcp` / `mcp_stdio` | MCP 子进程 |
| `write` / `edit` / `apply_patch` | 文件写入 |
| `read` | 文件读取 |

拒绝时返回稳定错误码：

| 错误码 | 含义 |
| --- | --- |
| `INVALID_CONFIG` | 沙箱配置非法（例如无法识别的 `KIANA_SANDBOX_POLICY`） |
| `UNKNOWN_TOOL` | 没有为该工具定义执行策略 |
| `TOOL_INPUT_MISMATCH` | 工具名与输入形状不匹配（调用方错误） |
| `NO_WRITE_PATHS` | 文件写入没有给出任何目标路径 |
| `PATH_UNRESOLVED` | 路径无法解析（符号链接环、权限等） |
| `READ_ONLY` | 只读策略下尝试写入 |
| `OUTSIDE_WORKSPACE` | 目标在所有可写根之外 |
| `PROTECTED_PATH` | 目标位于 `.git` / `.kiana` 内 |

`read` 不受写策略限制：三种策略下读取都允许，这与 bubblewrap/Landlock「全盘可读、限制写」的语义一致。

文件写入的路径检查会先解析符号链接，包括悬空链接与嵌套链接；无法解析时拒绝，不做猜测。大小写不敏感的平台上按大小写不敏感比较。

### 执行状态

沙箱中的 shell 通过 relay 监督进程报告结果：

| 状态 | 含义 | 调用方应做什么 |
| --- | --- | --- |
| `ConfirmedExit { code, signal }` | 拿到确定退出状态 | 相信退出码；信号终止时按 `128 + signal` |
| `Unconfirmed { reason }` | 命令已启动，但 relay 被外部杀死，状态未知 | 命令可能已经执行，不要自动重试；先检查工作区 |
| `BackendUnavailable { reason }` | 后端不可用或启动失败，命令没有执行 | 修复后端后可以重试 |
| `Interrupted { reason }` | 命令确认启动前被中断，命令没有执行 | 可以重新发起 |

工具错误文本会带状态名，例如：

```text
BackendUnavailable: The command was not executed: the sandbox backend is unavailable (...). Do not fall back to running it unsandboxed.
```

超时或中止发生在 relay 已经启动命令之后时，错误文本会追加 `|unconfirmed`，例如 `timeout:30|unconfirmed`、`aborted|unconfirmed`。非沙箱路径仍然直接 spawn，信号按 `128 + signal` 折算成退出码。

### 文件写入门禁

`write` 与 `edit` 的检查在文件变更队列的锁内执行，顺序为：

1. `ExecutionPolicy::resolve` / `resolve_write_target`：解析真实路径，检查可写根与受保护子路径。
2. read-before-write：已存在的普通文件必须在本会话读过。
3. `edit` 额外检查截断读是否覆盖了要修改的行。

相关错误文本：

| 文本 | 含义 |
| --- | --- |
| `ReadBeforeEdit: ... has not been read in this session` | 没有先读就修改已存在的文件 |
| `ReadBeforeEdit: ... has only been partially read` | 只读了部分内容却整文件覆盖 |
| `FileChangedSinceRead (FILE_CHANGED_SINCE_READ): ...` | 读完之后文件被外部修改 |
| `READ_RANGE_NOT_SEEN: ...` | 截断读没有看到要修改的行 |
| `READ_NOT_TEXT: ...` | 读取的是图片等非文本内容，不能用于 edit/write |
| `PRIOR_READ_VERIFICATION_FAILED: ...` | 无法验证读记录（例如 inode 为 0），fail-closed |

新文件不需要先读。成功写入后会以写出的字节重建读基线。

## 诊断与排查

运行 `kiana doctor` 查看 `mode=`、`backend=`、`platform=` 和 `origin=`。原生终端用 `/permissions report`，文本打印用 `kiana -p '/sandbox status'` 查看会话解析出的状态。后端不可用时请结合下面的系统检查与错误原因定位。

### 检查环境变量

```bash
printenv KIANA_SANDBOX_POLICY KIANA_SANDBOX KIANA_BWRAP
```

在没有类型化沙箱配置时，检查这些兼容变量是否改变了有效策略。

### 检查 bubblewrap

```bash
command -v bwrap
bwrap --version
```

`bwrap --version` 只能确认程序存在，不能证明用户命名空间可用。仓库使用的探针等价于：

```bash
bwrap --die-with-parent \
  --ro-bind / / --dev /dev --proc /proc \
  --unshare-user --unshare-pid --unshare-ipc \
  --cap-drop ALL -- /bin/sh -c true
```

退出码为 0 才表示探针通过。探针还需要 `/bin/sh` 或 `true` 可执行；找不到时会判为不可用。

### 检查 Landlock

```bash
uname -r
cat /sys/kernel/security/lsm 2>/dev/null
```

第二行在 securityfs 已挂载时会列出启用的 LSM；包含 `landlock` 表示内核启用了该模块。代码还会查询 Landlock ABI：低于 3 时拒绝启用；策略禁止网络时低于 4 也拒绝启用。

### 解读工具错误

| 现象 | 可能原因 |
| --- | --- |
| `INVALID_CONFIG: ... unrecognized KIANA_SANDBOX_POLICY value ...` | 策略拼写错误（文件工具路径）；改成 `read-only` / `workspace-write` / `danger-full-access`，或修复环境变量 |
| `BackendUnavailable: ... unrecognized KIANA_SANDBOX_POLICY value ...` | 策略拼写错误（shell 路径）；同样需要修正环境变量 |
| `BackendUnavailable: ... no working bubblewrap or Landlock backend ...` | 显式指定的后端不可用（`KIANA_SANDBOX=bwrap` / `landlock` 失败时不会自动换后端）；安装 bubblewrap，或改用自动选择、`KIANA_SANDBOX=none` |
| `BackendUnavailable: ... bubblewrap is not installed ... and Landlock is not available ...` | 自动选择且两种后端都不可用；按错误文本安装 bubblewrap（附常见发行版包名），或显式 `KIANA_SANDBOX=landlock` / `none` |
| `OUTSIDE_WORKSPACE: ... is outside the writable roots` | 写入目标不在 cwd / `--add-dir` / `permissions.addDirs` 内 |
| `PROTECTED_PATH: ... .git/.kiana cannot be modified` | 目标位于可写根内的 `.git` / `.kiana` |
| `READ_ONLY: ... the sandbox policy is read-only` | 当前策略是只读，不能写文件 |
| `Unconfirmed: ... may have already executed ...` | relay 被外部杀死；不要自动重试，先检查工作区 |

## 限制与排查

- **全盘可读**：`read-only` 与 `workspace-write` 都只限制写与网络，不限制读取与执行。需要限制读取时要扩展挂载策略，当前没有对应配置项。
- **Unix socket 不受保护**：文件只读不阻止 `connect(2)`；bubblewrap 不隐藏宿主的 `/var/run/docker.sock` 等 socket。
- **Landlock 较弱**：不保护 `.git` / `.kiana`，不覆盖 UDP、ICMP、Unix socket，且 `read-only` 下 `/tmp` 也是只读。自动选择在 bubblewrap 不可用时会降级到 Landlock（stderr 一次性警告，显式配置时也有 `sandbox_degraded` 事件）；显式选择的后端失败时不降级。
- **平台范围**：Linux 可用 bubblewrap 或 Landlock，macOS 使用 Seatbelt，Windows 需要隔离时请使用 WSL2。
- **文件写入不是 OS 沙箱**：`write` / `edit` / `apply_patch` 使用进程内前置检查，检查与真实写入之间仍有 TOCTOU 窗口；只有 shell（含配置了策略的 cron 受管脚本）与 MCP 子进程走 OS 级隔离。
- **read-before-write 有成本**：写入门禁会把文件读入内存并计算哈希，大文件上的写入有额外 I/O 开销。
- **MCP 残余**：提前返回的 CLI 子命令（例如 `kiana mcp ...`、package、config）不经过默认沙箱安装点；部分 MCP 错误路径只返回文本，不带结构化状态；扩展 JS 的 `user_bash` 不解析 `executionStatus`。
- **没有 bubblewrap 时的 MCP 行为**：`default` / `accept-edits` 的 MCP 默认策略是 `workspace-write`，带 `.git` / `.kiana` 保护。bwrap 不可用时自动选择会降级到 Landlock：stdio 服务器仍能启动，但 `.git` / `.kiana` 不再只读，stderr 有一次性降级警告。需要完整保护时安装 bubblewrap；`KIANA_SANDBOX=bwrap` 则直接失败而不是降级；`KIANA_SANDBOX=none` 会完全关闭沙箱（有风险）。
- **MCP 默认不看 local 层**：MCP 的进程级默认沙箱按启动期 `SettingsManager` 的全局/受信项目 `permissions` 与 CLI flag 计算，不读取 `settings.local.json` 里的 `permissions.mode`；项目未受信任时项目层也不参与。
- **cron 没有审批**：cron 只按环境变量（`KIANA_SANDBOX_POLICY` 与 `KIANA_SANDBOX`）隔离，不读取权限模式；未设置策略时脚本直接在宿主机运行。
- **bwrap 探针缓存**。成功结果保留到进程退出或显式清理缓存，失败结果在 2 秒内复用。

## 相关页面

- [权限与审批](permissions.md)
- [设置（settings）](settings.md)
- [内置工具](tools.md)
- [MCP 服务器](mcp.md)
- [故障排查](troubleshooting.md)
