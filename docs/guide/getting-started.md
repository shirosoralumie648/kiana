# 快速开始

使用安装脚本或手动校验发布包，完成第一次认证和运行。

## 版本说明

> `kiana --version` 输出 `0.1.0`，与 workspace 包版本（根 `Cargo.toml` 的
> `[workspace.package] version`）一致。该值由 `crates/kiana-core/src/config.rs` 的 `VERSION`
> 常量在编译期取自 `CARGO_PKG_VERSION`，不存在单独的 TS 兼容版本号。
> `v0.1.0-alpha` 只是本地产物目录名，不是 git tag。

当前本机验证范围是 Linux x86_64。发布 workflow（`.github/workflows/release.yml`）会为
macOS（arm64 / x86_64）与 Windows x86_64 构建产物，但这些平台尚未本机实测，且沙箱不可用
（见下）。

## 1. 安装

发布产物由 `.github/workflows/release.yml` 在推送 `v*` tag 时构建，并上传到
[GitHub Releases](https://github.com/shirosoralumie648/kiana/releases)。每个平台一个压缩包，
release 页面另附一个 `SHA256SUMS`。

如果发布页还没有对应平台的资产，可以[从源码构建](#14-从源码构建备选)。

| 平台 | 产物 | 沙箱 |
| --- | --- | --- |
| Linux x86_64 | `kiana-<tag>-linux-x86_64.tar.gz` | bubblewrap / Landlock（依赖宿主环境） |
| macOS arm64 | `kiana-<tag>-macos-aarch64.tar.gz` | 不可用（fail-closed） |
| macOS x86_64 | `kiana-<tag>-macos-x86_64.tar.gz` | 不可用（fail-closed） |
| Windows x86_64 | `kiana-<tag>-windows-x86_64.zip` | 不可用（fail-closed） |

> **非 Linux 平台沙箱不可用。** `kiana-sandbox` 只有 Linux 后端；在 macOS/Windows 上请求
> 沙箱会返回 `Unsupported` 并按 fail-closed 失败，不会退化成无隔离执行。发布包可以运行，
> 但没有沙箱隔离；这些平台也尚未本机实测。

每个压缩包内是 `kiana`（主程序）和 `kiana-rpc`（强制以 `--mode rpc` 启动的入口，供编辑器插件
和脚本集成使用；用法见 [CLI 参考](cli.md#输出模式)）。Windows 包内是 `kiana.exe` 与
`kiana-rpc.exe`。

### 使用安装脚本

在仓库根目录运行对应平台的脚本。省略版本时使用 GitHub Releases 的最新发布，也可以指定 tag。

Linux/macOS 使用 [`scripts/install.sh`](../../scripts/install.sh) 的 `--version` 参数。

```bash
bash scripts/install.sh --version v0.1.0-alpha
export PATH="${KIANA_INSTALL_ROOT:-$HOME/.kiana}/bin:$PATH"
kiana --version
```

Windows PowerShell 使用 [`scripts/install.ps1`](../../scripts/install.ps1) 的 `-Version` 参数。

```powershell
.\scripts\install.ps1 -Version v0.1.0-alpha
$root = if ($env:KIANA_INSTALL_ROOT) { $env:KIANA_INSTALL_ROOT } else { Join-Path $HOME '.kiana' }
$env:Path = "$(Join-Path $root 'bin');$env:Path"
kiana --version
```

| 设置 | 作用 |
| --- | --- |
| `KIANA_INSTALL_ROOT` | 安装根目录，默认 `~/.kiana` |
| `KIANA_INSTALL_BASE_URL` | 包含平台归档与 `SHA256SUMS` 的 HTTPS 或绝对 `file://` 目录，覆盖默认 GitHub 地址 |
| `--version TAG` / `-Version TAG` | 选择具体版本，例如 `v0.1.0-alpha`，实际 tag 以发布页为准 |

脚本先校验 `SHA256SUMS`，再将发布版本装入 `releases/<version>` 并切换 `current`。
将安装根目录的 `bin` 加入用户 `PATH` 即可在新终端使用启动器。

**签名状态（R8）**。当前发布工作流生成的 macOS 与 Windows 构建未签名，macOS 也未公证。
正式自更新分发需要先完成平台签名与公证要求。[发布流程](../release/release-process.md#7-自更新闭环)

### 1.1 下载

下文以 Linux x86_64、tag `v0.1.0-alpha` 为例（实际可用的 tag 以 Releases 页面为准）；其他
平台替换 `PLATFORM` 即可。

```bash
TAG=v0.1.0-alpha
PLATFORM=linux-x86_64
BASE="https://github.com/shirosoralumie648/kiana/releases/download/${TAG}"
curl -LO "${BASE}/kiana-${TAG}-${PLATFORM}.tar.gz"
curl -LO "${BASE}/SHA256SUMS"
```

Windows PowerShell：

```powershell
$Tag = "v0.1.0-alpha"
$Platform = "windows-x86_64"
$Base = "https://github.com/shirosoralumie648/kiana/releases/download/$Tag"
Invoke-WebRequest -Uri "$Base/kiana-$Tag-$Platform.zip" -OutFile "kiana-$Tag-$Platform.zip"
Invoke-WebRequest -Uri "$Base/SHA256SUMS" -OutFile "SHA256SUMS"
```

### 1.2 校验 SHA256

`SHA256SUMS` 为每个平台的压缩包各列一行。

Linux（GNU coreutils；`--ignore-missing` 允许只下载了其中一个平台包）：

```bash
sha256sum -c SHA256SUMS --ignore-missing
```

macOS 没有 `sha256sum` 时，用 `shasum` 计算后与 `SHA256SUMS` 中对应行比对：

```bash
shasum -a 256 "kiana-${TAG}-${PLATFORM}.tar.gz"
grep -F "kiana-${TAG}-${PLATFORM}.tar.gz" SHA256SUMS
```

Windows：

```powershell
(Get-FileHash "kiana-$Tag-$Platform.zip" -Algorithm SHA256).Hash.ToLower()
Get-Content SHA256SUMS | Select-String "windows-x86_64"
```

两行哈希必须一致；不一致时不要运行。

### 1.3 解压并加入 PATH

Linux / macOS：

```bash
tar -xzf "kiana-${TAG}-${PLATFORM}.tar.gz"
mkdir -p ~/.local/bin
install -m 755 "kiana-${TAG}-${PLATFORM}/kiana" ~/.local/bin/kiana
install -m 755 "kiana-${TAG}-${PLATFORM}/kiana-rpc" ~/.local/bin/kiana-rpc
export PATH="$HOME/.local/bin:$PATH"
hash -r
kiana --version
# 0.1.0
```

长期使用把 `export PATH="$HOME/.local/bin:$PATH"` 写进 `~/.bashrc` / `~/.zshrc`，或者把两个
二进制放到已在 `PATH` 里的目录。之后直接运行 `kiana`。

浏览器下载的未公证 macOS 构建可能被 Gatekeeper 拦截。可以使用下文的源码构建路径。

Windows PowerShell（解压后把目录加入当前会话的 `PATH`；长期使用请在“系统属性 → 环境变量”
里把该目录加入用户 `Path`，然后重开终端）：

```powershell
Expand-Archive -Path "kiana-$Tag-$Platform.zip" -DestinationPath .
$dir = (Resolve-Path "kiana-$Tag-$Platform").Path
$env:Path = "$dir;$env:Path"
kiana.exe --version
```

### 1.4 从源码构建（备选）

没有对应平台的发布包，或需要自己审计构建时：

```bash
git clone https://github.com/shirosoralumie648/kiana.git
cd kiana
cargo build --release -p kiana-coding-agent
./target/release/kiana --version
```

需要 Rust stable；`rust-toolchain.toml` 固定 stable 通道，workspace 的 MSRV 是 1.97。
构建耗时较长。产物在 `target/release/kiana` 与 `target/release/kiana-rpc`。

## 2. 首次认证

`kiana` 需要先有一个可用的模型和对应的 provider 凭据。凭据有两个来源：

1. provider 的 API key / token 环境变量；
2. 交互模式里的 `/login <provider>`，凭证保存到 `<agentDir>/auth.json`
   （默认 `~/.kiana/agent/auth.json`）。

### 2.1 用环境变量认证

以 Anthropic 为例：

```bash
export ANTHROPIC_API_KEY="sk-ant-..."
kiana auth check --provider anthropic --no-refresh
# ready
```

`kiana auth check` 的退出码和文本输出是一一对应的：

| 输出 | 含义 | 退出码 |
| --- | --- | --- |
| `ready` | 找到可用凭据 | `0` |
| `not_ready` | provider 存在，但没有配置凭据 | `1` |
| `invalid` | 运行时/读取失败，无法判断 | `2` |

加上 `--json` 便于脚本读取：

```bash
kiana auth check --provider anthropic --no-refresh --json
# {"status":"ready","provider":"anthropic","authType":"api_key"}
```

缺少凭据时：

```bash
kiana auth check --provider anthropic --no-refresh --json
# {"status":"not_ready","provider":"anthropic","reason":"credentials_not_configured"}
```

`--no-refresh` 表示不刷新过期 OAuth。默认情况下 `check` 会刷新过期 OAuth；不希望在检查时产生
网络请求就显式加上它。

`--credentials` 让 `check` 把凭据也打印出来（或在 JSON 中包含 `credentials` 字段）。注意不要把
带凭据的输出贴到日志里。

### 2.2 打印凭据给外部客户端

`auth print-api-key` / `auth print-bearer-token` 会把“真实请求会使用的凭据”原样写到 stdout，
适合给外部客户端使用：

```bash
kiana auth print-api-key --provider anthropic
kiana auth print-bearer-token --provider anthropic --min-expiry 1h
```

`--min-expiry` 只用于 `print-bearer-token`，取值形如 `30m`、`1h`，默认 `30m`。两个打印命令都要求
至少给出 `--provider` 或 `--model`。

### 2.3 交互式登录

进入交互模式后：

```text
/login anthropic
```

按提示完成认证。`/logout` 删除已保存的 provider 认证。所有 `/login` 写入的凭据都在
`~/.kiana/agent/auth.json`；可用 `KIANA_CODING_AGENT_DIR` 改变 agent 目录。

### 2.4 常见 provider 环境变量

| Provider | 环境变量 |
| --- | --- |
| Anthropic | `ANTHROPIC_API_KEY`、`ANTHROPIC_AUTH_TOKEN`、`ANTHROPIC_OAUTH_TOKEN` |
| OpenAI | `OPENAI_API_KEY` |
| Azure OpenAI | `AZURE_OPENAI_API_KEY`，配合 `AZURE_OPENAI_BASE_URL` 或 `AZURE_OPENAI_RESOURCE_NAME`；可选 `AZURE_OPENAI_API_VERSION`、`AZURE_OPENAI_DEPLOYMENT_NAME_MAP` |
| DeepSeek | `DEEPSEEK_API_KEY` |
| Google Gemini | `GEMINI_API_KEY` |
| Groq | `GROQ_API_KEY` |
| xAI | `XAI_API_KEY` |
| OpenRouter | `OPENROUTER_API_KEY` |
| Mistral | `MISTRAL_API_KEY` |
| Amazon Bedrock | `AWS_PROFILE`、`AWS_ACCESS_KEY_ID`、`AWS_SECRET_ACCESS_KEY`、`AWS_BEARER_TOKEN_BEDROCK`、`AWS_REGION` |
| Cloudflare | `CLOUDFLARE_API_KEY` + `CLOUDFLARE_ACCOUNT_ID`；AI Gateway 还需要 `CLOUDFLARE_GATEWAY_ID` |

完整列表（包括 Cerebras、Fireworks、Together、Baseten、ZAI、MiniMax、Moonshot、OpenCode、Kimi、
Meta、Qwen Token Plan、Xiaomi MiMo 等）见 `kiana --help` 的 Environment Variables 段，或
[CLI 参考](cli.md#环境变量)。

### 2.5 一次性 API key

不想改环境变量时，可以用 `--api-key` 把 key 传给本次运行；它不会写入磁盘：

```bash
kiana --model anthropic/claude-sonnet-4-5 --api-key "sk-ant-..." -p "你好"
```

`--api-key` 没有默认值；不写时从 provider 对应的环境变量读取。

### 2.6 认证检查失败怎么排查

| 现象 | 排查 |
| --- | --- |
| `not_ready` + `credentials_not_configured` | 环境变量没有导出到当前进程，或 provider 名称拼错。先在同一 shell 里用 `env` 查看 `API_KEY`，再重跑 `kiana auth check --provider <provider> --no-refresh --json` |
| `ready` 但请求模型仍失败 | 模型目录里没有该模型，或所选模型不属于该 provider。先 `kiana --list-models` 确认可用模型 |
| `invalid` | 读取 auth 文件或模型运行时失败；检查 `~/.kiana/agent` 权限与 JSON 文件是否损坏 |

## 3. 第一次交互

先确认至少有一个可用模型：

```bash
kiana --list-models
```

然后在一个项目目录里启动：

```bash
cd ~/code/my-project
kiana
```

### 3.1 首次启动向导

官方发行版、使用默认 agent 目录（未设置 `KIANA_CODING_AGENT_DIR`）、且还没有
`<agentDir>/settings.json` 时，第一次以交互模式启动会先显示首次启动向导。它按三步收集配置：

| 步骤 | 内容 |
| --- | --- |
| 1. 主题 | 选择 `system` / `dark` / `light`；移动高亮即实时预览 |
| 2. 模型与认证 | 已探测到可用模型时选择默认模型，提交后写入 `defaultProvider` / `defaultModel`；没有可用模型时列出各 provider 的环境变量或 `/login` 指引，可以选“稍后配置”跳过 |
| 3. 匿名用量 | 选择是否分享匿名使用数据 |

每一步都可以按 Esc 跳过整个向导：跳过时走既有的自动模型选择与默认设置，不阻塞启动，也不写
任何设置。模型与认证步骤只读取本地 `auth.json`、环境变量和已缓存的模型目录，不发起网络请求。
非交互模式（`-p`、`--mode json`、`--serve`，以及 stdin/stdout 不是终端时的自动降级）不会显示
向导。

想完全关闭向导，启动时设置：

```bash
KIANA_FIRST_RUN=off kiana
```

只有精确的 `off` 生效（`0`、`false`、`OFF` 都不关闭）。向导提交后写入
`<agentDir>/settings.json`；需要重新体验时，先备份再删除该文件。

### 3.2 交互界面

进入交互界面后：

| 操作 | 说明 |
| --- | --- |
| 输入文字后按 Enter | 发送消息给模型 |
| `Ctrl+D`（编辑器为空时） | 退出 `kiana` |
| `Ctrl+C` | 清空当前编辑器内容 |
| `!<command>` | 在 shell 中执行命令，结果进入上下文 |
| `!!<command>` | 执行命令，但把该命令排除出上下文 |
| `@path` | 把文件内容（图片则作为图片附件）加入消息 |

常用斜杠命令：

| 命令 | 作用 |
| --- | --- |
| `/model` | 打开模型设置，也可在编辑器中按 `Ctrl+L` |
| `/settings` | 打开设置菜单，在 **Language** 一行按回车或空格可切换到简体中文 |
| `/login <provider>` | 配置 provider 认证 |
| `/trust` | 保存当前项目的信任决定 |
| `/session` | 查看当前会话信息与统计 |
| `/compact` | 手动压缩会话上下文 |
| `/quit` | 退出 `kiana` |

会话会自动保存（`--no-session` 除外）。下次可以用 `kiana --continue` 继续当前目录最近的会话，或
`kiana --resume` 从列表中选择；详见 [CLI 参考](cli.md#会话)。

首次在某个项目里运行，如果项目带有项目本地资源（`.kiana/settings.json`、项目扩展等），
`kiana` 可能会询问是否信任该项目。单次运行的信任覆盖用 `--approve` / `--no-approve`；
希望以后都信任，用 `/trust` 或设置 `defaultProjectTrust`。项目未受信时，项目本地设置和
`.kiana/mcp.json` 不会被读取。

如果 stdin 或 stdout 不是终端（例如在 CI、脚本或重定向里运行），`kiana` 会自动退化为非交互的
print 模式；需要明确非交互时请直接使用 `-p`。

进入交互模式后，`/memory status` 查看持久记忆状态，`/sandbox status` 查看当前沙箱模式和后端，
`/fast` 查看本会话的快速模式状态。可用 `kiana --memory` 启用记忆，并在支持快速模式的模型上用
`/fast on` 或 `/fast off` 修改本会话的状态。[持久记忆](memory.md) · [沙箱](sandbox.md) · [交互模式](interactive-mode.md)

## 4. 一次性运行（`-p`）

`--print` / `-p` 处理完 prompt 后退出：

```bash
kiana -p "List all .ts files in src/"
```

提示以 `-` 开头时，先用 `--` 结束选项解析：

```bash
kiana -p -- "- Summarize these points"
```

从管道读取输入：

```bash
cat README.md | kiana -p "Summarize this"
```

`@file` 参数：

```bash
kiana @prompt.md @image.png "What color is the sky?"
```

输出 JSON 事件流（每行一个 JSON 对象）：

```bash
kiana --mode json -p "List the top-level directories" > events.jsonl
```

`-p` 的约定：

- stdout 只包含最终 assistant 文本（text 模式），日志、警告和错误走 stderr；
- 正常结束退出码 `0`；请求出错、被中止、输出达到 token 上限或预算上限时退出码 `1`；
- `--mode json` 输出会话头和完整事件流，适合脚本消费；
- 非交互模式没有审批 UI，见下一节。

### 4.1 选择模型与思考级别

```bash
kiana --list-models                      # 列出可用模型
kiana --model sonnet:high "Solve this"   # 模型 pattern + thinking 简写
kiana --model anthropic/claude-sonnet-4-5
kiana --provider openai --model gpt-4o-mini
kiana --thinking high
kiana --models claude-sonnet,claude-haiku,gpt-4o
```

`--provider` 必须和 `--model` 一起用；单独给 `--provider` 会报错。`--models` 定义 Ctrl+P 可循环的
模型范围，支持 glob（如 `github-copilot/*`）和模糊匹配。

当前如果未配置 `KIANA_API_BASE_URL`，只使用内置与已缓存的模型目录；`kiana --list-models` 可能只
列出内置或已缓存的少量模型。需要更多 provider/model 时，配置模型目录（见 [设置](settings.md)）。

## 5. 常用权限模式

`--permission-mode` 接受五个值；不显式指定时使用 `workspace`（默认安全基线）：

| 模式 | 行为 |
| --- | --- |
| `workspace`（默认） | 工作区内读/写/可静态分析执行允许；区外与不可分析调用询问；MCP 询问；无 UI 时询问转拒绝 |
| `read-only` | 只允许工作区内读；区外读、写、执行命令、网络、MCP 工具全部拒绝 |
| `default` | 读自由；写、执行命令、网络、MCP 工具先询问 |
| `accept-edits` | 工作区内编辑直接允许；工作区外写入、执行命令、网络、MCP 工具先询问 |
| `bypass` | 所有工具调用都放行，不再询问（只在可信环境使用） |

```bash
kiana --permission-mode workspace
kiana --permission-mode read-only -p "Review the code in src/"
kiana --permission-mode default
kiana --permission-mode accept-edits
kiana --permission-mode bypass
```

> 当前实现：权限层默认启用（`workspace` + `workspace-write` 沙箱）。只有显式
> `permissions.mode: "off"` 或 `KIANA_PERMISSIONS=off` 才会关闭权限层；不要用
> `--permission-mode default` 代替默认值——它保留旧的“区外读自由、所有写/执行询问”
> 语义，会弱化读边界。

### 5.1 规则与额外目录

`--allow` / `--deny` 可以重复使用。规则支持 `tool:`、`command:`、`path:` 前缀，也可以直接写
工具名、命令或路径：

```bash
kiana --allow 'command:git status'
kiana --deny 'path:~/secrets'
kiana --allow 'tool:mcp__*'
kiana --add-dir ../shared-lib
```

命令规则只对简单命令做前缀匹配；复合命令、重定向、命令替换会按更严格的规则处理。
`--allow` / `--deny` 只影响当前进程，不会写回 `settings.json`。

### 5.2 配置优先级

```text
--permission-mode / --allow / --deny（命令行）
  > settings 的 permissions 对象
  > KIANA_PERMISSIONS / KIANA_PERMISSION_MODE（环境变量）
```

settings 的 `permissions.mode` / `permissions.defaultMode` 决定该对象里的模式；只要 settings 的
`permissions` 对象生效（包含规则或目录），环境变量就不再参与。`--add-dir` 只追加可写根，不会单独
启用权限层。

环境变量示例：

```bash
KIANA_PERMISSIONS=read-only kiana
```

### 5.3 非交互模式的限制

print/json 模式没有审批 UI：`Ask` 默认按拒绝处理。加 `--yes` / `-y` 可以把这种无 UI 的 `Ask`
当作 Allow once（每次都会留下 `permission_decided` 审计事件）；它不是 bypass，`Deny` 规则、
灾难性命令检查与权限模式仍然优先。

- 只读任务：`--permission-mode read-only`。
- 需要工作区内写文件：`--permission-mode accept-edits`。
- 需要执行命令或访问网络：显式写 `--allow` 规则、加 `--yes`，或在可信环境使用
  `--permission-mode bypass`。

完整规则、持久化和审批作用域见 [权限与审批](permissions.md)。

## 6. 文件与目录

`<agentDir>` 默认是 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖。

| 用途 | 位置 |
| --- | --- |
| 全局设置 | `<agentDir>/settings.json`（默认 `~/.kiana/agent/settings.json`） |
| 项目设置 | `<cwd>/.kiana/settings.json` |
| 项目本地设置 | `<cwd>/.kiana/settings.local.json`（参与 `permissions`、`hooks` 等分层合并；类型化 Settings 键不读取；仅项目受信任时加载） |
| 会话 | `<agentDir>/sessions/--<cwd>--/<timestamp>_<session-id>.jsonl` |
| 认证 | `<agentDir>/auth.json` |
| MCP | `<agentDir>/mcp.json`；受信项目还会读 `<cwd>/.kiana/mcp.json` |
| 项目配置目录 | `<cwd>/.kiana/` |

会话目录优先级：`--session-dir` > `KIANA_CODING_AGENT_SESSION_DIR` > settings 的 `sessionDir` >
默认值。设置项的完整列表与分层规则见 [设置](settings.md)。

## 7. 限制与排查

| 现象 | 原因 / 处理 |
| --- | --- |
| `kiana: command not found` | 当前 shell 没有执行过 `export PATH=...`，或 `hash -r` 没重跑；重新打开终端或重新导出 |
| 非交互运行提示没有模型并退出 `1` | 先 `kiana --list-models` 确认模型可用，再用 `--model` 指定；`--serve` 在非交互启动时同样要求有可用模型 |
| `auth check` 一直 `not_ready` | 环境变量没有导出到当前进程，或 provider 名称不对；用 `--json` 看 `reason` |
| `-p` 里写文件/执行命令被拒绝 | print 模式没有审批 UI；改用 `accept-edits`、`--allow`，或在可信环境用 `bypass` |
| 启动期网络请求很慢或不可用 | `KIANA_OFFLINE=1 kiana ...` 或 `--offline` 关闭启动期网络操作 |
| `/share` 查看器、远端模型目录等功能不可用 | 没有配置 `KIANA_API_BASE_URL`；`/share` 仍可创建 gist，但没有查看器链接 |
| 项目本地设置不生效 | 项目未受信；用 `--approve` 单次信任，或 `/trust` 持久化 |
| macOS/Windows 上沙箱不可用 | `kiana-sandbox` 只有 Linux 后端，非 Linux 请求按 fail-closed 返回 `Unsupported`；发布包可运行但无沙箱隔离，且这些平台尚未本机实测 |

## 相关页面

- [CLI 参考](cli.md)：完整 flag、子命令、退出码与 stdin/stdout 约定
- [设置](settings.md)：settings 键、配置分层与项目信任
- [权限与审批](permissions.md)：审批作用域、规则语法与持久化
- [会话、分支与恢复](sessions.md)：继续、恢复、fork 与导入导出
- [MCP 服务器](mcp.md)：`kiana mcp` 与 `mcp.json`
- [故障排查](troubleshooting.md)：按现象排查启动、权限、daemon 等问题
