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

## 对话和执行记录

Agent 纯文本及代码保留原始换行和制表符。回复支持标题、列表、表格、行内公式文本与带基础语法颜色的代码块。文件引用只打开当前受信工作区内的真实路径。代码块可复制或插入当前文件。需要替换时先选择目标文本，再点预览应用；审阅差异与确认后才会写入编辑器。工具历史按步骤折叠，失败步骤默认展开。已知的模型用量来自历史消息，未提供的数值不显示。喜欢／不喜欢仅留本机，重新生成会先确认并追加重试消息。

反引号包住的相对文件路径可包含中文目录名、空格和 `#`，末尾可加 `:行号`。带目录分隔符的相对路径、常见文件扩展名的根目录文件和带明确行号的文件名都可跳转；其他根目录文件可写 `./file.ext` 明确引用。这样 `console.log`、`user.name` 和 `object.field` 等普通代码不生成文件按钮。根目录单段名称根据常见文件扩展名启发式识别，像 `config.json` 这样的代码成员与同名文件无法只凭文本区分。打开时按回复所属的可信工作区解析真实文件，拒绝工作区外路径、不存在的文件及超出文件行数的行号；拒绝时会显示无法打开的原因。`tests/conversation-links.test.mjs` 从回复渲染一路验证按钮动作、真实文件解析和跳行，并覆盖网址、普通代码、无效行号与同名文件工作区归属；它由 `npm test` 自动运行。

有现成的 Chrome 时可以执行 `KIANA_CHROME=/opt/google/chrome/chrome node --test tests/conversation_window.test.mjs`。该测试覆盖安全节点、换行、长列表的增量更新和使用量转换。安装包窗口 smoke 测试也包含多行回复夹具。

当前没有完整 LaTeX 排版、符号搜索、命令终端转播或完整每轮跨调用费用汇总。面板会显示保存在历史记录中的工具结果和可用费用字段。

代码中形如 `calculate()` 的函数引用可使用当前工作区的符号提供器跳转。当多个相同函数名都在工作区内时，先选择定义。输入为 `$...$` 的行内公式使用浏览器 MathML 显示，支持常见单字符运算、部分希腊字母和简单 `\frac{a}{b}`。完整 TeX 命令仍显示为有限语法。

当前运行时收到的终端增量可在只读终端查看。这个终端没有 shell 或输入处理器，并限制最近输出的保存量。每轮仅合计确实存在的历史模型 token 与金额字段，缺少任一调用数据时相应总数留空。上下文数字来自最后一次调用的已知用量，并非已用百分比。

## 消息没有发出去时

点发送后输入框会清空。如果消息最后没有被处理，原文会放回输入框，上方写明原因。这时已经在写新内容的话，原文放在新内容前面，两段都留着。

| 情况 | 提示 |
| --- | --- |
| 正在重连，或当前任务还没结束 | 消息没有发出，连上或结束后再发 |
| Host 收下了，但没能开始，比如没选模型、上游没有可用的凭据 | 这条消息没有开始处理，后面跟着原因 |
| 还没开始处理就点了停止 | 已停止，这条消息还没有开始处理 |
| 没等到 Host 的确认 | 可能没有发出，先看对话里有没有开始处理，再决定要不要重发 |

原因会一直留到下次发送，重连不会清掉它。消息不会自动重发，由用户决定。已经开始处理、中途才失败的，原文不放回输入框，避免同一件事做两遍；模型请求失败时，对话里另有一条说明。

等待审批时如果读取失败，面板会隔 0.5 到 8 秒重试，直到审批卡出现。

`npm test` 里的 `tests/sending.test.mjs` 用真实的扩展代码和一个按剧本回应的 Host 检查这些情况。输入框的行为在 `tests/sending_window.test.mjs`，需要设置 `KIANA_CHROME`。

## 计划、提问和待办

Agent 顶部显示 Host 当前的权限状态。可以点「进入计划模式」，也可以在消息框输入 `/plan`。计划期间禁止写文件，批准后恢复进入计划前的权限。选择「只问不改」会启用只读权限，退出时恢复之前的权限。设置为严格计划时，退出仍须按该设置批准。

展开「计划文档」可查看 Markdown，空闲时可以保存编辑。计划更新后，旧版本的保存请求会被拒绝。选中一行并点「为当前行留意见」，再点「继续修改」，意见会交给当前 Agent。点「批准并开始」会把决定交给正在等待的 Agent 回合。普通计划也可在回合结束后点「退出计划模式」，或输入 `/plan off`。

主动提问支持单选、多选、自定义回答和跳过。待办固定在对话上方，以会话记录的状态为准。面板重开或连接中断后，仍在同一 Host 进程中等待的卡片会恢复，超时或取消后移除。面板和 IDE 的「终端审批」共享同一决定，同一个请求只接受最先有效的提交。独立启动的 CLI 使用自己的会话。若 Host 进程退出，未提交的回答和行意见会丢失，计划状态与已保存文档仍由会话记录管理。

在 `ide/` 运行 `KIANA_CHROME=/opt/google/chrome/chrome npm test` 可复核面板，包括单选、多选、行意见和权限显示。Host 的 `daemon_local_surfaces` 测试使用回环连接验证恢复、权限、重复提交和计划版本。
