# 快速开始

从 [Kiana 最新发布页](https://github.com/shirosoralumie648/kiana/releases/latest) 选取对应平台的压缩包，也可以本地打开仓库里的离线引导页 [下载与安装引导页](../../download.html)（文件 `docs/download.html`，需先保存到本地再双击用浏览器打开；在 GitHub 网页点链接只看得到源码，不要直接在网页源码页里找按钮。仓库未开启 GitHub Pages，Raw 地址 `https://raw.githubusercontent.com/shirosoralumie648/kiana/dev/docs/download.html` 也因返回 `text/plain` 且带 `nosniff` 头只显示纯文本源码：请在 Raw 页按 `Ctrl+S`（macOS `Cmd+S`）另存为 `kiana-download.html` 后本地双击，或用仓库主页 `Code → Download ZIP` 下载解压后打开，无需 GitHub Pages）。已有程序可直接跳到[模型认证](#3-模型认证与凭据)。首次安装请先看[安装步骤](#1-安装)。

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

Linux 和 macOS 可在任意目录执行。下面这段先把脚本下载到独立临时文件再运行：下载或安装失败都会非零中止，不改当前会话 PATH、也不执行 `kiana --version`；安装器退出码为 0 后把安装根目录（默认 `~/.kiana`，可用 `KIANA_INSTALL_ROOT` 覆盖）下的 `bin` 加到当前终端会话的 PATH 并验证版本。代码块本身不传 PATH 写入参数：`v0.1.0` 旧安装器不询问也不修改启动文件；开发分支新版安装器在交互式终端下会询问是否写启动文件（详见下一段，只有你回答同意才写，非交互环境默认不写），因此“不询问”只适用于旧版或对提示回答否，不能笼统说任何情况下都不改启动文件。如需先检查脚本内容或验证构建证明，请看[核对发布来源](#核对发布来源)。

```bash
if (
  KIANA_INSTALL_TMP="$(mktemp "${TMPDIR:-/tmp}/kiana-install.XXXXXX")" || exit 1
  trap 'rm -f "$KIANA_INSTALL_TMP"' EXIT
  curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh -o "$KIANA_INSTALL_TMP" || exit 1
  bash "$KIANA_INSTALL_TMP" || exit 1
); then
  export PATH="${KIANA_INSTALL_ROOT:-$HOME/.kiana}/bin:$PATH"
  hash -r
  kiana --version
else
  printf '%s\n' 'Kiana 安装失败：未修改当前会话 PATH，也未执行版本验证。'
  false
fi
```

开发分支的[安装脚本](../../../scripts/install.sh)在交互式终端中从 `/dev/tty` 询问是否写入启动文件（同意后新开终端即可直接敲 `kiana`）。Bash 使用 `~/.bashrc`（macOS 使用 `~/.bash_profile`），Zsh 使用 `$ZDOTDIR/.zshrc`（默认 `~/.zshrc`），Fish 使用 `$XDG_CONFIG_HOME/fish/config.fish`（默认 `~/.config/fish/config.fish`）。每个目录只写一次。上面代码块在子 shell 里运行安装器，因此安装器即使改了启动文件也只影响对应启动文件、不会改当前已打开终端的 PATH；代码块自己负责把 `bin` 加到当前会话 PATH。回答“否”跳过写入后想永久生效的，可自行把 `export PATH="${KIANA_INSTALL_ROOT:-$HOME/.kiana}/bin:$PATH"` 写进 shell 配置，Fish 用 `set -gx PATH ~/.kiana/bin $PATH`。

**版本差异。** 当前最新正式版 `v0.1.0` 的安装器是旧版整包安装器，只支持 `--version`、`--dry-run`、`--uninstall`（以及 `--help`），不识别 `--modify-path` / `--no-modify-path`，也不会替你写 `PATH`。分包安装器选项（如 `--with-codex` 与 PATH 写入开关）随新版安装器发布。例如对新版安装器指定跳过询问并补装兼容客户端，可在命令末尾加 `bash -s -- --no-modify-path --with-codex`。

Windows PowerShell 5.1 或 7 运行下面这段：把脚本下载到 `$env:TEMP` 下随机命名的新文件（不覆盖当前目录已有的 `install.ps1`），用 `powershell -NoProfile -ExecutionPolicy Bypass -File ...` 运行（`-ExecutionPolicy Bypass` 只对这一次子进程生效，不修改系统或用户的永久执行策略，可避开 Windows 客户端 PowerShell 5.1 默认 `Restricted` 策略对本地 `.ps1` 的拦截），安装器退出码为 0 后再把 `bin` 目录加到当前会话 PATH（自动读取 `KIANA_INSTALL_ROOT`，未设置时用 `$HOME\.kiana`）：

```powershell
$kianaInstaller = Join-Path $env:TEMP ("kiana-install-" + [Guid]::NewGuid().ToString("N") + ".ps1")
try {
  Invoke-WebRequest -Uri 'https://github.com/shirosoralumie648/kiana/releases/latest/download/install.ps1' -OutFile $kianaInstaller -ErrorAction Stop
  powershell -NoProfile -ExecutionPolicy Bypass -File $kianaInstaller
  if ($LASTEXITCODE -ne 0) { throw "Kiana 安装失败（退出码 $LASTEXITCODE），未修改会话 PATH" }
} finally {
  Remove-Item -LiteralPath $kianaInstaller -Force -ErrorAction SilentlyContinue
}
$kianaRoot = if ($env:KIANA_INSTALL_ROOT) { $env:KIANA_INSTALL_ROOT } else { Join-Path $HOME '.kiana' }
$env:Path = (Join-Path $kianaRoot 'bin') + ';' + $env:Path
kiana --version
```

上面 `$kianaRoot` 已自动优先取 `$env:KIANA_INSTALL_ROOT`，自定义安装目录时无需手改 PATH 行。开发分支新版 `install.ps1` 在交互式控制台里会用 `Read-Host` 询问是否加入用户 PATH（只有传了 `-ModifyPath` 或回答同意才写；非交互或输入重定向时不询问也不写），不想写用户 PATH 就在提示时回答 N。若本机企业组策略强制禁止 `Bypass`，请改用 1.1 节手动下载解压。当前 `v0.1.0` 的 `install.ps1` 只支持 `-Version`、`-DryRun`、`-Uninstall` 和 `-Help`，传入 `-ModifyPath` 会直接报参数绑定错误。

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

第 3 节安装并没有把脚本留在当前目录，所以卸载前先重新下载脚本再试运行（不要运行当前目录碰巧同名的脚本）。Linux/macOS 运行：`T=$(mktemp) && curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh -o "$T" && bash "$T" --uninstall --dry-run; rm -f "$T"`；Windows PowerShell 运行：`$f = Join-Path $env:TEMP ("kiana-uninst-" + [Guid]::NewGuid().ToString("N") + ".ps1"); Invoke-WebRequest -Uri 'https://github.com/shirosoralumie648/kiana/releases/latest/download/install.ps1' -OutFile $f -ErrorAction Stop; powershell -NoProfile -ExecutionPolicy Bypass -File $f -Uninstall -DryRun; Remove-Item -LiteralPath $f -Force`（或先把上面安装块复制下来，在临时脚本运行行末尾加 `--uninstall --dry-run` / `-Uninstall -DryRun`）核对安装根目录。去掉试运行参数后才会删除受管文件。卸载过程不下载发行包。它保留你的启动文件，如有需要可自行删除以 `# Kiana CLI` 标记的一行，Windows 用户可从用户 PATH 删除相应目录。如果启动入口已被其他程序替换，脚本会停止。命令行的 `kiana uninstall <source>` 用于卸载扩展包。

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

先执行 `export TAG=vX.Y.Z` 指定发布标签（例如当前正式版标签），再运行下面整块（在子 shell 中运行，不会把临时目录文件留在当前目录；默认 `PLATFORM=linux-x86_64`，macOS 可先 `export PLATFORM=macos-aarch64` 或 `macos-x86_64`）。若只想手动保存文件后自己核对，POSIX 也可执行 `curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh -o /tmp/install.sh` 后用编辑器检查：

```bash
(
  : "${TAG:?请先执行 export TAG=vX.Y.Z 指定发布标签}" || exit 1
  PLATFORM="${PLATFORM:-linux-x86_64}"
  BASE="https://github.com/shirosoralumie648/kiana/releases/download/${TAG}"
  file="kiana-${TAG}-${PLATFORM}.tar.gz"
  WORK="$(mktemp -d)" || exit 1
  trap 'rm -r -- "$WORK"' EXIT
  curl -fsSL "${BASE}/$file" -o "$WORK/$file" || exit 1
  curl -fsSL "${BASE}/SHA256SUMS" -o "$WORK/SHA256SUMS" || exit 1

  # 只接受目标归档唯一的一条校验记录；sha256sum 校验失败不退回 shasum
  awk -v file="$file" '$2 == file { line=$0; count++ } END { if (count != 1) exit 1; print line }' "$WORK/SHA256SUMS" > "$WORK/selected.sha256" || exit 1
  ( cd "$WORK" || exit 1
    if command -v sha256sum >/dev/null 2>/dev/null; then
      sha256sum --strict -c selected.sha256 || exit 1
    else
      shasum -a 256 -c selected.sha256 || exit 1
    fi
  ) || exit 1
)
```

Windows PowerShell（先执行 `$env:TAG = 'vX.Y.Z'`；下载到 `$env:TEMP` 下的随机目录并在子目录内核对，1.2 节块会自己重新下载校验，无需保留该目录）：

```powershell
$Tag = if ($env:TAG) { $env:TAG } else { throw "请先执行 `$env:TAG = 'vX.Y.Z'` 指定发布标签" }
$Platform = if ($env:PLATFORM) { $env:PLATFORM } else { 'windows-x86_64' }
$Base = "https://github.com/shirosoralumie648/kiana/releases/download/$Tag"
$File = "kiana-$Tag-$Platform.zip"
$Work = Join-Path $env:TEMP ("kiana-dl-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $Work -ErrorAction Stop | Out-Null
Push-Location $Work
try {
  Invoke-WebRequest -Uri "$Base/$File" -OutFile $File -ErrorAction Stop
  Invoke-WebRequest -Uri "$Base/SHA256SUMS" -OutFile SHA256SUMS -ErrorAction Stop
  $Expected = @(Get-Content SHA256SUMS | Where-Object { $_ -cmatch ('^[a-f0-9]{64}  ' + [regex]::Escape($File) + '$') })
  $Actual = (Get-FileHash $File -Algorithm SHA256 -ErrorAction Stop).Hash.ToLowerInvariant()
  if ($Expected.Count -ne 1 -or $Expected[0] -cne "$Actual  $File") { throw "SHA-256 mismatch" }
} finally {
  Pop-Location
}
```

哈希必须完全一致。不一致时不要运行。

### 1.2 解压并加入 PATH

Linux / macOS（自包含整块：自己下载、校验、解压，不依赖当前目录文件，也不需要与 1.1 处于同一目录）。把 `TAG` 换成目标发布标签（例如 `export TAG=vX.Y.Z`），默认 `PLATFORM=linux-x86_64`（macOS 先 `export PLATFORM=macos-aarch64` 或 `macos-x86_64`），默认装到 `~/.local/bin`（可用 `KIANA_MANUAL_BIN_DIR` 覆盖）。新版 multicall 主归档里只有 `kiana` 和 `KIANA-MULTICALL` 标记文件，下面块按官方 `install.sh` 的方式用硬链接补齐 `kiana-rpc` 与 `kiana-host`（`main.rs` 按 `argv[0]` 分发，两个入口与 `kiana rpc` / `kiana host` 等价），旧版整包归档则复制三个独立二进制，绝不会因为文件不存在就静默跳过导致新旧二进制混用：

```bash
(
  : "${TAG:?请先执行 export TAG=vX.Y.Z 指定发布标签（不要把旧版写死）}" || exit 1
  PLATFORM="${PLATFORM:-linux-x86_64}"
  BIN_DIR="${KIANA_MANUAL_BIN_DIR:-$HOME/.local/bin}"
  BASE_URL="${KIANA_RELEASE_BASE_URL:-https://github.com/shirosoralumie648/kiana/releases/download/$TAG}"
  WORK="$(mktemp -d "${TMPDIR:-/tmp}/kiana-manual.XXXXXX")" || exit 1
  trap 'rm -r -- "$WORK"' EXIT
  ARCHIVE="kiana-${TAG}-${PLATFORM}.tar.gz"
  curl -fsSL "$BASE_URL/SHA256SUMS" -o "$WORK/SHA256SUMS" || exit 1
  curl -fsSL "$BASE_URL/$ARCHIVE" -o "$WORK/$ARCHIVE" || exit 1
  awk -v file="$ARCHIVE" '$2 == file { line=$0; count++ } END { if (count != 1) exit 1; print line }' "$WORK/SHA256SUMS" > "$WORK/selected.sha256" || exit 1
  ( cd "$WORK" || exit 1
    if command -v sha256sum >/dev/null 2>/dev/null; then
      sha256sum --strict -c selected.sha256 || exit 1
    else
      shasum -a 256 -c selected.sha256 || exit 1
    fi
  ) || exit 1
  mkdir -p "$WORK/src" || exit 1
  tar -xzf "$WORK/$ARCHIVE" -C "$WORK/src" || exit 1
  SRC="$WORK/src/kiana-${TAG}-${PLATFORM}"
  if [ ! -d "$SRC" ]; then SRC="$WORK/src"; fi
  [ -f "$SRC/kiana" ] || exit 1
  mkdir -p "$WORK/stage" || exit 1
  install -m 755 "$SRC/kiana" "$WORK/stage/kiana" || exit 1
  if [ -f "$SRC/KIANA-MULTICALL" ]; then
    printf 'kiana-rpc\nkiana-host\n' | cmp -s - "$SRC/KIANA-MULTICALL" || exit 1
    ln "$SRC/kiana" "$WORK/stage/kiana-rpc" || exit 1
    ln "$SRC/kiana" "$WORK/stage/kiana-host" || exit 1
  else
    install -m 755 "$SRC/kiana-rpc" "$WORK/stage/kiana-rpc" || exit 1
    install -m 755 "$SRC/kiana-host" "$WORK/stage/kiana-host" || exit 1
  fi
  if [ -f "$SRC/kiana-codex" ]; then install -m 755 "$SRC/kiana-codex" "$WORK/stage/kiana-codex" || exit 1; fi
  mkdir -p "$BIN_DIR" || exit 1
  install -m 755 "$WORK/stage/kiana" "$BIN_DIR/kiana" || exit 1
  install -m 755 "$WORK/stage/kiana-rpc" "$BIN_DIR/kiana-rpc" || exit 1
  install -m 755 "$WORK/stage/kiana-host" "$BIN_DIR/kiana-host" || exit 1
  if [ -f "$WORK/stage/kiana-codex" ]; then install -m 755 "$WORK/stage/kiana-codex" "$BIN_DIR/kiana-codex" || exit 1; fi
  "$BIN_DIR/kiana" --version || exit 1
)
```

块内直接执行的是新装路径的 `"$BIN_DIR/kiana" --version`，不会误跑 PATH 里的旧版；装完若要在当前终端直接敲 `kiana`，执行 `export PATH="${KIANA_MANUAL_BIN_DIR:-$HOME/.local/bin}:$PATH"` 和 `hash -r`。

Windows PowerShell（同样自包含下载、校验并安装；先执行 `$env:TAG = 'vX.Y.Z'`，默认 `PLATFORM=windows-x86_64`，默认装到 `$HOME\.local\bin`，可用 `$env:KIANA_MANUAL_BIN_DIR` 覆盖；multicall 包用 `New-Item -ItemType HardLink` 建 `kiana-rpc.exe` 与 `kiana-host.exe` 硬链接，与官方 `install.ps1` 一致）：

```powershell
$Tag = $env:TAG
if (-not $Tag) { throw "请先执行 `$env:TAG = 'vX.Y.Z'` 指定发布标签" }
$Platform = if ($env:PLATFORM) { $env:PLATFORM } else { 'windows-x86_64' }
$BinDir = if ($env:KIANA_MANUAL_BIN_DIR) { $env:KIANA_MANUAL_BIN_DIR } else { Join-Path $HOME '.local\bin' }
$BaseUrl = if ($env:KIANA_RELEASE_BASE_URL) { $env:KIANA_RELEASE_BASE_URL } else { "https://github.com/shirosoralumie648/kiana/releases/download/$Tag" }
$Work = Join-Path $env:TEMP ("kiana-manual-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $Work -ErrorAction Stop | Out-Null
try {
  $Archive = "kiana-$Tag-$Platform.zip"
  Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS" -OutFile (Join-Path $Work 'SHA256SUMS') -ErrorAction Stop
  Invoke-WebRequest -Uri "$BaseUrl/$Archive" -OutFile (Join-Path $Work $Archive) -ErrorAction Stop
  $Expected = @(Get-Content (Join-Path $Work 'SHA256SUMS') | Where-Object { $_ -cmatch ('^[a-f0-9]{64}  ' + [regex]::Escape($Archive) + '$') })
  $ZipPath = Join-Path $Work $Archive
  $Actual = (Get-FileHash $ZipPath -Algorithm SHA256 -ErrorAction Stop).Hash.ToLowerInvariant()
  if ($Expected.Count -ne 1 -or $Expected[0] -cne "$Actual  $Archive") { throw "SHA-256 mismatch or entry count != 1" }
  $SrcRoot = Join-Path $Work 'src'
  Expand-Archive -LiteralPath $ZipPath -DestinationPath $SrcRoot -ErrorAction Stop
  $Src = Join-Path $SrcRoot "kiana-$Tag-$Platform"
  if (-not (Test-Path -LiteralPath $Src)) { $Src = $SrcRoot }
  $KianaExe = Join-Path $Src 'kiana.exe'
  if (-not (Test-Path -LiteralPath $KianaExe)) { throw "archive missing kiana.exe" }
  $Stage = Join-Path $Work 'stage'
  New-Item -ItemType Directory -Path $Stage -ErrorAction Stop | Out-Null
  Copy-Item -LiteralPath $KianaExe -Destination (Join-Path $Stage 'kiana.exe') -ErrorAction Stop
  if (Test-Path -LiteralPath (Join-Path $Src 'KIANA-MULTICALL')) {
    if ([IO.File]::ReadAllText((Join-Path $Src 'KIANA-MULTICALL')) -cne "kiana-rpc`nkiana-host`n") { throw "Invalid KIANA-MULTICALL" }
    New-Item -ItemType HardLink -Path (Join-Path $Stage 'kiana-rpc.exe') -Target (Join-Path $Stage 'kiana.exe') -ErrorAction Stop | Out-Null
    New-Item -ItemType HardLink -Path (Join-Path $Stage 'kiana-host.exe') -Target (Join-Path $Stage 'kiana.exe') -ErrorAction Stop | Out-Null
  } else {
    Copy-Item -LiteralPath (Join-Path $Src 'kiana-rpc.exe') -Destination (Join-Path $Stage 'kiana-rpc.exe') -ErrorAction Stop
    Copy-Item -LiteralPath (Join-Path $Src 'kiana-host.exe') -Destination (Join-Path $Stage 'kiana-host.exe') -ErrorAction Stop
  }
  $CodexExe = Join-Path $Src 'kiana-codex.exe'
  if (Test-Path -LiteralPath $CodexExe) { Copy-Item -LiteralPath $CodexExe -Destination (Join-Path $Stage 'kiana-codex.exe') -ErrorAction Stop }
  New-Item -ItemType Directory -Path $BinDir -Force -ErrorAction Stop | Out-Null
  Copy-Item -LiteralPath (Join-Path $Stage 'kiana.exe') -Destination (Join-Path $BinDir 'kiana.exe') -Force -ErrorAction Stop
  Copy-Item -LiteralPath (Join-Path $Stage 'kiana-rpc.exe') -Destination (Join-Path $BinDir 'kiana-rpc.exe') -Force -ErrorAction Stop
  Copy-Item -LiteralPath (Join-Path $Stage 'kiana-host.exe') -Destination (Join-Path $BinDir 'kiana-host.exe') -Force -ErrorAction Stop
  if (Test-Path -LiteralPath (Join-Path $Stage 'kiana-codex.exe')) { Copy-Item -LiteralPath (Join-Path $Stage 'kiana-codex.exe') -Destination (Join-Path $BinDir 'kiana-codex.exe') -Force -ErrorAction Stop }
  & (Join-Path $BinDir 'kiana.exe') --version
  if ($LASTEXITCODE -ne 0) { throw "kiana --version failed" }
} finally {
  Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue
}
```

装完若要在当前 PowerShell 窗口直接敲 `kiana.exe`，执行 `$env:Path = "$BinDir;$env:Path"`（若另开了窗口则换成实际 `$BinDir`，默认 `$HOME\.local\bin`）。若不想自己解压，直接用第 1 节官方 `install.ps1` 最省心（它会自动处理 `KIANA-MULTICALL` 硬链接、版本目录切换与启动器）。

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

### 1.4 包管理器安装（Homebrew、Scoop、winget）

包管理器清单来自本仓库专用的 orphan `packages` 分支（根目录只有 `Formula/kiana.rb` 和 `bucket/kiana.json`）。仓库主分支根目录也有这两份种子文件供审阅。**就绪状态：Homebrew 与 Scoop 均为「`packages` 分支首次播种后可用」**（winget 为「上架后可用」）。GitHub 远端目前还没有 `packages` 分支（`refs/heads/packages` 返回 404）：合并到 `dev`、非 `publish=true` 的候选构建以及 `auto_release.py` 中 `PUBLISH=False` 的自动流程都不会创建它。只有 `publish=true` 的正式非预发布 Release 发布成功（由 `release.yml` 的 `packages` 任务自动写入），或维护者按[发布与兼容性](../13-release-and-compatibility.md#包管理器清单元数据)手动播种一次后，分支才会出现。播种前执行下面的 Homebrew 块会在 `git clone` / `git fetch` 处以非零退出码中止（不会执行 `brew install`/`brew upgrade`），Scoop 的 JSON URL 则返回 HTTP 404；此时请先用上面的安装脚本。

**Homebrew（`packages` 分支首次播种后可用）** 支持 macOS arm64、macOS x86_64 和 Linux x86_64。其他架构会由 formula 明确报错拒绝。因为上游 Homebrew 已不支持从 URL 直接加载 formula（会报 `FormulaUnavailableError` 或提示只支持按名称加载），下面把 `packages` 分支克隆到 tap 目录再安装（在子 shell 中运行，失败不会退出你当前的交互终端）。`packages` 不是仓库默认分支（默认分支是 `master`），所以块会把已有 tap 的抓取 refspec、当前分支和 `origin/HEAD` 都固定指向 `packages`（已有 `master` tap 或旧版本 tap 重跑本块也会切过来并升级）：

```bash
(
  TAP_DIR="$(brew --repository)/Library/Taps/shirosoralumie648/homebrew-kiana" || exit 1
  REPO_URL="https://github.com/shirosoralumie648/kiana.git"
  TAP_URL="https://github.com/shirosoralumie648/kiana"
  backup_tap() {
    if [ -e "$TAP_DIR" ] || [ -L "$TAP_DIR" ]; then
      BACKUP="${TAP_DIR}.backup.$(date +%Y%m%d%H%M%S).$$"
      while [ -e "$BACKUP" ] || [ -L "$BACKUP" ]; do
        BACKUP="${BACKUP}.1"
      done
      mv "$TAP_DIR" "$BACKUP" || exit 1
      printf '%s\n' "原 tap 目录已完整备份到 $BACKUP（不会自动删除，确认无用后可自行删除该目录）"
    fi
  }
  clone_packages() {
    git clone --branch packages --single-branch "$REPO_URL" "$TAP_DIR" || exit 1
  }
  GIT_OK=0
  if [ -e "$TAP_DIR" ] || [ -L "$TAP_DIR" ]; then
    if git -C "$TAP_DIR" rev-parse --git-dir >/dev/null 2>/dev/null; then
      if git -C "$TAP_DIR" rev-parse --verify HEAD >/dev/null 2>/dev/null; then
        PHYS_DIR="$(cd "$TAP_DIR" 2>/dev/null || exit 1; pwd -P)" || PHYS_DIR=""
        TOP_DIR="$(git -C "$TAP_DIR" rev-parse --show-toplevel 2>/dev/null || exit 1)" || TOP_DIR=""
        GIT_DIR="$(git -C "$TAP_DIR" rev-parse --git-dir 2>/dev/null || exit 1)" || GIT_DIR=""
        COMMON_DIR="$(git -C "$TAP_DIR" rev-parse --git-common-dir 2>/dev/null || exit 1)" || COMMON_DIR=""
        if [ -n "$PHYS_DIR" ]; then
          if [ "$PHYS_DIR" = "$TOP_DIR" ]; then
            if [ -n "$GIT_DIR" ]; then
              if [ "$GIT_DIR" = "$COMMON_DIR" ]; then
                GIT_OK=1
              fi
            fi
          fi
        fi
      fi
    fi
  fi
  if [ "$GIT_OK" -eq 1 ]; then
    if git -C "$TAP_DIR" remote get-url origin >/dev/null 2>/dev/null; then
      git -C "$TAP_DIR" remote set-url origin "$REPO_URL" || exit 1
    else
      git -C "$TAP_DIR" remote add origin "$REPO_URL" || exit 1
    fi
    git -C "$TAP_DIR" config remote.origin.fetch '+refs/heads/packages:refs/remotes/origin/packages' || exit 1
    git -C "$TAP_DIR" fetch origin '+refs/heads/packages:refs/remotes/origin/packages' || exit 1
    if git -C "$TAP_DIR" checkout -B packages refs/remotes/origin/packages; then
      git -C "$TAP_DIR" branch --set-upstream-to=origin/packages packages || exit 1
    else
      backup_tap
      clone_packages
    fi
  else
    backup_tap
    clone_packages
  fi
  git -C "$TAP_DIR" symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/packages || exit 1
  git -C "$TAP_DIR" remote set-head origin packages || exit 1
  if ! brew trust --tap https://github.com/shirosoralumie648/kiana; then
    printf '%s\n' '提示：brew trust 未成功（旧版 Homebrew 可能没有该子命令）；若安装因信任检查被拒绝，请先手动执行 brew trust --tap https://github.com/shirosoralumie648/kiana。'
  fi
  if brew list --formula shirosoralumie648/kiana/kiana >/dev/null 2>/dev/null; then
    brew upgrade shirosoralumie648/kiana/kiana || exit 1
  else
    brew install shirosoralumie648/kiana/kiana || exit 1
  fi
)
```

`packages` 分支目录名按 tap 规则对应 `shirosoralumie648/kiana`，因此装的是 `shirosoralumie648/kiana/kiana` 这个 formula。重跑整块时：已安装则执行 `brew upgrade shirosoralumie648/kiana/kiana`，未安装则执行 `brew install shirosoralumie648/kiana/kiana`。若 Homebrew 版本较旧、不识别 `brew trust --tap`，块会打印提示并继续尝试安装；若仍被信任检查拒绝，手动执行 `brew trust --tap https://github.com/shirosoralumie648/kiana` 即可。

**Scoop（Windows x64，`packages` 分支首次播种后可用）** 不要添加桶：Scoop 的桶添加子命令只克隆默认分支 `master`，会忽略 URL 里的 `packages` 路径且不允许同一远端 URL 重复加桶。直接用 URL 安装（播种前该 URL 返回 404）：

```powershell
scoop install https://raw.githubusercontent.com/shirosoralumie648/kiana/packages/bucket/kiana.json
```

**winget（Windows x64）**：包 ID 为 `Shirosoralumie648.Kiana`。发布流程会把三份 YAML 提交到外部仓库 `microsoft/winget-pkgs`（配置了 `WINGET_TOKEN` Secret 时自动提 PR，未配置时 CI 打印中文手动指引并正常跳过）。上游合并并签好微软 CLA 之前处于**「上架后可用」**状态，上架后执行 `winget install --id Shirosoralumie648.Kiana -e`。手动提交工具 `wingetcreate` 用的是 `WINGET_CREATE_GITHUB_TOKEN` 或 OAuth `wingetcreate token -s`，与本仓库 CI 的 `WINGET_TOKEN` 不是一回事。

### 1.5 升级、PATH 冲突与卸载

升级方式与安装方式对应：

| 安装方式 | 升级命令 | 卸载命令 |
| --- | --- | --- |
| 脚本 | 重跑安装脚本，或加 `--version` / `-Version` 指定版本 | 先重新下载安装脚本到独立临时文件（POSIX：`curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh -o /tmp/kiana-install.sh`；Windows：`Invoke-WebRequest -Uri https://github.com/shirosoralumie648/kiana/releases/latest/download/install.ps1 -OutFile "$env:TEMP\kiana-install.ps1"`），再先跑 `bash /tmp/kiana-install.sh --uninstall --dry-run` 或 `powershell -NoProfile -ExecutionPolicy Bypass -File "$env:TEMP\kiana-install.ps1" -Uninstall -DryRun` 试运行，确认后去掉 `--dry-run` / `-DryRun` 并删掉该临时文件 |
| Homebrew | 先 `brew update` 再 `brew upgrade shirosoralumie648/kiana/kiana` | `brew uninstall shirosoralumie648/kiana/kiana` |
| Scoop | 只运行 `scoop update kiana`（重跑 `scoop install https://raw.githubusercontent.com/shirosoralumie648/kiana/packages/bucket/kiana.json` 对已安装版本只警告并以退出码 0 结束，不会升级） | `scoop uninstall kiana` |
| winget（上架后） | `winget upgrade --id Shirosoralumie648.Kiana -e` | `winget uninstall --id Shirosoralumie648.Kiana -e` |

注意事项：

- **Homebrew 不要用 untap 子命令重来**，也不要把远端 HEAD 改成默认分支探测（`--auto`）。1.4 节 Homebrew 块内不会强删目录：遇到非 git 目录、没有有效 HEAD 的残缺 `.git`、worktree 链接目录或切分支失败时，会自动把整个 `$TAP_DIR` 移动到同级唯一的 `homebrew-kiana.backup.<时间戳>.<PID>` 目录（多次冲突不嵌套、不覆盖）再重新克隆。原文件都保留在备份目录里，请核对备份内容后自行删除具体备份路径。Scoop 若执行 `scoop update kiana` 提示找不到新版本，先确认 `packages` 分支已播种、来源 URL 不返回 404，不要反复重跑 `scoop install`。
- **卸载保留数据**：安装脚本卸载只清理受管二进制、带校验标记的发行目录与受管入口，保留你的 `~/.kiana` 个人设置、模型配置和会话数据，也不删你的 shell 启动文件。确认不再需要备份后，再手动删启动文件里带 `# Kiana CLI` 标记的行和残留的 `~/.kiana` 数据。命令 `kiana uninstall <source>` 卸载的是扩展包，不是 CLI 本体。
- **PATH 冲突排查**：Linux / macOS 用 `type -a kiana`（Bash/Zsh 内建）查看所有同名可执行文件的命中顺序；Windows PowerShell 用 `Get-Command kiana -All`。若排在最前面的是系统目录里的旧版本，调整 shell 启动文件中的 PATH 顺序并执行 `hash -r`（或重开终端），也可把安装路径放到前面，例如 `export PATH="$HOME/.kiana/bin:$PATH"`。
- **平台安全与运行库提示**：macOS 未公证包会被 Gatekeeper 拦截，请确认哈希无误后通过「隐私与安全性」允许本次打开或右键打开，不要全局关闭保护；Windows 未签名包会有 SmartScreen 提示；Windows 提示缺少 `VCRUNTIME140.dll` 时按[运行环境](#运行环境)安装微软 VC++ x64 运行库；Linux 报 `GLIBC_2.35 not found` 说明本机 `glibc` 低于 2.35，请用较新系统或[从源码构建](#13-从源码构建备选)。

### 1.6 下载引导页与 Kiana IDE / VS Code 的区别

离线自包含引导页是仓库里的 [`docs/download.html`](../../download.html)（需先保存到本地再用浏览器打开；在 GitHub 网页点链接只看得到 `blob` 源码视图）。它放在仓库中而不部署到 GitHub Pages（仓库默认分支 `master` 保持不动）。没克隆仓库时先拿原文件：打开 Raw 地址 `https://raw.githubusercontent.com/shirosoralumie648/kiana/dev/docs/download.html`，其响应为 `text/plain; charset=utf-8` 且带 `nosniff`（`x-content-type-options`）头，浏览器只显示纯文本源码；在该 Raw 页按 `Ctrl+S`（macOS `Cmd+S`）另存为 `kiana-download.html`（选「所有文件」并保留 `.html` 后缀）后本地双击，或在 GitHub 仓库主页 `Code → Download ZIP` 下载解压后双击 `docs/download.html`。打开后页面按 `navigator.userAgent` / `navigator.platform` 高亮当前系统主按钮并给出一行安装命令，顶部有 9 个小节的目录跳转。三种本地打开方式：用文件管理器双击或终端 `open docs/download.html`（Linux 用 `xdg-open docs/download.html`）；在仓库根目录执行 `python3 -m http.server 8000 --bind 127.0.0.1` 后浏览器打开 `http://127.0.0.1:8000/docs/download.html`；或把单个 HTML 文件拷走用浏览器打开。引导页不加载任何外部脚本或图片，离线可读；联网时只向 GitHub API 发一次请求尝试把下载按钮换成直链，失败不影响按钮跳发布页。

三者的边界：

- **终端 `kiana` CLI** 是 Agent、Work、命令行和协议的统一入口，本页 1.1–1.5 安装的都是它。
- **Kiana IDE** 是独立的桌面编辑器（`kiana-ide`），安装包自带 CLI/Host 且不会替换系统上已有的 `kiana` 命令，获取方式见 [Kiana IDE](kiana-ide.md)。
- **VS Code 扩展**（`kiana-vscode-<版本>.vsix`）只是 VS Code 里的启动入口，不含 CLI 与模型，要求 VS Code 1.85+，详见 [VS Code 扩展](ide.md)。

## 2. 首次启动

在项目目录运行 `kiana --app agent` 进入编程会话。在任意目录运行 `kiana work` 进入个人工作台。首次使用可以按 `Ctrl+P` 查找命令。详见[在终端中使用 Kiana](interactive-mode.md)。

在 Linux 和 macOS 上，普通 `kiana` 默认在[常驻终端](daemon.md#常驻终端与-ssh-续接)里运行：关掉窗口或 SSH 断线后任务继续，重新在同一个项目目录运行 `kiana` 会提示「上次的任务还在进行」，按 Enter 接上。设 `KIANA_KEEP_ALIVE=0` 关掉常驻（关窗就停）。`kiana terminal --list` 列出后台终端，`kiana terminal --stop --name <名称>` 停止。Windows 不支持常驻。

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

在 Linux 和 macOS 上，普通 `kiana` 默认在[常驻终端](daemon.md#常驻终端与-ssh-续接)里运行：关掉窗口或 SSH 断线后任务继续，重开同一目录的 `kiana` 按 Enter 接上；设 `KIANA_KEEP_ALIVE=0` 关掉常驻。在常驻终端里，只要还有未完成的事（在跑的任务、工具审批卡、项目审批卡等），按 `Ctrl+D` 会问「在后台继续」「停止」「取消」；非持久模式仍按原样退出。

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
