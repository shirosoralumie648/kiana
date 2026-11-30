# Desktop 构建与发布

以下命令从仓库根目录运行。`desktop/` 作为独立 Cargo workspace 由根 `Cargo.toml` 的 `exclude = ["desktop"]` 隔离；离线构建命令要求本地已预缓存对应依赖；尚未在目标真机或带 WebView 的 GUI 环境中执行的打包、签名、交互式 E2E 与性能基准均标记 `[未核实]`。见 [WP22 v2](../../plans/plan/v2/WP22-desktop-mvp.v2.md)和 [WP23 v2](../../plans/plan/v2/WP23-desktop-v1.v2.md)。

## 根 workspace 与 Rust 验证

根 `Cargo.toml` 的 `[workspace]` 设置 `exclude = ["desktop"]`。根 `Cargo.toml`、`Cargo.lock` 包名和根 `cargo metadata` 包图均须零 `tauri` 引用。Tauri 依赖仅进入 `desktop/Cargo.toml` 所管的独立 workspace。默认桌面包测试可在无 WebView 环境运行。离线命令需要预先缓存相应依赖。见 [根清单](../../../Cargo.toml)和[隔离检查](../../../scripts/check_desktop_isolation.py)。

```bash
cargo build --locked --offline -p kiana-host -p kiana-desktop-core
cargo test --locked --offline -p kiana-host -p kiana-desktop-core
cargo run --locked --offline -p kiana-host -- --print-schema
cargo metadata --locked --offline --filter-platform x86_64-unknown-linux-gnu --format-version 1
python3 -B scripts/check_desktop_isolation.py --check-metadata
python3 -B scripts/check_no_approve_in_shell.py
python3 -B scripts/check_i18n_catalog.py
```

宿主 `--print-schema` 从 WP21 manifest 导出类型、方法、事件和操作。桌面脚本据此检查生成类型漂移。隔离检查守住根包图，shell 检查拦截审批捷径，i18n 检查比对双语词条和占位符。见 [schema 导出](../../../crates/kiana-host/src/schema.rs)、[shell 检查](../../../scripts/check_no_approve_in_shell.py)和 [i18n 检查](../../../scripts/check_i18n_catalog.py)。

## 桌面工程构建与门禁

Node 26 原生执行 `node --test desktop/ui/tests/*.test.ts`（与 `desktop/ui/package.json` 的 `npm test` 一致）以及所有协议/隔离门禁脚本；执行 `tsc --noEmit` 与 Vite 构建（`npm run build`）前需先在 `desktop/ui/` 安装前端依赖（仓库尚未提交 `desktop/ui/package-lock.json`，首次请用 `npm install`，后续提交 lockfile 后改用 `npm ci`；当前前端测试基于 `node:test`，待接入 Vitest 用例后再运行 Vitest）。

```bash
node --version
node desktop/scripts/gen-types.mjs --check
bash desktop/scripts/check-root-workspace.sh
bash desktop/scripts/check-gates.sh
node --test desktop/ui/tests/*.test.ts
(cd desktop/ui && npm install && npm run build)
cargo test --manifest-path desktop/Cargo.toml --offline
```

无窗口 `--smoke` 在 `tauri::Builder` 之前运行；不带 `--host-bin` 时仅校验内嵌 `print_schema.json` 快照，传入 `--host-bin <kiana-host 路径>` 时同时调用实时 `kiana-host --print-schema` 校验。窗口模式（`--features tauri-runtime`）默认通过 `LiveHostBackend` 启动受监管的 `kiana-host` sidecar（按 `--host-bin`、`KIANA_DESKTOP_HOST_BIN`、应用同目录/资源目录 `binaries/kiana-host-<target-triple>`、`PATH` 顺序解析），支持可选 `--session <路径>`、`--workspace <路径>`、`--locale <语言>`，并向 WebView 推送 `host://event` 快照与增量事件。`desktop/src-tauri/tauri.conf.json` 已声明 `bundle.externalBin: ["binaries/kiana-host"]`，打包前先运行 `bash desktop/scripts/stage-host-sidecar.sh [debug|release]` 按当前目标三元组准备 sidecar 二进制。`[未核实]` 完整 GUI bundle 构建与打包验证需在具备目标平台 WebView（Linux `libwebkit2gtk-4.1-dev` / macOS Xcode / Windows WebView2）与打包工具链的环境中执行，并在安装后的产物上再次运行 `--smoke`。

```bash
bash desktop/scripts/stage-host-sidecar.sh release
cargo run --manifest-path desktop/Cargo.toml --offline -p kiana-desktop-shell -- --smoke --host-bin target/release/kiana-host
(cd desktop && cargo tauri build --features tauri-runtime)
```

## R8 / R9 发布验收

1. [未核实] macOS 真机用 Developer ID 签署应用和内嵌 sidecar，提交 notarization，附加票据并验证。保留目标架构、产物 SHA-256、签名身份、签名校验结果及公证回执。用被篡改产物验证安装拒绝。
2. [未核实] Windows 为应用、sidecar 和安装包执行 Authenticode 签名及时间戳验证，核验签名链并测试坏签名拒装。各平台安装后启动并运行 `--smoke`。
3. [未核实] 从受控更新源取得候选包与发布元数据。分别核验 SHA-256 与受信签名。用错误摘要和错误签名各测一次，确认拒绝安装且现有版本可启动。
4. [未核实] 完整校验后才在目标位置原子替换，保留已验证的上一版本。注入替换中断、启动或健康检查失败，检查旧版本恢复与重启；保存版本、摘要、验证及回滚记录。见 [路线图 §8](../../plans/ROADMAP.md#8-需要用户决策的点来自主计划-72)。
5. [未核实] 用 `tauri-driver` / `WebKitWebDriver` 验证审批到执行到回执、提交与验收、断线恢复。
6. [未核实] nightly 参考机每项运行 20 次取 p95。冷启动 ≤1.5 s，缓存启动 ≤500 ms，200 Work 首帧 ≤300 ms，合并帧 ≤16 ms，输入回显 ≤50 ms，Lens 展开 ≤100 ms，ReturnView ≤1 s，恢复 ≤5 s，空闲 CPU ≤5%，内存 ≤300 MB。较基线回退超过 10% 阻止发布。见 WP22 的性能验收和 [WP23 v2](../../plans/plan/v2/WP23-desktop-v1.v2.md) 的 AC31 性能预算。
