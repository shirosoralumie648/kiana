# Kiana IDE 维护说明

`ide/` 维护 Code - OSS 的产品层、内置面板、原生模块与 Linux、macOS、Windows 打包流程。版本固定在 [upstream.lock.json](upstream.lock.json)。第一次使用请看[用户指南](../docs/wiki/user/kiana-ide.md)。上游合并策略见 [ADR-021](../docs/wiki/decisions/ADR-021-KIANA-IDE.md)。

## 构建 Linux amd64 安装包

从仓库根目录执行。使用项目的 Rust 工具链、Node.js 24、Git、curl、binutils、dpkg、dpkg-dev 和常用 Linux 图形库。CI 在 Ubuntu 22.04 安装依赖，具体版本和参数见 [ide.yml](../.github/workflows/ide.yml)。

```sh
npm --prefix ide ci --ignore-scripts --no-audit --no-fund
cargo build --release --locked -p kiana-coding-agent --bin kiana -p kiana-env --bin kiana-env
npm --prefix ide run native
npm --prefix ide test
npm --prefix ide run package
(cd ide/dist && sha256sum --check *.deb.sha256)
```

默认从 `target/release` 取 CLI 和 `kiana-env`，从 `ide/native/target/release` 取 `libkiana_ide_native.so`。使用统一的 Cargo 目标目录时，将 `KIANA_IDE_CLI_DIR` 和 `KIANA_IDE_NATIVE_DIR` 设为实际包含二进制的目录。调试构建也可以指定相应的 `debug` 目录。分发前会剥离符号。

安装包在上游编辑器的依赖之外，用 `dpkg-shlibdeps` 从已剥离符号的 CLI、环境辅助进程和原生模块推导运行库版本。CI 以 Ubuntu 22.04 为基线，并在该环境模拟安装。自行在更新的系统编译时，生成的包可能需要该环境提供的更新版运行库。

首次打包会下载对应架构的 VSCodium 包与对应的 Code - OSS 工作台源码。离线构建可提前在 `ide/cache/` 或 `KIANA_IDE_CACHE` 指定的目录放入锁文件中 `distribution.platforms` 对应的安装源 和 `upstream-workbench.ts`。摘要不匹配会中止构建。请核对文件和锁定版本，避免跳过校验。

## 验证安装包

```sh
cd ide
dpkg-deb --extract dist/*.deb .build/installed
node tests/native.mjs .build/installed/usr/share/kiana-ide/resources/app/extensions/kiana/bin
mkdir -p test-results
KIANA_DESK_SCREENSHOTS="$PWD/test-results" xvfb-run -a -s "-screen 0 1480x940x24" npm run smoke
```

测试需要 Python 3、Xvfb、xauth 和中文字体。桌面测试使用包内 Electron，无需再下载浏览器。每次建立新的 HOME、Git 仓库、离线模型和回环服务。窗口测试在隔离的 Xvfb 里使用测试专用的 Chromium 参数，先验证受限工作区不会启动 Host，再对临时项目执行受信测试。产品启动器不添加这些参数。

| 核对位置 | 关注点 |
| --- | --- |
| `scripts/fork.mjs` | 同一份源代码和已构建产物补丁、图标、工作台校验、Open VSX |
| `native/src/lib.rs` | Node-API、HTTP 子进程、事件恢复、受限的个人设置写入 |
| `extension/src/host.ts` | 同一 Host 的握手、快照、订阅、配置、模型和审批 |
| `extension/src/work.ts` | 个人管家与账号工单、权限确认、终端已有的派工行为 |
| `extension/src/review.ts` | 写入来源、文件摘要、Git 差异和撤销 |
| `tests/terminal.py` | 另开真实 PTY，用同一项目的 `/approvals` 处理审批 |
| `tests/smoke.mjs` | 真实窗口、CodeLens、终端竞答、设置保存、崩溃和恢复 |

