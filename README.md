# Kiana

**Kiana 是一个用 Rust 编写的编程助手和个人工作台。** 在项目目录里用 Agent 读代码、改文件、跑测试。要跟进几件事，打开 Work，把目标交给个人 PM，随时查看负责人、证据和待确认事项。

[下载最新版](https://github.com/shirosoralumie648/kiana/releases/latest) · [下载与安装引导页](docs/download.html)（离线 HTML 需先保存到本地再双击打开，在 GitHub 网页点链接只看得到源码；本地另存方法见下一段） · [安装与校验](docs/wiki/user/getting-started.md) · [配置模型](docs/wiki/user/models-and-providers.md) · [VS Code](docs/wiki/user/ide.md) · [项目 Wiki](docs/wiki/00-README.md)

离线引导页说明：仓库未开启 GitHub Pages。在 GitHub 网页点上面的引导页链接打开的是 `blob` 源码视图；改点 Raw 地址 `https://raw.githubusercontent.com/shirosoralumie648/kiana/dev/docs/download.html` 也只返回 `text/plain` 并带 `nosniff` 头的纯文本源码，浏览器不会执行页面。请在 Raw 页按 `Ctrl+S`（macOS 按 `Cmd+S`）另存为 `kiana-download.html`（后缀保持 `.html`，不要存成 `.txt`）后双击，或在仓库主页 `Code → Download ZIP` 下载解压后打开 `docs/download.html`。

先分清三个不同的东西：

- **终端 `kiana` CLI**：在终端里用的 Agent 和 Work（两个终端都内置在 `kiana` 里）。压缩包名是 `kiana-<tag>-<平台>`（`.tar.gz` 或 `.zip`），也从 GitHub [最新发布页](https://github.com/shirosoralumie648/kiana/releases/latest)获取。
- **Kiana IDE**：独立的桌面编辑器，内置 Agent、Work、项目审批和 Git 差异审查，启动命令是 `kiana-ide .`。安装包名是 `kiana-ide-<版本>-<平台>`（`.deb` / `.dmg` / `.exe`），安装包自带 CLI 且不会替换系统上已有的 `kiana` 命令。历史 `v0.1.0` 发布页没有附带 IDE 安装包，获取途径（Release、分支构建 artifact、自行构建）见 [Kiana IDE 安装说明](docs/wiki/user/kiana-ide.md)。
- **VS Code 扩展**：在已有 VS Code（要求 1.85+）里从集成终端启动 CLI。文件是 `kiana-vscode-<版本>.vsix`，**不含** CLI 和模型，也未上架 Marketplace，必须先单独安装 `kiana` 再从 VSIX 安装。见 [VS Code 扩展](docs/wiki/user/ide.md)。

不想自己拼文件名或核对哈希，把离线引导页 [`docs/download.html`](docs/download.html) 保存到本地后双击打开即可用（在 GitHub 网页点链接只看得到 HTML 源码；可在 Raw 页 `Ctrl+S` / `Cmd+S` 另存为 `kiana-download.html` 或 `Code → Download ZIP` 下载解压），不依赖 GitHub Pages；脚本开启时会用 `navigator.userAgent` / `navigator.platform` 识别 Windows、macOS（arm64 / x86_64）或 Linux x86_64，立即高亮唯一主下载按钮、给出一行安装命令并框出对应安装块，顶部目录可跳到 9 个小节，复制失败会明确提示而不谎报“已复制”。本 README 只展示真实存在的终端截图（下方 Agent / Work 截图），Kiana IDE 的界面截图目前请在 IDE 构建产物的界面测试图片中查看，不用 Web 工作台截图冒充。

## 第一次运行

### 终端 CLI：安装脚本（Linux / macOS / Windows）

Linux 和 macOS 可以直接运行发布页的安装脚本。下面这段先把脚本下载到独立临时文件再执行：下载或安装失败都会非零中止，不会改当前会话 PATH、也不会拿旧版 `kiana --version` 冒充成功；安装器退出码为 0 后才把安装根目录（默认 `~/.kiana`）的 `bin` 加到当前会话并验证版本。当前最新正式版 `v0.1.0` 的安装器本身不会自动改 `PATH`。希望先核对来源时，请按[构建证明与摘要校验](docs/wiki/user/getting-started.md#核对发布来源)下载并检查脚本。

```sh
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

Windows PowerShell 5.1 或 7 运行下面这段（下载到系统临时目录随机命名的新文件，不覆盖当前目录的 `install.ps1`；用只对这一次子进程生效的 `-ExecutionPolicy Bypass` 运行，避开 Windows 客户端 PowerShell 5.1 默认 `Restricted` 策略拦截；安装器退出码为 0 后把安装根目录的 `bin` 加进当前窗口会话 PATH）：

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

两段代码块本身都不传 PATH 写入开关：`v0.1.0` 旧安装器不写启动文件；开发分支的新版安装器会在交互式终端询问（POSIX 从 `/dev/tty` 读取，Windows 用 `Read-Host`）是否把安装根目录的 `bin` 写入启动文件（Bash、Zsh、Fish）或 Windows 用户 PATH——只有你回答同意才写入，无人值守或非交互环境默认不写。不希望写启动文件时在提示中回答否即可（代码块会先把 `bin` 加到当前会话 PATH）。PowerShell 的 `-ExecutionPolicy Bypass` 只对那一次 `powershell` 子进程生效，不修改系统或用户永久执行策略；若企业组策略仍拦截，请改用第 7 节手动解压。设置 `KIANA_INSTALL_ROOT` 自定义目录时两段块都会读取该变量。新版的可选兼容客户端可另加 `bash -s -- --with-codex`（当前 `v0.1.0` 归档已自带 `kiana-codex`）。完整选项与卸载见[安装步骤](docs/wiki/user/getting-started.md#使用安装脚本)。

### 包管理器安装 CLI（Homebrew / Scoop / winget）

**Homebrew（macOS arm64 / x86_64、Linux x86_64，`packages` 分支首次播种后可用）**：上游 Homebrew 已拒绝通过 URL 加载 formula，下面这段把 `packages` 分支克隆为 tap 后按名称安装。注意：GitHub 远端目前还没有 `packages` 分支（`refs/heads/packages` 返回 404），只有 `publish=true` 的正式非预发布版发布成功、或维护者按[发布文档手动播种](docs/wiki/13-release-and-compatibility.md#包管理器清单元数据)一次后才会创建；合并到 `dev` 或跑 `PUBLISH=False` 的自动候选流程都不会创建它。播种前执行下面整块会在 `git clone` 或 `git fetch` 处以非零退出码中止，**不会**执行 `brew install` 或 `brew upgrade`：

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

升级重跑上面整块即可（它会拉取 `packages` 并执行 `brew upgrade`），或先执行 `brew update` 再执行 `brew upgrade shirosoralumie648/kiana/kiana`。整块在子 shell 中运行：已存在的 tap 若停在 `master`、或只克隆了 `--single-branch packages` 缺少 refspec，都会改好抓取规则并把当前分支、`origin/HEAD` 指到 `packages`（固定写死分支名，不用探测默认分支的 `--auto`）。不要用 Homebrew 的 untap 子命令重来，块内也不会强删目录：遇到非 git 目录、无有效 HEAD 的残缺 `.git`、worktree 链接目录或切分支失败时，先把原目录 `mv` 到旁边唯一的 `homebrew-kiana.backup.<时间戳>.<PID>` 备份目录（多次冲突各自独立命名、不会嵌套进旧备份，脚本保留在磁盘上不删），确认备份里没有要保留的文件后由你自己删除该具体备份路径。其他架构（如 Linux arm64）会被 formula 明确报错拒绝。

**Scoop（Windows x64，`packages` 分支首次播种后可用）**：Scoop 的桶添加子命令只克隆仓库默认分支 `master`、不认 `packages` 分支，所以直接用 `packages` 分支上的 JSON URL 安装。与 Homebrew 相同，远端 `packages` 分支尚未播种前下面 URL 返回 HTTP 404，此时请先改用上面的安装脚本：

```powershell
scoop install https://raw.githubusercontent.com/shirosoralumie648/kiana/packages/bucket/kiana.json
```

升级**只**执行 `scoop update kiana`（它会按安装记录里的来源 URL 重新下载清单与归档）。已装过 kiana 后再重跑 `scoop install https://raw.githubusercontent.com/shirosoralumie648/kiana/packages/bucket/kiana.json` 只会提示 `'kiana' (...) is already installed` 并以退出码 0 结束，不会升级版本；若 `scoop update kiana` 报错，先检查 `packages` 分支是否已播种、上面 URL 是否仍 404 及网络连接，不要靠重跑安装命令绕过。

**winget（Windows x64，上架后可用）**：清单 ID 为 `Shirosoralumie648.Kiana`，需要提交到外部仓库 `microsoft/winget-pkgs` 并通过微软 CLA 与上游审核。**当前在上游合并前是「上架后可用」状态**，上架后执行：

```powershell
winget install --id Shirosoralumie648.Kiana -e
```

急着装请先用上面的安装脚本或 Scoop；想提前手动提交 winget PR 见[发布与兼容性](docs/wiki/13-release-and-compatibility.md#包管理器清单元数据)。

### 打开第一个会话

```sh
kiana --version
kiana --list-models
```

| 从哪里开始 | 试一次 |
| --- | --- |
| [在当前项目使用 Agent](docs/wiki/user/interactive-mode.md) · `kiana --app agent` | 输入 `@` 选择文件。先问“这个模块的入口在哪，哪些测试覆盖它？”运行中按 Enter 补充要求，按 Tab 把下一条放入队列。 |
| [打开个人工作台](docs/wiki/user/work-teams.md) · `kiana work` | 交代目标和验收条件。按 F7 规划团队，F4 查看流程，F2 跟进任务。输入 `/web` 打开本机网页。 |
| [安装 Kiana IDE](docs/wiki/user/kiana-ide.md) · `kiana-ide .` | 独立桌面编辑器里的 Agent、Work 和终端审批，逐块检查模型改动（获取方式见链接内三种途径）。 |
| [在项目里接单和验收](docs/wiki/user/agent-and-work.md) · `kiana --app work` | 在项目目录打开项目 PM 会话，检查派工和本地执行证据。 |

两个终端都支持鼠标。点击命令、标签或列表项，滚轮滚动指针所在区域。按 `Ctrl+\` 可切换回终端原生选字。没有模型凭据也可以[用临时档案体验 Work](docs/wiki/user/personal-desk-web.md#先用临时档案体验)。

| Agent | Work |
| --- | --- |
| [![Agent 会话](docs/wiki/user/assets/agent-tui-chat.png)](docs/wiki/user/interactive-mode.md) | [![Work 个人工作台](docs/wiki/user/assets/work-tui-home.png)](docs/wiki/user/work-teams.md) |

截图来自演示环境。实际模型、项目与权限取决于本机配置。

## 开发与维护

工作区包含 29 个 crate。先读[维护者入门](docs/wiki/maintainer/onboarding.md)和[架构导览](docs/wiki/03-architecture.md)，再按[验证矩阵](docs/wiki/12-validation.md)选择测试。构建发行版请查看[发布流程](docs/wiki/13-release-and-compatibility.md)，升级前查看[变更记录](CHANGELOG.md)。

Kiana 使用 [MIT 许可证](LICENSE)。第三方组件见 [NOTICE](NOTICE)，安全问题请按[披露流程](SECURITY.md)报告。
