# Kiana IDE 维护说明

`ide/` 维护 Code - OSS 的产品层、内置面板、原生模块与 Linux 打包流程。版本固定在 [upstream.lock.json](upstream.lock.json)。第一次使用请看[用户指南](../docs/wiki/user/kiana-ide.md)。上游合并策略见 [ADR-021](../docs/wiki/decisions/ADR-021-KIANA-IDE.md)。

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

首次打包会下载锁定的 VSCodium Debian 包与对应的 Code - OSS 工作台源码。离线构建可提前在 `ide/cache/` 或 `KIANA_IDE_CACHE` 指定的目录放入锁文件中的 `distribution.asset` 和 `upstream-workbench.ts`。摘要不匹配会中止构建。请核对文件和锁定版本，避免跳过校验。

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

此入口用于移植和审查源码改动。日常 Linux 安装包复用 VSCodium 编译好的开放运行时，按固定源码检查和应用工作台改动。完整重编译 Electron 和 Code - OSS 不在这条 CI 路径中。
