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

TUI 里用户亲手输入的 `!command` 不需要审批，但仍按会话权限模式与沙箱策略执行：`read-only` 下的非只读命令、沙箱拒绝和安全地板会拒绝，远程项目在远端执行。命令输入框上方标明当前是沙箱内、沙箱外还是远程项目，`/permissions report` 可查看完整状态。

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

`kiana` 的标准会话创建 MCP 扩展时，会在解析项目信任后为该会话构造并传入沙箱管理器。
解析使用有效的 `sandbox.*`、权限模式和命令行选项。受信项目的 Project、Local 层可以参与，
没有配置 `sandbox.*` 或选择沙箱参数时才兼容旧环境变量。自动模式下，`read-only` 使用 `read-only`，
`workspace`、`accept-edits`、`default` 和 `bypass` 使用 `workspace-write`。可写范围还受
`--add-dir` 和 `sandbox.filesystem.writableRoots` 约束。
运行期切换权限会重算会话工具策略，stdio 子进程不会就地套用新沙箱。未受信任的项目 MCP
配置不会加载。

HTTP MCP 没有本地子进程。stdio 隔离不可用时连接失败。直接调用 `kiana mcp` 子命令和
嵌入式扩展的配置方式见 [MCP 服务器](mcp.md#沙箱)。

### cron 受管脚本

受管脚本使用只读、禁网的 OS 沙箱，唯一例外是每个任务的状态目录（定时任务根目录下的 `state/<任务 id>`）：该目录是唯一可写根，路径通过环境变量 `KIANA_CRON_STATE_DIR` 传给脚本，脚本可以在这里保存上次结果与排重记录。工作目录和其他路径仍然只读。沙箱从调度器的配置层解析后端，并强制 `workspace-write` 只写该状态目录、禁网；配置里的 `sandbox.mode`、`sandbox.filesystem` 和 `sandbox.network` 不会放宽这个限制，兼容环境变量也不会。需要隔离而后端不可用时，脚本不会启动。受管脚本无人值守，没有交互式审批通道。脚本路径须位于受管目录内，绝对路径、`..` 与符号链接逃逸会被拒绝。

### 只读会话

```bash
kiana --permission-mode read-only
```

`read-only` 把会话沙箱收紧为只读，拒绝普通写入。通过只读分类的内建 Bash 仍可执行。
标准只读沙箱默认禁网，内建网页查询按自己的网络权限规则处理。
兼容旧配置的会话如果已关闭 OS 后端，沙箱报告会明确显示，工具权限和写入门禁仍按只读策略执行。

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
| Windows / 其他 | 需要 OS 沙箱时拒绝执行 | Windows relay 用 Job Object 管理进程，不能代替 OS 沙箱 |
| WSL | WSL2 使用 Linux 后端 | WSL1 拒绝需要隔离的执行。WSL2 沙箱保护 `/run/WSL` 和 `/mnt/wslg/distro` |

### 自动降级到 Landlock

自动选择时，如果 bubblewrap 不可用（未安装、容器里没有 user namespace，或探针失败）而 Landlock 可用，沙箱会**降级**到 Landlock 继续执行，而不是直接拒绝命令：

- 原生终端的 `/permissions report` 或打印模式的 `/sandbox status` 报告实际后端和失去只读保护的路径，例如：

  ```text
    degradation: linux-bubblewrap -> linux-landlock
      unprotected subpath: /work/.git
      unprotected subpath: /work/.kiana
  ```

- `SandboxManager::summary()` 的英文诊断以 `Landlock warning — sandbox degraded:` 开头，提示挂载与 PID
  命名空间仍共享，并提示运行 `kiana doctor`。
- 显式配置过沙箱的会话广播 `sandbox_degraded`，字段为 `policy`、`expected`、`actual`
  与 `unprotectedSubpaths`。相同负载不会连续广播，事件不会写入会话 JSONL。
降级的实际含义：

- `workspace-write`：可写根之外的写仍然被拒绝，但可写根内的 `.git` / `.kiana` **不再只读**。需要这层保护时应安装 bubblewrap。
- `read-only`：Landlock 仅开放会话临时目录写入，其他宿主路径保持只读或不可访问。
- 网络：Landlock 的网络规则覆盖 TCP bind/connect。禁网策略还使用 seccomp 限制创建网络套接字。

降级只发生在自动选择上：

- 显式选择 `sandbox.backend=bubblewrap` 时，bubblewrap 不可用会直接报错（`BackendUnavailable`），不会静默换成 Landlock。
- 显式选择 `sandbox.backend=landlock` 后，报告会直接显示 Landlock 后端，没有自动降级记录。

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
- `--ro-bind <readable> <readable>`：把策略显式允许读取的单个宿主路径（例如超大 stdin 的临时文件）在私有 `/tmp` 之后只读挂回，不开放整个宿主 `/tmp`。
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

### 托管网络代理

支持隔离网络的 Linux bubblewrap 后端可以由宿主配置托管代理。允许联网的请求必须经过宿主代理的规则校验。
`sandbox.network.enabled` 控制普通的网络开关，代理由宿主单独注入。其他后端遇到托管代理要求会拒绝启动。
详见 [ADR-W09](../decisions/ADR-W09.md)。

### 批准联网与按网站放行

默认禁网策略（`NetworkPolicy::Disabled`）下，用户对 bash 联网命令选择放行后：

- **首次执行即联网**：在 Linux bubblewrap 下，一次性放行凭证或已命中的会话/项目按站规则会构造只含放行域名的 `ManagedProxyConfig`（`SandboxManager::approved_domain_proxy`），保留原文件系统读写与受保护路径隔离，把策略切换为 `ProxyOnly` 后直接运行命令。不需要先断网失败一次。凭证按工具调用 ID 存储、一次性消费，并校验命令文本与批准时一致；消费前复核取消信号、权限模式非只读、`evaluate` 非 Deny 且 `authorization_denial` 为空；项目规则每次检查 `project_trusted`。
- **安全边界在代理层强制，不在命令字符串猜测**：TLS 只允许 443，明文 HTTP 只允许 80 且必须是对该精确域名显式开过 `allow_http` 的；拒绝裸 IP、单标签或纯数字后缀等非法域名；CONNECT 强制校验 TLS ClientHello 的 SNI 等于目标域名；明文 HTTP 校验 authority/Host 一致；目标解析结果必须是公网地址且不在 DNS deny/CNAME deny 列表中，连接数字 IP 防止重绑定；代理拒绝返回非 2xx（403/502/503/504）。`seccomp` 的托管代理过滤器阻断绕过代理的直连套接字。
  - 换用 IP 地址直连或 URL 里写 IP：代理与沙箱直连限制都会拒绝。
  - 跳转到其他网站：客户端重定向后的新请求会再次经过代理 `authorize`，目标域名未放行即被拒绝。
  - 安装脚本里再联网：`postinstall` 等子进程仍在同一沙箱网络命名空间内，继承代理环境变量，直连被 seccomp 拦截；访问未放行域名同样被代理 403 拒绝。
  - 未放行网站的命令失败：沙箱内的 bash/zsh 命令前置 `set -o pipefail`（仅 `sandbox.is_some()` 且 shell 文件名为 `bash`/`zsh` 时；非沙箱路径不变），所以 `curl 未放行地址 | head` 和 `cmd1 && cmd2` 不会因为最后一步成功而返回 0。非零退出（1..=125）且请求被判定为联网命令、输出包含断网/连接失败/代理解析拒绝特征时，会识别为 `Retry::Network` 失败，结果带 `is_error = true` 并加上「沙箱拦下了这条命令：不允许联网。」，不会显示为「完成」。
- **断网 6 秒提示**：断网运行的命令如果看起来要联网（包管理器、`git`/`gh`、`curl`/`wget`/`ssh` 一类，或命令里写了网址），跑过 6 秒还没结束，会在输出里提示一次“现在不能联网，多半是在等网络”，并给出放行办法。编译、测试、`sleep` 这类跑得久但不联网的命令不提示。提示不会停掉进程，也不改变超时；命令之后自然结束时按真实退出码返回。
- **失败后的重跑卡**：按站后端（Linux bubblewrap）且命令能静态识别出尚未放行的网站时，重跑卡写明「重跑将按网站放行：<列表>」，重跑时同时放行已开启规则和这次识别出的网站；识别不出新网站（例如已放行 npm 源后安装脚本访问了别的域名）不会重复弹卡，命令按失败返回。非 bubblewrap 后端写明「当前沙箱后端不支持按网站隔离，重跑会允许本次整次联网。」；bubblewrap 但识别不出网站时写明整次联网（保留文件隔离）。重跑卡还会提示「重跑可能重复之前的操作。」；在按站后端选择「本会话允许」时记录的是域名规则，而不是整次联网。
- **平台差异（明确说明，不假装支持）**：

  | 后端 | 按网站放行 | 整次联网（FullAccess） | 说明 |
  | --- | --- | --- | --- |
  | Linux bubblewrap | 支持（托管代理 + seccomp） | 支持 | 确认框给出「仅这一次 / 本会话允许 X / 这个项目一直允许 X / 拒绝并说明原因」 |
  | Linux Landlock | 不支持 | 支持（`approved_network_retry`，保留文件隔离） | 初始确认框只给本次整次放行并注明不支持按站隔离；按站持久命令拒绝 |
  | macOS Seatbelt | 不支持（托管代理由 `with_type` 拒绝启动） | 支持（`approved_network_retry`，保留文件隔离） | 同 Landlock |
  | 无沙箱 / `danger-full-access` | 不适用 | 本身可联网 | 不发放沙箱网络凭证 |

### 权限模式与沙箱的映射

| 权限模式 | bash / powershell / `execute_bash` | `write` / `edit` / `apply_patch` 写入门禁 | MCP stdio | cron 脚本 |
| --- | --- | --- | --- | --- |
| `read-only` | 强制 `read-only` | 拒绝写入 | `read-only` | 只读、禁网 |
| `workspace` / `accept-edits` | `auto` 解析为 `workspace-write` | 限于可写根和保护规则 | `workspace-write` | 只读、禁网 |
| `default` | 未配置沙箱时沿用工作区隔离基线 | 按会话有效沙箱策略检查 | `workspace-write` | 只读、禁网 |
| `bypass` | `auto` 解析为 `danger-full-access`，显式模式可以收紧 | 按会话有效沙箱策略检查 | `workspace-write` | 只读、禁网 |

MCP 列记录自动沙箱模式。实际配置仍按 [MCP stdio](#mcp-stdio) 一节解析。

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
| `PROTECTED_PATH` | 目标位于 `.git` / `.kiana` 等受保护的只读路径内 |
| `UNREADABLE_PATH` | 读取命中沙箱保护的路径或凭据文件名 |

### 受保护的读取路径

构造沙箱时会保护主目录中的 `~/.ssh`、`~/.aws`、Kiana `auth.json`、签名密钥目录和 Docker
配置，以及已知的 Docker 等容器守护进程套接字。bubblewrap 通过挂载隐藏这些路径，Landlock
和 Seatbelt 在各自的路径规则中限制读取。各后端使用的具体清单见 [源码](../../../crates/kiana-sandbox/src/unreadable.rs)。

接入沙箱读取门禁的文件预览和子代理读取还会检查凭据文件名。需要 OS 隔离时，文件名 `.env`
及后缀 `*.pem`、`*.key` 不区分大小写，命中时报告 `UNREADABLE_PATH`。这项文件名检查
属于工具调用的前置路径策略。标准 Agent 的工具权限另有敏感路径规则。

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

### 请求重跑受限命令

退出码 128 的命令若报告的写入路径被当前沙箱策略拒绝，终端显示该报告及无可用重跑许可的提示。该提示来自命令输出与策略匹配，不能证明操作系统拒绝的原因；展开可查看完整输出。受保护的 Git 路径不因此获得写入许可。

Agent 终端识别到可处理的文件写入或联网拦截时，会显示「在沙箱外重跑这一次」。卡片会说明对原命令放宽的
限制，其余隔离继续生效。联网卡片只在适用时提供会话许可，允许范围以卡片为准。
拒绝、取消或当前策略复核失败都不会启动重跑。命令状态不确定时，先检查已有结果。
操作方法见 [在终端批准和重跑](permissions.md#在终端批准和重跑)。

### 模型看到的沙箱状态

主会话系统提示词的 `<environment>` 段会告诉模型当前生效的沙箱模式、后端、平台、可用性、降级差异、可写根、只读子路径、不可读路径、临时目录和网络状态（禁网、受管代理或全放行），以及权限模式、审批通道等环境事实。受管代理只列出允许/拒绝域名的 host 模式，不包含代理地址、账号或密钥。模型被要求在被拦截后不换路径、工具或参数重试，不关闭沙箱，也不反复重试被禁的网络操作；实际执行仍由会话策略和沙箱后端决定。

### 文件写入门禁

`write` 与 `edit` 的检查在文件变更队列的锁内执行，顺序为：

1. `ExecutionPolicy::resolve` / `resolve_write_target`：解析真实路径，检查可写根与受保护子路径。指向项目内文件的符号链接按真实目标写入并保留链接；指向项目外的链接按项目外权限询问；真正成环报 `ELOOP`。
2. read-before-write：已存在的普通文件必须在本会话读过。
3. `edit` 额外检查截断读是否覆盖了要修改的行，并按内容判断文件是否变过：只被 touch 过（内容未变）可以直接改；文件别处被外部改动但待修改段仍唯一匹配且未变时保留外部改动并提示；目标段被改过则拒绝。`write` 和 `notebook_edit` 整份覆盖仍按 mtime、大小和内容哈希复核，变了就要求重新读取。

相关错误文本：

| 文本 | 含义 |
| --- | --- |
| `ReadBeforeEdit: ... has not been read in this session` | 没有先读就修改已存在的文件 |
| `ReadBeforeEdit: ... has only been partially read` | 只读了部分内容却整文件覆盖 |
| `FileChangedSinceRead (FILE_CHANGED_SINCE_READ): ...` | 读完之后文件被外部修改（`write`/`notebook_edit` 任何变化；`edit` 目标段被改或文件身份变化） |
| `READ_RANGE_NOT_SEEN: ...` | 截断读没有看到要修改的行 |
| `READ_NOT_TEXT: ...` | 读取的是图片等非文本内容，不能用于 edit/write；会说明具体原因（如二进制或编码猜不准） |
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
| `UNREADABLE_PATH` | 读取命中受保护路径，请核对会话沙箱策略 |
| `Unconfirmed: ... may have already executed ...` | relay 被外部杀死；不要自动重试，先检查工作区 |

## 限制与排查

- OS 沙箱会保护已知敏感路径，同时允许读取许多其他宿主路径。工作区范围还取决于工具权限设置。
- Landlock 没有挂载与 PID 命名空间隔离。可写根内只读子路径的保护弱于 bubblewrap。需要严格保护时，使用可用的 bubblewrap，不要把自动降级当成相同的隔离。
- `write` / `edit` / `apply_patch` 使用进程内前置路径检查，检查与真实写入之间仍有竞态窗口。shell、受管 cron 脚本和会话内 MCP stdio 在需要隔离时由 OS 后端执行。
- `read-before-write` 检查在大文件上有额外的 I/O 和摘要计算成本。
- bubblewrap 探针成功结果缓存到进程退出或显式清理，失败结果在 2 秒内复用。

## 相关页面

- [权限与审批](permissions.md)
- [设置（settings）](settings.md)
- [内置工具](tools.md)
- [MCP 服务器](mcp.md)
- [故障排查](troubleshooting.md)
