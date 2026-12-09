# 参与贡献

外部贡献者可从 fork 提交 PR，仓库协作者可在仓库内开分支。先阅读与改动相关的用户指南和架构约定。疑似安全漏洞请通过私有入口报告。 [用户指南](docs/guide/README.md) · [架构](ARCHITECTURE.md) · [安全政策](SECURITY.md)

## 开发环境

- Rust 1.97+。使用仓库 `rust-toolchain.toml` 选定的 stable 工具链，安装 `rustfmt`、`clippy` 和 `cargo-nextest`。
- Node.js 22+。Desktop 前端构建至少需要 22.12，构建指南使用 Node 26 运行 TypeScript 测试。Tauri 原生构建的系统依赖也列在该指南中。 [Desktop 构建指南](docs/implementation/kiana-desktop/BUILD.md)
- Python 3.10+。用于仓库门禁脚本和 Python SDK。

## 分支与提交

- 从 PR 的目标分支派生短生命周期分支。一个 PR 对应一个改动目标或执行切片，提交保持原子、便于独立审阅和回滚。合并后清理分支。
- 以 `main` 为合并目标的变更走 PR。合并前须通过 `gate-check` 并获得至少一份独立审阅。PR 说明改动原因、行为变化、兼容性及验证结果，关联已有 issue 或切片。
- 提交主题沿用 `type(scope): summary`，例如 `fix(tui): restore focus after closing approval dialog`。常用类型包括 `feat`、`fix`、`docs`、`test`、`refactor` 和 `chore`。
- 用户可感知的改动补入 changelog 的 `[Unreleased]`。协议、配置或持久化格式变化要说明兼容性、迁移和回滚。 [变更日志](CHANGELOG.md) · [发布治理](docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md#2-源码管理分支保护与多仓协同版本策略)

## 工程约束

- 保持根工作区 37 个 crate 的依赖图无环。新增依赖边前核对分层及接口归属，新增依赖同步架构文档。
- 写入磁盘、发送给模型或进入协议流的 JSON 使用 `kiana-json` 的规范序列化，保持键序、数字和转义的字节稳定性。涉及既有数据的格式变动须有版本化迁移。
- 主程序的事件循环使用 `tokio::task::LocalSet`。保留 rquickjs 和会话状态的 `!Send` 边界，使用 `spawn_local` 调度本地任务，沿调用链显式传递 `CancellationToken`。
- `desktop/` 保持独立 Cargo 工作区，Tauri 依赖留在该工作区内。根工作区的清单、锁文件和依赖图须与 Tauri 隔离。
- 保持 `kiana-json`、`kiana-telemetry`、`kiana-ai`、`kiana-agent-core`、`kiana-session-core`、`kiana-protocol` 和 `kiana-sdk` 的 WASM 可移植边界，原生专用依赖用目标平台条件隔离。
- Desktop、TUI 的用户可见文案同步更新 `en` 和 `zh-CN`，保持词条键与插值占位符一致。

## 本地检查

从仓库根运行以下门禁。架构脚本默认执行规模约束、依赖 DAG、JSON 序列化、文档一致性与代码卫生五项检查。

```bash
python3 scripts/check_architecture.py
python3 scripts/check_cpo_redlines.py --check
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_desktop_isolation.py
python3 scripts/check_i18n_catalog.py
```

Rust 改动提交前运行格式、编译、Clippy 和 nextest 检查。开发时可用 `-p <crate>` 缩小检查范围。
全量测试前构建环境守护进程，并预留足够磁盘空间。自定义 Cargo 产物目录时，设置 `KIANA_ENV_DAEMON` 指向构建后的二进制绝对路径。

```bash
cargo fmt --all --check
cargo check --workspace --all-targets
cargo clippy --workspace --lib --bins --no-deps -- -D warnings
cargo build -p kiana-env
COLORTERM=truecolor cargo nextest run --workspace --profile ci
```

Desktop 改动还要运行前端测试和构建，以及独立 Rust 工作区测试。涉及 Tauri 权限或运行时的改动还应按 Desktop 构建指南验证目标平台。

```bash
# 先按 Desktop 构建指南安装前端依赖。有提交的锁文件时用 npm ci，否则用 npm install。
npm --prefix desktop/ui test
npm --prefix desktop/ui run build
cargo test --manifest-path desktop/Cargo.toml
```

在 PR 中列出实际执行的命令、结果及未完成项。发布候选还须以 `python3 scripts/check_cpo_redlines.py --strict` 校验全部 CPO 红线。
