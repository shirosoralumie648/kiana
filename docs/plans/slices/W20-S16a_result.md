# W20-S16a 结果报告

## 实现与核查

以 `reports/crate-pm-audit/kiana-core.md` 和《KIANA_MASTER_PRD_v2》§15.4 的 `kiana-core` 条目为依据，核查了代理、离线模式、更新检查、发布说明及相关在途测试。

| 条目 | 实现与回归覆盖 |
| --- | --- |
| `PM-CORE-04` | 接受 `http://`、`https://`、`socks5://` 和 `socks5h://` 等代理地址。配置错误指出来源变量、具体原因和合法格式，并遮盖 URL 账密。管理请求使用与客户端一起取得的代理配置，在连接失败时给出脱敏代理地址和配置来源。HTTP 请求使用原生 `kiana/<version> (<os>; rust; <arch>)` 标识。测试覆盖 SOCKS 远端解析、非法地址、代理绕过、连接拒绝和原生 UA。 |
| `PM-CORE-05` | 依赖工具下载、工具发布信息查询以及启动和主动版本检查共用布尔解析规则。`1`、`true`、`yes`、`on` 开启离线模式，`0`、`false`、`no`、`off` 和空串关闭离线模式。解析忽略大小写和首尾空白。离线拦截提示给出取消设置或设为 `0` 的方法。 |
| `PM-CORE-06` | `/release-notes` 按 SemVer 从新到旧排序，旧本地文档与缓存 API 说明可共同展示，同版本优先使用本地说明。默认查询优先显示已安装版本的条目，缺少该条目时可展示缓存 API 说明。Markdown 输出按对应版本改写相对链接。旧 `/changelog` 支持 `v` 前缀和精确的预发布版本比较，并保留已有筛选顺序。回归覆盖 `0.10.0` 与 `0.9.0`、`rc.10` 与 `rc.2`、构建元数据及新 API 说明合并。 |

把版本检查、包版本比较和原生 UA 实现提取到私有子模块 `crates/kiana-core/src/changelog/version_check.rs`，原 `changelog` 公共导入路径继续可用。架构检查器测得 `changelog.rs` 的生产代码行数从 1,216 降至 747，低于原上限 1,208。新模块为 433 行，低于 600 行上限。

验收还发现了两处在途收口问题。工具归档和校验和查询现在共用同一客户端与代理配置。测试中违反 Clippy 禁用规则的字符串序列化调用改用 `kiana-json`，MCP 配置的测试则直接读取自定义 `Serialize` 生成的字节，以保留对精确输出的断言。

## 验收

所有验收命令均设置 `CARGO_TARGET_DIR=/data/cargo-target`、`CARGO_BUILD_JOBS=2`、`CARGO_INCREMENTAL=1` 和空的 `RUSTC_WRAPPER`。nextest 按切片要求使用 4 个测试线程。

| 命令 | 退出码 | 实测结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-core -- --check` | 0 | 通过。 |
| `cargo clippy -p kiana-core --all-targets -- -D warnings` | 0 | 全部目标通过。 |
| `cargo nextest run -p kiana-core --test-threads 4` | 100 | 运行 727 项，666 项通过，61 项失败，另有 1 项跳过。定向重跑 61 项，全部再次遇到沙盒的 `PermissionDenied`。这个环境拒绝创建回环测试套接字。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 全仓 2,241 个 Rust 源文件通过。单独对 `kiana-core` 的 67 个源文件调用同一检查器，ratchet 与 serde 各 0 项违规。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 全仓 101 项基线内命中，新增 0 项。`changelog.rs` 和 `http_dispatcher.rs` 各由基线的 1 项降至 0 项。 |
| `python3 scripts/check_cpo_redlines.py --check --strict --json` | 1 | 工作区 101 项命中均在其他 crate。按 `crates/kiana-core/` 前缀统计为 **0 项**，检查器无内部错误。 |

发布说明排序与合并、版本筛选、原生 UA、代理配置校验和工具离线提示的测试通过。需要监听回环套接字的 SOCKS5h 路由、代理连接错误归因和版本请求测试在本环境未能验证。

## 路径及下游核对

本次写入限于 `crates/kiana-core/` 源码和测试以及本报告。根 `Cargo.toml`、`Cargo.lock`、`crates/kiana-core/Cargo.toml` 与 `.config/arch-ratchet.json` 的 SHA-256 在验收前后一致。Git 仅用于只读核查。

`kiana-interactive` 的 `/release-notes all` 文本与 JSON 快照仍预期旧的升序。该 crate 的无效参数提示也仍是旧的参数列表。这些下游文件位于切片写入边界之外，本次未运行下游测试。