## 在源码树上复核变更

需要修改工作台源码时，在独立、干净的 [Code - OSS 版本](https://github.com/microsoft/vscode/tree/e646868227c3e3a9e3f24277c8c7220be42c0be7)上应用同一层改动。下面的命令会修改指定的上游工作树。先完成上面的打包和解包步骤，在仓库根目录运行。

```sh
node ide/scripts/fork.mjs "$CODE_OSS_CHECKOUT" \
  ide/.build/installed/usr/share/kiana-ide/resources/app/extensions/kiana/bin
git -C "$CODE_OSS_CHECKOUT" diff --stat
```

此入口用于移植和审查源码改动。各平台安装包复用 VSCodium 编译好的开放运行时，按固定源码检查和应用工作台改动。完整重编译 Electron 和 Code - OSS 不在这条 CI 路径中。

## 其他平台和发布

使用原生架构的 Node.js 24、Rust、Git 和 curl，运行上面的构建命令到 `npm --prefix ide run package` 为止。macOS 还需 Python 3、Xcode 命令行工具、ditto、iconutil 和 hdiutil。Windows x64 使用 MSVC、`%SystemRoot%\System32` 中的 `tar.exe`、`curl.exe` 和 Inno Setup 6。即使从 Git Bash 启动也要使用系统解压程序，避免把盘符当作远程主机。打包脚本按系统选择动态库和可执行文件，拒绝没有固定摘要的平台。Windows 安装在当前用户的 Programs 下。

在干净的 `ide/.build` 下执行 `node ide/scripts/verify.mjs`，校验后安装到测试目录。macOS 会挂载磁盘映像、复制程序并检查签名。Windows 会在测试用户下静默运行安装程序。原生窗口测试使用 `tests/workspace.mjs`，具体入口见[工作流](../.github/workflows/ide.yml)。先用没有模型的临时个人目录连本机测试服务，再在两个项目中分别批准和拒绝同名文件的写入。

[发布工作流](../.github/workflows/release.yml)对同一提交调用这四个原生构建。通过窗口测试后，收集四份安装包和四份 SHA-256 文件。核对发行版号、文件格式、摘要、综合清单和 GitHub 来源证明后，复用现有候选包和发布流程。发布前同步仓库、IDE、内置扩展和原生桥的版本与锁文件。已有版本的附件不自动修改。

### 有发行证书后接入签名

当前流程只为修改后的 macOS 程序生成临时签名。CLI 发布证书开关不覆盖独立 IDE。接入证书时将签名步骤放在受保护的发布环境，禁止向 PR 和常规分支构建提供证书。

1. macOS 使用独立临时钥匙串导入 Developer ID Application 身份。按 [Apple 发行签名说明](https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac)核对 Electron 各进程需要的权限，从原生模块、CLI、Helper 和 Framework 到主程序逐层启用强化运行时、可信时间戳及签名。替换临时签名步骤，用 `codesign --verify --deep --strict` 验证。创建并签名 DMG，依照 [Apple 公证流程](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow)使用 `xcrun notarytool submit <包> --keychain-profile <配置> --wait`，核对 Accepted 后执行 `xcrun stapler staple <包>` 和 `xcrun stapler validate <包>`。在新账户下再测挂载、Gatekeeper、启动与 Host。
2. Windows 使用受保护的证书存储或硬件签名服务。按 [SignTool 文档](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool)对自建 EXE、DLL 和 Node 原生模块先执行 `signtool sign /fd SHA256 /tr <时间戳服务> /td SHA256 /sha1 <证书指纹> <文件>`，然后构建并签署安装程序，逐一用 `signtool verify /pa /all /v <文件>` 检查。安装后再核对发布者与启动。
3. 使用签名、公证和装订全部完成后的字节重新生成校验文件、运行安装测试，再封存候选版本。签名或公证失败时中断发布，作业退出后清理钥匙串与临时文件。
