# 快速开始

完成安装、首次认证与冷启动引导，快速开始使用 Kiana Desktop IDE 或终端 TUI 驾驶舱，并学会用 `kiana doctor --bundle` 排查环境问题。

## 版本说明

> `kiana --version`、`kiana-rpc --version` 与 `kiana-host --version` 输出对应二进制的
> workspace 包版本（编译期取自 `CARGO_PKG_VERSION`）。正式发布包随附 `kiana`、`kiana-rpc`、
> `kiana-host` 三个核心二进制、`CHANGELOG.md`、`LICENSE`、`NOTICE` 以及三平台 Desktop IDE
> 安装包。

## 1. 安装

发布产物由 `.github/workflows/release.yml` 构建并附带 `SHA256SUMS` 与 SBOM 清单。也可以直接
[从源码构建](#13-从源码构建备选)。

| 平台 | CLI 归档 | Desktop 安装包 | 沙箱说明 |
| --- | --- | --- | --- |
| Linux x86_64 | `kiana-<tag>-linux-x86_64.tar.gz` | `.AppImage` / `.deb` | bubblewrap / Landlock（依赖宿主环境） |
| macOS arm64 | `kiana-<tag>-macos-aarch64.tar.gz` | `.dmg` | seatbelt（或显式关闭） |
| macOS x86_64 | `kiana-<tag>-macos-x86_64.tar.gz` | `.dmg` | seatbelt（或显式关闭） |
| Windows x86_64 | `kiana-<tag>-windows-x86_64.zip` | `.msi` | 请求 OS 沙箱时按 fail-closed 返回 `Unsupported` |

每个 CLI 压缩包内包含：

- `kiana`（Windows 为 `kiana.exe`）：CLI / TUI 交互式与无头主程序；
- `kiana-rpc`（`kiana-rpc.exe`）：强制以 `--mode rpc` 启动的协议入口（用法见 [CLI 参考](cli.md#输出模式)）；
- `kiana-host`（`kiana-host.exe`）：本地 HTTP / stdio / ACP 宿主，驱动 Desktop IDE 与双端控制面。

### 使用安装脚本

在仓库根目录运行对应平台的脚本。省略版本时使用最新发布，也可以通过 `--version` / `-Version`
指定具体 tag。

Linux / macOS 使用 [`scripts/install.sh`](../../scripts/install.sh)：

```bash
bash scripts/install.sh --version v1.0.0
export PATH="${KIANA_INSTALL_ROOT:-$HOME/.kiana}/bin:$PATH"
kiana --version
```

Windows PowerShell 使用 [`scripts/install.ps1`](../../scripts/install.ps1)：

```powershell
.\scripts\install.ps1 -Version v1.0.0
$root = if ($env:KIANA_INSTALL_ROOT) { $env:KIANA_INSTALL_ROOT } else { Join-Path $HOME '.kiana' }
$env:Path = "$(Join-Path $root 'bin');$env:Path"
kiana --version
```

| 设置 | 作用 |
| --- | --- |
| `KIANA_INSTALL_ROOT` | 安装根目录，默认 `~/.kiana` |
| `KIANA_RELEASE_PUBLIC_KEY` | 可选，由可信渠道提供的 32 字节 Ed25519 公钥，编码为 64 个十六进制字符。设置后脚本验证 `manifest.json.sig` |
| `KIANA_INSTALL_BASE_URL` | 包含平台归档与 `SHA256SUMS` 的 HTTPS 或绝对 `file://` 目录，覆盖默认地址 |
| `--version TAG` / `-Version TAG` | 选择具体版本，例如 `v1.0.0`，实际 tag 以发布页为准 |

脚本默认使用 `SHA256SUMS` 验证下载归档的 SHA-256。配置 `KIANA_RELEASE_PUBLIC_KEY` 后，脚本用 `manifest.json.sig` 验证 `manifest.json` 的 Ed25519 签名，并核对归档摘要与签名清单及 `SHA256SUMS` 一致。请通过独立可信渠道取得公钥。版本文件位于 `releases/<version>`，入口位于安装根目录下的 `bin`。

### 1.1 手动下载与校验 SHA256

以 Linux x86_64 为例（其他平台替换 `PLATFORM` 与 `TAG`）：

```bash
TAG=v1.0.0
PLATFORM=linux-x86_64
BASE="https://github.com/shirosoralumie648/kiana/releases/download/${TAG}"
curl -LO "${BASE}/kiana-${TAG}-${PLATFORM}.tar.gz"
curl -LO "${BASE}/SHA256SUMS"

# Linux 校验
sha256sum -c SHA256SUMS --ignore-missing

# macOS（无 sha256sum 时）
shasum -a 256 "kiana-${TAG}-${PLATFORM}.tar.gz"
grep -F "kiana-${TAG}-${PLATFORM}.tar.gz" SHA256SUMS
```

Windows PowerShell：

```powershell
$Tag = "v1.0.0"
$Platform = "windows-x86_64"
$Base = "https://github.com/shirosoralumie648/kiana/releases/download/$Tag"
Invoke-WebRequest -Uri "$Base/kiana-$Tag-$Platform.zip" -OutFile "kiana-$Tag-$Platform.zip"
Invoke-WebRequest -Uri "$Base/SHA256SUMS" -OutFile "SHA256SUMS"
(Get-FileHash "kiana-$Tag-$Platform.zip" -Algorithm SHA256).Hash.ToLower()
Get-Content SHA256SUMS | Select-String "windows-x86_64"
```

哈希必须完全一致；不一致时不要运行。

### 1.2 解压并加入 PATH

Linux / macOS：

```bash
tar -xzf "kiana-${TAG}-${PLATFORM}.tar.gz"
mkdir -p ~/.local/bin
for bin in kiana kiana-rpc kiana-host; do
  install -m 755 "kiana-${TAG}-${PLATFORM}/${bin}" "$HOME/.local/bin/${bin}"
done
export PATH="$HOME/.local/bin:$PATH"
hash -r
kiana --version
```

Windows PowerShell：

```powershell
Expand-Archive -Path "kiana-$Tag-$Platform.zip" -DestinationPath .
$dir = (Resolve-Path "kiana-$Tag-$Platform").Path
$env:Path = "$dir;$env:Path"
kiana.exe --version
```

### 1.3 从源码构建（备选）

需要 Rust stable（edition 2024，MSRV 1.97）：

```bash
git clone https://github.com/shirosoralumie648/kiana.git
cd kiana
cargo build --release -p kiana-coding-agent -p kiana-host
./target/release/kiana --version
./target/release/kiana-host --version
```

构建产物位于 `target/release/kiana`、`target/release/kiana-rpc` 和 `target/release/kiana-host`。

## 2. 首次启动：Desktop IDE 与 TUI 向导

### 2.1 Desktop IDE 冷启动

启动 Kiana Desktop（或在本地运行 `kiana-host --protocol http` 并连接桌面界面）后，可直接打开任意本地代码目录，无需先创建或选择 Work 即可开始对话：

1. **Trust Folder（目录信任）**：打开尚未受信的目录时，工作台顶部显示非阻塞的目录信任横幅。确认 **Trust Folder** 前，项目本地设置（`.kiana/settings.json`）、项目 MCP 与项目 Hooks 均保持隔离，避免打开陌生仓库时执行未授权代码。
2. **Active Model 与本机 Ollama 自动检测**：
   - 若已通过环境变量或 `<agentDir>/auth.json` 配置云端 provider，工作台自动选中活跃模型（Active Model）。
   - 若尚未配置云端 API Key，Desktop 模型设置内置 **Ollama（`http://127.0.0.1:11434/v1`）**、**LM Studio**、**vLLM** 与任意 OpenAI 兼容网关预设，可一键通过 `/v1/models` 发现本地已拉取模型并执行 **Preflight 预检**，验证连通性与工具调用能力后立即开始对话。
3. **打开即编码**：左侧文件树、中央 Monaco 编辑器（接入共享 `kiana-lsp`）、底部 `ghostty-web` 终端、Git `@pierre/diffs` 差异视图与右侧 Glass-Box Cockpit 抽屉同屏联动，详见 [Desktop IDE 与外部 IDE 集成](ide.md)。

### 2.2 TUI 统一首次启动向导

在终端使用默认 `<agentDir>`（`~/.kiana/agent`，未设置 `KIANA_CODING_AGENT_DIR`）且尚无 `settings.json` 时，首次运行 `kiana` 会进入统一首次启动向导：

| 步骤 | 内容 |
| --- | --- |
| 1. 主题与界面 | 选择 `system` / `dark` / `light`（移动高亮实时预览）及语言偏好 |
| 2. 模型与认证 | 自动列出已就绪模型（含本机已发现模型）供设为默认；若暂无凭据，给出各 provider 环境变量、`/login` 或 `/model` 中 `Ctrl+D` 发现本地网关的指引，可选“稍后配置”跳过 |
| 3. 匿名用量 | 选择是否分享匿名使用数据 |

向导每一步均可按 `Esc` 跳过，不阻塞进入主会话，也不强行写入配置文件；非交互模式（`-p`、`--mode json`、`--serve` 或非 TTY 管道）自动跳过向导。需要显式关闭向导时可设置：

```bash
KIANA_FIRST_RUN=off kiana
```

只有精确的 `off` 生效。向导提交后结果写入 `<agentDir>/settings.json`。

## 3. 模型认证与凭据

`kiana` 发起云端模型请求前需要对应 provider 凭据（本机 Ollama / vLLM 等无鉴权端点除外）。凭据来源按优先级为：显式 `--api-key` > 已保存凭据（`/login` 或 `kiana auth login`，保存在 `auth.json` 或系统钥匙串）> 环境变量 / 云凭据链。

### 3.1 用环境变量认证并自检

以 Anthropic 为例：

```bash
export ANTHROPIC_API_KEY="sk-ant-..."
kiana auth check --provider anthropic --no-refresh
# ready
```

`kiana auth check` 的退出码与状态一一对应：

| 输出 | 含义 | 退出码 |
| --- | --- | --- |
| `ready` | 找到可用凭据 | `0` |
| `not_ready` | provider 存在，但没有配置凭据 | `1` |
| `invalid` | 运行时或读取失败，无法判断 | `2` |

加上 `--json` 便于脚本读取：

```bash
kiana auth check --provider anthropic --no-refresh --json
# {"status":"ready","provider":"anthropic","authType":"api_key"}
```

`--no-refresh` 表示检查时不刷新过期 OAuth；`--credentials` 会额外输出凭据（注意勿贴入公开日志）。

### 3.2 CLI 与交互式登录

```bash
# 从 stdin 安全写入 API key（不落命令历史）
printf '%s' "$OPENAI_API_KEY" | kiana auth login --provider openai --api-key-stdin

# 查看当前认证状态与凭据后端
kiana auth status --json

# 导出凭据给外部客户端
kiana auth print-api-key --provider openai
kiana auth print-bearer-token --provider openai-codex --min-expiry 1h
```

交互模式内也可以直接输入 `/login <provider>` 完成 API Key 或 OAuth 登录，用 `/logout` 移除已保存凭据。

### 3.3 常见 provider 环境变量

| Provider | 环境变量 |
| --- | --- |
| Anthropic | `ANTHROPIC_API_KEY`、`ANTHROPIC_AUTH_TOKEN`、`ANTHROPIC_OAUTH_TOKEN` |
| OpenAI | `OPENAI_API_KEY` |
| Azure OpenAI | `AZURE_OPENAI_API_KEY`，配合 `AZURE_OPENAI_BASE_URL` 或 `AZURE_OPENAI_RESOURCE_NAME` |
| DeepSeek | `DEEPSEEK_API_KEY` |
| Google Gemini | `GEMINI_API_KEY` |
| Groq / xAI / Mistral | `GROQ_API_KEY`、`XAI_API_KEY`、`MISTRAL_API_KEY` |
| OpenRouter | `OPENROUTER_API_KEY` |
| Amazon Bedrock | `AWS_PROFILE` / `AWS_ACCESS_KEY_ID` + `AWS_SECRET_ACCESS_KEY` / `AWS_BEARER_TOKEN_BEDROCK` + `AWS_REGION` |
| Cloudflare | `CLOUDFLARE_API_KEY` + `CLOUDFLARE_ACCOUNT_ID`（AI Gateway 另需 `CLOUDFLARE_GATEWAY_ID`） |

完整 provider 清单与自定义网关配置（`models.json` / `models.d/*.json` 与 `/v1/models` 发现）见 [模型与 provider](models-and-providers.md) 与 [CLI 参考](cli.md#环境变量)。

不想修改环境变量时，可用 `--api-key` 仅对单次进程传参（不写入磁盘）：

```bash
kiana --model anthropic/claude-sonnet-4-5 --api-key "sk-ant-..." -p "你好"
```

## 4. 第一次终端交互与一次性运行

先确认可用模型，再在项目目录启动：

```bash
kiana --list-models
cd ~/code/my-project
kiana
```

进入 TUI 透明驾驶舱后（默认 `regular` 主屏模式，完整保留终端滚动缓冲）：

| 操作 | 说明 |
| --- | --- |
| 输入文字后按 `Enter` | 发送消息给模型 |
| `Alt+B` | 打开 / 收起右侧 Inspector Drawer（Plan / Changes / Acceptance / Context X-Ray） |
| `Alt+W` | 切换焦点到 Inspector Drawer（不劫持输入框打字；`Esc` 返回输入框） |
| `Alt+K` | 打开 Command Palette 命令面板 |
| `Alt+O` | 展开 / 折叠最近 ExecCell 工具详情 |
| `Alt+S` | 立即纠偏（Steer）正在运行的步骤或决策卡 |
| `!<command>` / `!!<command>` | 执行 shell 命令（`!!` 排除出模型上下文） |
| `@path` | 把文件内容或图片作为附件加入消息 |
| `/model` 或 `Ctrl+L` | 打开统一模型管理器（`Tab` 思考档位、`Ctrl+D` 发现模型、`Ctrl+P` 预检） |
| `/hotkeys` | 查看当前真实生效的全部快捷键 |
| `/settings` | 切换界面语言（`ui.locale`）、回答语言（`output_language`）、主题与压缩设置 |
| `Ctrl+D`（空输入框）或 `/quit` | 退出 `kiana` |

会话默认自动保存（`--no-session` 或 `--ephemeral` 除外）。下次可用 `kiana --continue` 继续当前目录最近的会话，或 `kiana --resume` 从列表选择；详见 [CLI 参考](cli.md#会话) 与 [交互模式（TUI）](interactive-mode.md)。

### 4.1 一次性运行（`-p`）与结构化流输出

```bash
# 一次性文本输出
kiana -p "List all .rs files in src/"

# 提示以短横线开头时用 -- 结束选项解析
kiana -p -- "- Summarize these points"

# 从管道读取输入
cat README.md | kiana -p "Summarize this"

# 附带文件或图片
kiana @prompt.md @image.png "Explain this diagram"

# JSONL 事件流输出（供 CI 或 SDK 消费）
kiana --output-format stream-json -p "List the top-level directories" > events.jsonl
```

### 4.2 选择模型与思考级别

```bash
kiana --list-models
kiana --model sonnet:high "Solve this"
kiana --model anthropic/claude-opus-4-6:max "Deep architecture audit"
kiana --provider openai --model gpt-4o-mini
kiana --thinking xhigh
kiana --models claude-sonnet,claude-haiku,gpt-4o
```

思考档位共 7 级：`off`、`minimal`、`low`、`medium`、`high`、`xhigh`、`max`（True Ultra）。超出所选模型支持上限时会自动保守收窄，并在界面如实标出请求档位与生效档位。

## 5. 环境诊断与脱敏诊断包（`kiana doctor`）

遇到配置、模型、权限、沙箱或日志异常时，先运行只读诊断命令：

```bash
# 运行只读环境检查（全部 OK/WARN 返回 0，有 FAIL 返回 1）
kiana doctor

# 严格模式（任何 WARN 或 FAIL 均返回 1，适合 CI）
kiana doctor --strict

# 输出机器可读 JSON 诊断报告
kiana doctor --json

# 查看所有已注册环境变量来源（凭据自动脱敏为 ***）
kiana doctor --env

# 预览将打包的文件清单与脱敏统计（不写磁盘）
kiana doctor --bundle-preview

# 导出脱敏后的离线 ZIP 诊断包（用于提交 Issue 或排障）
kiana doctor --bundle /tmp/kiana-diagnostics.zip
```

`kiana doctor --bundle` 全程离线采集，自动对 API Key、Bearer Token、代理凭据和隐私主目录路径进行脱敏，且不会把 `auth.json` 原始凭据写入归档。Desktop IDE 设置页亦提供等价的预览与一键导出入口。

## 6. 常用权限模式与配置目录

`--permission-mode` 默认值为 `workspace`（配合 `workspace-write` 沙箱形成默认安全基线）：

| 模式 | 行为 |
| --- | --- |
| `workspace`（默认） | 工作区内读/写/可静态分析执行允许；区外与不可分析调用询问；MCP 询问；无 UI 时询问转拒绝 |
| `read-only` | 仅允许工作区内读；写、执行命令、网络、MCP 全部拒绝 |
| `default` | 读自由；写、执行命令、网络、MCP 先询问 |
| `accept-edits` | 工作区内编辑直接允许；区外写、执行、网络、MCP 先询问 |
| `bypass` | 放行大部分工具调用（仅在完全受控的可信环境使用） |

非交互模式没有审批 UI，`Ask` 默认按拒绝处理；需要自动放行单次 `Ask` 时可配合 `--yes`（`Deny` 与危险命令规则依然生效），或使用 `--allow` / `--deny` / `--ask` 精细化规则，详见 [权限与审批](permissions.md)。

主要配置文件位置（`<agentDir>` 默认 `~/.kiana/agent`，可用 `KIANA_CODING_AGENT_DIR` 覆盖）：

| 用途 | 位置 |
| --- | --- |
| 全局设置 | `<agentDir>/settings.json` |
| 自定义模型与扩展目录 | `<agentDir>/models.json` 与 `<agentDir>/models.d/*.json` |
| 项目设置 / 本地覆盖 | `<cwd>/.kiana/settings.json` / `<cwd>/.kiana/settings.local.json`（受信后加载） |
| 会话存储 | `<agentDir>/sessions/--<cwd>--/<timestamp>_<session-id>.jsonl` |
| 凭据存储 | `<agentDir>/auth.json`（或系统钥匙串，见 `credentials.store`） |
| MCP 配置 | `<agentDir>/mcp.json`；受信项目还会读 `<cwd>/.kiana/mcp.json` |

也可以用 `kiana config get|set|unset|explain|validate|schema` 直接读写或解释任意配置项，无需手改 JSON。

## 7. 限制与排查

| 现象 | 原因 / 处理 |
| --- | --- |
| `kiana: command not found` | 当前 shell 未将安装目录加入 `PATH`，或未执行 `hash -r`；重新导出 `PATH` 或重开终端 |
| 冷启动无云端 API Key | 可直接启动本机 Ollama，并在 Desktop 模型设置或 TUI `/model`（按 `Ctrl+D`）发现本地模型 |
| `auth check` 返回 `not_ready` | 环境变量未导出到当前进程，或 provider 名称拼错；加 `--json` 查看 `reason` |
| `-p` 里写文件或执行命令被拒绝 | 非交互模式无审批 UI；改用 `--permission-mode accept-edits`、`--allow` 或 `--yes` |
| 启动期网络慢或处于隔离网 | 使用 `kiana --offline` 或 `KIANA_OFFLINE=1` 关闭启动期网络操作 |
| 项目本地 `.kiana/` 设置未生效 | 项目尚未受信；在 Desktop 点击 **Trust Folder**，或在 CLI 使用 `--approve` / 交互式 `/trust` |
| 需要提交排障材料 | 先运行 `kiana doctor --bundle-preview` 核对清单，再用 `kiana doctor --bundle /tmp/diag.zip` 导出 |

## 相关页面

- [交互模式（TUI）](interactive-mode.md)：Glass-Box Cockpit 快捷键、抽屉与斜杠命令
- [Desktop IDE 与外部 IDE 集成](ide.md)：本地 Agent-native IDE、Monaco + `kiana-lsp`、`@pierre/diffs` 与 `ghostty-web`
- [模型与 provider](models-and-providers.md)：M0 三层模型配置、`/v1/models` 发现与 True Ultra 思考档位
- [CLI 参考](cli.md)：完整 flag、子命令、`kiana-host --protocol http` 与退出码
- [权限与审批](permissions.md)：审批作用域、规则语法与持久化
- [故障排查](troubleshooting.md)：按现象排查启动、权限、沙箱与宿主问题
