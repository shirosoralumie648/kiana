# 快速开始

从 [Kiana v0.1.0 发布页](https://github.com/shirosoralumie648/kiana/releases/tag/v0.1.0) 选取对应平台的压缩包。已有程序可直接跳到[模型认证](#3-模型认证与凭据)。首次安装请先看[安装步骤](#1-安装)。

## 先试用个人工作台

在当前源码仓库根目录，用本机已经构建的程序和 Python 3 启动临时体验。若尚未构建，先运行 `cargo build --locked -p kiana-coding-agent --bin kiana`。

```bash
python3 scripts/try_personal_desk.py
```

在本机浏览器打开终端给出的完整链接。看看旅行手记在等哪一项相册检查，再把取票标为完成。无需登录或配置模型。这个[体验脚本](../../../scripts/try_personal_desk.py)使用临时档案，退出时清除示例。正式使用见[个人工作台指南](personal-desk-web.md)。从旧版升级时先停用旧客户端，备份 `personal-pm` 和会话目录，再按[数据兼容说明](../13-release-and-compatibility.md#personal-pm-本地数据兼容)启用新程序。

## 打开团队工作台

要先用临时档案看三个团队的分工，运行 `python3 scripts/try_personal_desk.py --team --tui`。要进入自己的工作台，运行 `kiana work`，按 `F7` 创建团队，`F4` 启动流程，`F2` 跟进交付。输入 `/web` 可同时在浏览器查看任务和流程图。查看配置和编辑团队不需要模型。发送消息和生成文字产物前，请按[组队指南](work-teams.md)配置模型。

## 版本说明

`kiana --version`、`kiana-rpc --version` 输出 `0.1.0`，`kiana-host --version` 在标准错误流中输出 `kiana-host 0.1.0`。已发布的 v0.1.0 归档包含三个 Kiana 程序、可选兼容客户端及 `CHANGELOG.md`、`LICENSE`、`NOTICE`。Agent 和 Work 终端都内置在 `kiana` 中。兼容客户端 `kiana-codex` 的源码版本、许可证与声明分别见同目录的 `CODEX-REVISION`、`CODEX-LICENSE` 和 `CODEX-NOTICE`。VS Code 扩展是跨平台的 `kiana-vscode-<版本>.vsix`，只负责启动终端。

## 1. 安装

[发布流程](../../../.github/workflows/release.yml)构建各平台压缩包并附带 `SHA256SUMS` 与 SBOM 清单。也可以直接
[从源码构建](#13-从源码构建备选)。

| 平台 | CLI 归档 | VS Code 扩展 | 沙箱说明 |
| --- | --- | --- | --- |
| Linux x86_64 | `kiana-<tag>-linux-x86_64.tar.gz` | `.vsix` | bubblewrap / Landlock（依赖宿主环境） |
| macOS arm64 | `kiana-<tag>-macos-aarch64.tar.gz` | `.vsix` | seatbelt（或显式关闭） |
| macOS x86_64 | `kiana-<tag>-macos-x86_64.tar.gz` | `.vsix` | seatbelt（或显式关闭） |
| Windows x86_64 | `kiana-<tag>-windows-x86_64.zip` | `.vsix` | 请求 OS 沙箱时按 fail-closed 返回 `Unsupported` |

在开发分支的分包流程中，默认压缩包内有 `kiana`（Windows 上为 `kiana.exe`）、版本摘要、许可声明和入口清单 `KIANA-MULTICALL`。安装器用同一个可执行文件提供三个入口。

| 入口 | 直接解压时的等价命令 | 用途 |
| --- | --- | --- |
| `kiana` | `kiana` | Agent、Work、命令行和无界面执行 |
| `kiana-rpc` | `kiana rpc` | 以 `--mode rpc` 启动的[协议入口](cli.md#输出模式) |
| `kiana-host` | `kiana host` | 本地 HTTP、stdio 和 ACP 宿主 |

兼容客户端及其上游版本和许可说明另发为 `kiana-codex-<tag>-<平台>.tar.gz`（Windows 为 `.zip`）。普通 Agent 和 Work 不需要安装它。v0.1.0 已发布的旧归档中仍有四个程序。

本版没有 Apple 开发者证书公证或 Windows Authenticode 签名。下载前核对仓库名和版本，校验不符时停止安装。若系统策略要求平台签名，可[从源码构建](#13-从源码构建备选)。

### 运行环境

下载前请核对处理器架构和系统运行库。

- **Linux x86_64** 需要 glibc 2.35 或更高版本和 `libgcc_s.so.1`。用 `getconf GNU_LIBC_VERSION` 查看本机版本。只有可选的兼容客户端 `kiana-codex` 还要加载 `libssl.so.3` 和 `libcrypto.so.3`。
- **macOS** 用 `uname -m` 确认当前终端的架构。`arm64` 对应 `macos-aarch64`，`x86_64` 对应 `macos-x86_64`。归档中程序标记的最低系统版本分别为 11.0 和 10.12。两种架构均在 macOS 15 上验证过启动，较早的系统版本未逐一实测。
- **Windows x64** 的三个 Kiana 程序依赖 `VCRUNTIME140.dll`。缺失时按 [Microsoft 的安装说明](https://learn.microsoft.com/zh-cn/cpp/windows/latest-supported-vc-redist?view=msvc-170)安装或修复 Visual C++ v14 x64 运行库，再重新运行 `kiana --version`。

### 使用安装脚本

Linux 和 macOS 可在任意目录执行。下列命令从 GitHub Releases 下载安装脚本并立即运行。如需先检查脚本内容或验证构建证明，请看[核对发布来源](#核对发布来源)。

```bash
curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh | bash
```

开发分支的[安装脚本](../../../scripts/install.sh)在交互式终端中从 `/dev/tty` 询问是否写入启动文件。选 `y` 后新开终端，运行 `kiana --version`。Bash 使用 `~/.bashrc`（macOS 使用 `~/.bash_profile`），Zsh 使用 `$ZDOTDIR/.zshrc`（默认 `~/.zshrc`），Fish 使用 `$XDG_CONFIG_HOME/fish/config.fish`（默认 `~/.config/fish/config.fish`）。每个目录只写一次。跳过时可在当前会话执行 `export PATH="${KIANA_INSTALL_ROOT:-$HOME/.kiana}/bin:$PATH"`，Fish 用 `set -gx PATH ~/.kiana/bin $PATH`。

**版本差异。** 暂无新版本时，`latest` 下载的是 v0.1.0 的整包安装器，需自行设置 PATH。下列分包选项随新版安装器发布。省略版本默认选择最新发布。例如需要可选客户端时，可对新版使用以下命令。

```bash
curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh | bash -s -- --with-codex
```

Windows PowerShell 可保存并检查[安装脚本](../../../scripts/install.ps1)，再运行它。

```powershell
Invoke-WebRequest -Uri 'https://github.com/shirosoralumie648/kiana/releases/latest/download/install.ps1' -OutFile install.ps1
.\install.ps1
$root = if ($env:KIANA_INSTALL_ROOT) { $env:KIANA_INSTALL_ROOT } else { Join-Path $HOME '.kiana' }
$env:Path = "$(Join-Path $root 'bin');$env:Path"
kiana --version
```

| 设置 | 作用 |
| --- | --- |
| `KIANA_INSTALL_ROOT` | 安装根目录，默认 `~/.kiana` |
| `KIANA_RELEASE_PUBLIC_KEY` | 可选，由可信渠道提供的 32 字节 Ed25519 公钥，编码为 64 个十六进制字符。设置后脚本验证 `manifest.json.sig` |
| `KIANA_INSTALL_BASE_URL` | 包含平台归档与 `SHA256SUMS` 的 HTTPS 或绝对 `file://` 目录，覆盖默认地址 |
| `--version TAG` / `-Version TAG` | 选择具体版本，例如 `v0.1.0`，实际 tag 以发布页为准 |
| `--with-codex` / `-WithCodex` | 额外下载同一版本和平台的兼容包。可以为已安装的同一版本补装，正常重装保留该客户端 |
| `--no-modify-path` / `-NoModifyPath` | 跳过询问，保持启动文件和用户 PATH 不变 |
| `--modify-path` / `-ModifyPath` | 明确允许更新启动文件或 Windows 用户 PATH。无终端时默认不会修改 |
| `--uninstall` / `-Uninstall` | 卸载脚本管理的启动入口和带校验标记的 Kiana 发行目录，保留设置、会话和其他应用文件 |

将脚本保存到当前目录后，卸载前可用 `bash install.sh --uninstall --dry-run` 或 `.\install.ps1 -Uninstall -DryRun` 核对安装根目录。去掉试运行参数后才会删除受管文件。卸载过程不下载发行包。它保留你的启动文件，如有需要可自行删除以 `# Kiana CLI` 标记的一行，Windows 用户可从用户 PATH 删除相应目录。如果启动入口已被其他程序替换，脚本会停止。命令行的 `kiana uninstall <source>` 用于卸载扩展包。

脚本默认使用 `SHA256SUMS` 验证下载归档的 SHA-256。仅在支持签名更新的渠道配置 `KIANA_RELEASE_PUBLIC_KEY` 后，脚本用 `manifest.json.sig` 验证 `manifest.json` 的 Ed25519 签名，并核对归档摘要与签名清单及 `SHA256SUMS` 一致。请通过独立可信渠道取得公钥。版本文件位于 `releases/<version>`，入口位于安装根目录下的 `bin`。

### 核对发布来源

v0.1.0 没有 Ed25519 自更新签名，请使用安装脚本或手动解压。通过 [GitHub CLI](https://cli.github.com/manual/gh_attestation_verify) 可以在执行下载的脚本或程序前核实构建证明。下面以 Linux 为例，其他平台替换文件名。使用安装脚本前也可把文件名替换为 `install.sh` 或 `install.ps1`。

```bash
repo=shirosoralumie648/kiana
tag=v0.1.0
file=kiana-v0.1.0-linux-x86_64.tar.gz
gh release download "$tag" --repo "$repo" -p "$file" -p SHA256SUMS
for asset in "$file" SHA256SUMS; do
  gh attestation verify "$asset" --repo "$repo" \
    --signer-workflow "$repo/.github/workflows/release.yml" \
    --source-ref "refs/tags/$tag" || exit 1
done
awk -v file="$file" '$2 == file { print; count++ } END { if (count != 1) exit 1 }' SHA256SUMS > selected.sha256 || exit 1
sha256sum --strict -c selected.sha256 || exit 1
```

如果验证失败，先保留下载文件、错误信息和版本号，再核实仓库、文件名与标签。不要直接执行验证失败的文件。

### 1.1 手动下载与校验 SHA256

以 Linux x86_64 为例（其他平台替换 `PLATFORM` 与 `TAG`）：

```bash
TAG=v0.1.0
PLATFORM=linux-x86_64
BASE="https://github.com/shirosoralumie648/kiana/releases/download/${TAG}"
file="kiana-${TAG}-${PLATFORM}.tar.gz"
curl -fsSLO "${BASE}/$file" || exit 1
curl -fsSLO "${BASE}/SHA256SUMS" || exit 1

# 只接受目标归档唯一的一条校验记录
awk -v file="$file" '$2 == file { print; count++ } END { if (count != 1) exit 1 }' SHA256SUMS > selected.sha256 || exit 1
if command -v sha256sum >/dev/null; then
  sha256sum --strict -c selected.sha256 || exit 1
else
  shasum -a 256 -c selected.sha256 || exit 1
fi
```

Windows PowerShell：

```powershell
$Tag = "v0.1.0"
$Platform = "windows-x86_64"
$Base = "https://github.com/shirosoralumie648/kiana/releases/download/$Tag"
$File = "kiana-$Tag-$Platform.zip"
Invoke-WebRequest -Uri "$Base/$File" -OutFile $File -ErrorAction Stop
Invoke-WebRequest -Uri "$Base/SHA256SUMS" -OutFile SHA256SUMS -ErrorAction Stop
$Expected = @(Get-Content SHA256SUMS | Where-Object { $_ -cmatch ('^[a-f0-9]{64}  ' + [regex]::Escape($File) + '$') })
$Actual = (Get-FileHash $File -Algorithm SHA256 -ErrorAction Stop).Hash.ToLowerInvariant()
if ($Expected.Count -ne 1 -or $Expected[0] -cne "$Actual  $File") { throw "SHA-256 mismatch" }
```

哈希必须完全一致。不一致时不要运行。

### 1.2 解压并加入 PATH

Linux / macOS：

```bash
tar -xzf "kiana-${TAG}-${PLATFORM}.tar.gz"
mkdir -p ~/.local/bin
for bin in kiana kiana-rpc kiana-host kiana-codex; do
  [[ -f "kiana-${TAG}-${PLATFORM}/${bin}" ]] || continue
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
git clone --branch v0.1.0 --depth 1 https://github.com/shirosoralumie648/kiana.git
cd kiana
cargo build --locked --release -p kiana-coding-agent -p kiana-host
./target/release/kiana --version
./target/release/kiana-host --version
```

构建产物位于 `target/release/kiana`、`target/release/kiana-rpc` 和 `target/release/kiana-host`。开发分支中只需 `cargo build --locked --release -p kiana-coding-agent --bin kiana` 即可获得三个入口的功能。

## 2. 首次启动

在项目目录运行 `kiana --app agent` 进入编程会话。在任意目录运行 `kiana work` 进入个人工作台。首次使用可以按 `Ctrl+P` 查找命令。详见[在终端中使用 Kiana](interactive-mode.md)。

若启动时询问是否信任项目，可先查看项目指令、设置和 MCP 命令的预览；选「查看详情」分页阅读较长内容。预览只覆盖部分项目文件，可能隐藏疑似凭据，也不能代替对项目全部内容和合并配置的检查。「更多…」默认选中返回；信任父文件夹会影响其中的子文件夹。

无需先配置模型就可以试用[浏览器工作台](personal-desk-web.md#选择对话模型)。用 `kiana work --web` 查看项目进展。要先整理个人待办和记忆，可在自己的电脑上使用 `kiana work --web --personal-settings`，持有本次完整链接的人也有读写权限。

新机器上若 `kiana --list-models` 显示 `No models available.`，先按[下一节](#3-模型认证与凭据)登录或[配置本地模型](models-and-providers.md)。再运行 `kiana --list-models` 查看可用名称，进入会话后用 `/model` 选择。

```bash
kiana --app agent
kiana work
```

`kiana --app work` 可在指定项目目录恢复该项目的 PM 会话。跨项目管理请使用个人工作台，登记和接单步骤见[使用 Agent 和 Work](agent-and-work.md)。

在 VS Code 中，安装 [Kiana 扩展](ide.md)后，用命令面板里的 **Kiana: 打开 Agent** 或 **Kiana: 打开项目 Work** 进入所选项目。**Kiana: 打开 Work（个人 PM）** 可直接从受信任的空窗口启动。每次调用都会新建集成终端。

## 3. 模型认证与凭据

`kiana` 发起云端模型请求前需要对应 provider 凭据（本机 Ollama / vLLM 等无鉴权端点除外）。凭据来源按优先级为：显式 `--api-key` > 已保存凭据（`kiana auth login`，保存在 `auth.json` 或系统钥匙串）> 环境变量 / 云凭据链。可在 Agent 里用 `/login` 和 `/logout` 管理渠道凭据。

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

在 SSH 或没有浏览器的机器上，先按[账号与设备](cloud.md)配置自己的服务地址。运行 `kiana login --device-code --name 构建机`，在另一台能打开浏览器的设备登录，核对设备名与短码后确认。用 `kiana devices list` 查看登记结果。仅验证服务连通性时可用 `kiana auth device-code`，命令退出后不保存凭据。模型服务商自己的密钥使用下面的渠道登录命令。

```bash
# 从 stdin 安全写入 API key（不落命令历史）
printf '%s' "$OPENAI_API_KEY" | kiana auth login --provider openai --api-key-stdin

# 查看当前认证状态与凭据后端
kiana auth status --json

# 导出凭据给外部客户端
kiana auth print-api-key --provider openai
kiana auth print-bearer-token --provider openai-codex --min-expiry 1h
```

在 `/login` 中选择渠道，或用 `kiana auth login --provider <provider>`。OpenAI 支持 ChatGPT 登录，OpenRouter 提供浏览器授权，云平台会检测自己的凭据。无浏览器时可在终端粘贴最终回调网址。用 `kiana auth status` 查看状态，`kiana auth logout <provider>` 移除存储凭据。详见[渠道登录方式](models-and-providers.md#渠道登录方式)。

### 3.3 常见 provider 环境变量

| Provider | 环境变量 |
| --- | --- |
| Anthropic | `ANTHROPIC_API_KEY`、`ANTHROPIC_AUTH_TOKEN` |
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

在输入框说明任务，按 Enter 发送。遇到审批时，请先核对命令或文件预览，再按当前对话框提示选择操作。具体交互见[终端指南](interactive-mode.md)。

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

思考档位共 7 级：`off`、`minimal`、`low`、`medium`、`high`、`xhigh`、`max`（最高档）。超出所选模型支持上限时会自动保守收窄，并在界面如实标出请求档位与生效档位。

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

`kiana doctor --bundle` 全程离线采集，自动对 API Key、Bearer Token、代理凭据和隐私主目录路径进行脱敏，且不会把 `auth.json` 原始凭据写入归档。

## 6. 常用权限模式与配置目录

`--permission-mode` 默认值为 `workspace`（配合 `workspace-write` 沙箱形成默认安全基线）：

| 模式 | 行为 |
| --- | --- |
| `workspace`（默认） | 工作区内读/写/可静态分析执行允许；区外与不可分析调用询问；MCP 询问；无 UI 时询问转拒绝 |
| `read-only` | 允许工作区内读取、通过只读分类的内建 Bash、内建网页查询和计划工具。拒绝普通写入和 MCP |
| `default` | 读自由；写、执行命令、网络、MCP 先询问 |
| `accept-edits` | 工作区内编辑直接允许；区外写、执行、网络、MCP 先询问 |
| `bypass` | 放行大部分工具调用（仅在完全受控的可信环境使用） |

非交互模式没有审批 UI，`Ask` 默认按拒绝处理；需要自动放行单次 `Ask` 时可配合 `--yes`（`Deny` 与危险命令规则依然生效），或使用 `--allow` / `--deny` / `--ask` 精细化规则，详见 [权限与审批](permissions.md)。

内建网页查询遵守各自的网络权限规则。会话 shell 的联网能力由沙箱控制，标准只读沙箱默认禁网。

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
| 冷启动无云端 API Key | 在 Kiana 中配置可用的本地模型服务，使用 `kiana --list-models` 确认模型标识 |
| `auth check` 返回 `not_ready` | 环境变量未导出到当前进程，或 provider 名称拼错；加 `--json` 查看 `reason` |
| `-p` 里写文件或执行命令被拒绝 | 非交互模式无审批 UI；改用 `--permission-mode accept-edits`、`--allow` 或 `--yes` |
| 启动期网络慢或处于隔离网 | 使用 `kiana --offline` 或 `KIANA_OFFLINE=1` 关闭启动期网络操作 |
| 项目本地 `.kiana/` 设置未生效 | 确认终端执行目录和 Kiana 项目信任设置。VS Code 的工作区信任单独管理。 |
| 需要提交排障材料 | 先运行 `kiana doctor --bundle-preview` 核对清单，再用 `kiana doctor --bundle /tmp/diag.zip` 导出 |

## 相关页面

- [交互模式（TUI）](interactive-mode.md)，介绍 Agent 的会话与审批、Work 的导航与交付
- [VS Code 扩展与外部 IDE 集成](ide.md)
- [模型与 provider](models-and-providers.md)：M0 三层模型配置、`/v1/models` 发现与模型思考档位
- [CLI 参考](cli.md)：完整 flag、子命令、`kiana-host --protocol http` 与退出码
- [权限与审批](permissions.md)：审批作用域、规则语法与持久化
- [故障排查](troubleshooting.md)：按现象排查启动、权限、沙箱与宿主问题
