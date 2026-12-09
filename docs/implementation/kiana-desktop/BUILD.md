# Desktop 构建与发布

以下命令从仓库根目录运行。根 Cargo 工作区包含 `kiana-host` 与 `kiana-desktop-core`，通过 `exclude = ["desktop"]` 隔离 Tauri 2。产品窗口渲染 `desktop/ui` 的 SolidJS `<LiveWorkbench />`，由 `desktop/src-tauri` 的壳监管本地宿主。Rust 工具链和各平台 WebView 依赖见 [根清单](../../../Cargo.toml)与[发布工作流](../../../.github/workflows/release.yml)。

在本仓库的构建环境中，先设置统一的 Cargo 产物目录。后续 Cargo、门禁和打包命令沿用同一组环境变量。

```bash
export CARGO_TARGET_DIR=/data/cargo-target CARGO_INCREMENTAL=0
```

## 前端构建与检查

有 `desktop/ui/package-lock.json` 时使用 `npm ci`。没有 lockfile 的工作副本先运行 `npm --prefix desktop/ui install`。

```bash
npm --prefix desktop/ui ci
npm --prefix desktop/ui run build
npm --prefix desktop/ui test
node desktop/scripts/gen-types.mjs --check
bash desktop/scripts/check-gates.sh
```

`npm test` 运行 Node 协议测试和 Vitest 组件测试，`npm --prefix desktop/ui run test:e2e` 运行 Playwright。浏览器预览可用 `npm --prefix desktop/ui run dev`。访问 `/?lab=1` 可打开 Cockpit Lab。浏览器版 `LiveWorkbench` 从 `VITE_KIANA_DAEMON_URL` 与 `VITE_KIANA_HOST_TOKEN` 读取本地开发宿主连接信息。

## Rust 构建和无窗口冒烟

```bash
cargo build --locked -p kiana-host -p kiana-desktop-core
cargo test --locked -p kiana-host -p kiana-desktop-core
cargo test --locked --manifest-path desktop/Cargo.toml
cargo run --locked -p kiana-host -- --print-schema
cargo run --locked --manifest-path desktop/Cargo.toml -p kiana-desktop-shell -- \
  --smoke --host-bin "$CARGO_TARGET_DIR/debug/kiana-host"
```

默认桌面 Rust 测试无需 WebView。无窗口 `--smoke` 验证内嵌 schema、CSP、七个原生命令和窗口权限。传入 `--host-bin` 时还调用该二进制的 `--print-schema` 比对。根工作区 Tauri 隔离检查由 `desktop/scripts/check-root-workspace.sh` 提供，完整门禁涵盖协议生成、审批和 i18n。

## 原生窗口与打包

Linux 需要 WebKitGTK 4.1 开发包和 Tauri 依赖，macOS 需要 Xcode 工具链，Windows 需要 WebView2 和 MSVC 工具链。先完成前端构建，确认 `desktop/ui/dist` 已生成。

```bash
bash desktop/scripts/stage-host-sidecar.sh release
cargo run --locked --manifest-path desktop/Cargo.toml -p kiana-desktop-shell \
  --features tauri-runtime -- --host-bin "$CARGO_TARGET_DIR/debug/kiana-host" --workspace "$PWD"
```

`--host-bin` 与 `KIANA_DESKTOP_HOST_BIN` 可指定宿主。未覆盖时，依次搜索应用同目录、应用资源目录和 `PATH`。`--workspace` 优先于 `KIANA_DESKTOP_WORKSPACE`，随后使用当前目录。打包脚本将 `kiana-host-<target-triple>`（Windows 含 `.exe`）放入 `desktop/src-tauri/binaries`，由 Tauri 的 `bundle.externalBin` 取用。

```bash
cargo install tauri-cli --version 2.13.0 --locked
(cd desktop && cargo tauri build --features tauri-runtime)
```

发布流程与记录要求见[发布工作流](../../../.github/workflows/release.yml)和 [WP23 v2 验收项](../../plans/plan/v2/WP23-desktop-v1.v2.md)。签名、公证、受控更新与回滚、GUI 交互及性能测试以各发布目标的实际验收记录为准。
