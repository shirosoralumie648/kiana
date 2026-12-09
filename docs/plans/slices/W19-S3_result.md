# W19-S3 桌面更新验签与云同步状态

2026-12-03，Linux x86_64，Rust 1.99.1，Node.js 26.12.1。

**五组指定命令全部退出 `0`。** 更新包验签、只读本地同步状态和前端接线已交付。宿主信任布尔值、远端同步及真实离线队列数据仍有接入缺口。

## 实现与验证

| 项目 | 实现与证据 |
| --- | --- |
| 更新验签 | 主窗口命令 `verify_update_package` 使用 `kiana-desktop-core` 的 `Ed25519SignatureVerifier` 和 `UpdatePolicy::stage`，共同检查 Ed25519 签名、SHA-256、HTTPS 来源、目标、组件、版本以及停更标记。合法包返回 `verified` 和已验签的版本、目标、组件、密钥 ID。失败返回固定原因码。Rust 集成用例覆盖合法与伪造签名、空签名、来源和产物篡改、策略拒绝、密钥配置及主窗口权限。 |
| 同步状态 | 主窗口只读命令 `get_sync_status` 调用 W11-S3 的 `MeshStatusSnapshot::project`，提供本地账号和设备配置摘要、共享范围、离线标志及读取错误码。IPC 只包含字段数、修订号、时间和枚举状态等元数据。测试覆盖大整数精度、配置原样保留、解析错误以及设置值、凭据、设备标识和路径脱敏。 |
| 桌面前端 | 设置页显示同步健康度、账号和设备摘要、远端和离线队列可用性。工作台提示明确拒绝或无法确认的信任状态。类型化 IPC 客户端校验更新响应并将固定错误码映射为中英文文案。新增 5 项前端用例覆盖状态解析、信任提示、调用转发、验签结果和错误脱敏。 |

发布构建通过 `KIANA_DESKTOP_UPDATE_KEYS` 提供逗号分隔的 `密钥ID=公钥十六进制`，通过 `KIANA_DESKTOP_UPDATE_HTTPS_HOSTS` 提供逗号分隔的 HTTPS 主机名。应用绑定构建目标、包名与版本。配置缺失时命令返回 `not_configured`。候选产物通过 `artifact_hex` 传入，解码后上限为 128 MiB。本次覆盖范围为包验证 IPC，发布签名、包分发和安装仍由发布链路负责。

## 功能验收缺口

- **工作区信任判定**。直接对 `/data/cargo-target/debug/kiana-host` 进行本地握手，使用新建工作区、独立用户配置目录和 `KIANA_OFFLINE=1`，宿主退出码为 `0`，原始握手结果包含 `workspace_trusted: false`。共享 `HostLink` 将握手解码为 `HelloResponse`，该类型没有对应字段。桌面壳因此提供 `workspace_trusted: null`，界面提示无法确认信任。要在桌面端区分宿主的明确允许与拒绝，共享握手契约仍需保留该字段。该共享代码位于任务冻结的 `crates/**`。
- **远端和离线队列**。当前可用输入是用户目录里的账号和设备配置。桌面宿主协议未暴露已认证的远端状态、设备配对及临时会话遥测源或离线队列计数。`remote` 返回 `null`，`offlineQueue` 返回 `unavailable` 且计数为 `null`。前端显示不可用，实时远端状态、实际队列长度和远端错误仍待上游接口接入。
- **原生 Tauri 构建**。补充执行 `cargo check --manifest-path desktop/src-tauri/Cargo.toml --features tauri-runtime` 退出 `101`。本机缺少 `pkg-config`，构建在 `glib-sys` 查询 `glib-2.0 >= 2.70` 时停止。原生窗口与 WebView 的 IPC 联调尚未实测。

## 指定验收

`cargo locate-project` 确认桌面包使用 `desktop/Cargo.lock`。在原工作树执行 `cargo metadata --manifest-path desktop/src-tauri/Cargo.toml --locked --offline --format-version 1` 退出 `101`，Cargo 报告需要更新锁文件。Clippy 和测试使用 `/tmp/kiana-w19-s3-p8w_cbcj` 下的临时工作区，由该目录保存 Cargo 清单副本和更新后的锁文件，Rust 源码和测试通过符号链接读取当前工作树。Rust 构建使用离线 Cargo 缓存。真实宿主测试使用 `/tmp` 下独立的配置目录及离线模式。格式、隔离检查及前端命令在原工作树执行。

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt --manifest-path desktop/src-tauri/Cargo.toml -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy --manifest-path desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo test --manifest-path desktop/src-tauri/Cargo.toml
python3 scripts/check_desktop_isolation.py
cd desktop/ui && npm test && npm run build
```

| 指定命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt … -- --check` | 0 | 格式检查通过，命令无输出。 |
| `cargo clippy … --all-targets -- -D warnings` | 0 | 全目标严格 Clippy 通过，零警告。 |
| `cargo test …` | 0 | 21 项通过，0 项失败，0 项跳过。包括 4 项更新验签集成测试、2 项同步投影集成测试和真实 `kiana-host` IPC 生命周期测试。 |
| `python3 scripts/check_desktop_isolation.py` | 0 | `OK: desktop remains isolated` |
| `cd desktop/ui && npm test && npm run build` | 0 | `npm test` 和 `npm run build` 各退出 `0`。4 个测试文件通过，`tsc --noEmit` 和 Vite 8.3.5 生产构建通过。 |

仓库现有的 `npm test` 由 `node:test` 运行。补充执行 `node --test --test-isolation=none tests/*.test.ts` 退出 `0`，展开统计为 55 项通过、0 项失败、0 项跳过。补充执行 `python3 scripts/check_architecture.py --check-serde` 退出 `0`。

开发期间一次格式检查退出 `1`，输出为更新验签模块的排版差异，格式化后复查通过。首轮严格 Clippy 退出 `101`，触发 `chunks_exact_to_as_chunks`，解码改用 `as_chunks::<2>()` 后复查通过。

本切片的仓库写入限于 `desktop/src-tauri/**`、`desktop/ui/**` 和本报告。根与桌面工作区的 Cargo 清单、锁文件实施前后哈希一致。`desktop/src-tauri/Cargo.lock` 始终不存在。执行期间工作树中的 `crates/**` 另有并行变更。Git 命令均用于读取工作树状态或差异。
