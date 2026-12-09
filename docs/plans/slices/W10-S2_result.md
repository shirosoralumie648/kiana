# W10-S2 结果报告

双层配置同步引擎和严格 Clippy 整理已完成。五条指定命令全部执行，四条退出 0。指定测试运行 145 项，144 项通过，包含全部 11 项新增集成测试和 5 项 Wave 2 集成测试。唯一失败是既有 HTTP 超时测试，当前运行环境禁止创建回环 TCP 套接字，导致指定 Nextest 命令退出 100。

## 实现

从 `kiana-config` crate 根按字母序公开 `config_sync_engine`，保留工作树中原有的 `cloud_sync` 导出。引擎入口文件共 372 行，最长函数 33 行。私有分层模块共 226 行，最长函数 30 行。行数由仓库架构检查器的 Rust 源码扫描规则统计，集成测试集中在 `tests/config_sync_engine.rs`。

- `account-settings.json` 存放带修订号的账户便携快照。沿用 Wave 2 字段分类，补入 `telemetryPrivacyTier` 和按服务器 ID 保存布尔偏好的 `mcpToggles`。默认模型、主题、思考档位及其他白名单字段通过字段形状和值校验后才进入账户层。MCP 项目审批、服务器定义、凭据、绝对本机路径、代理、工具链、远控权限上限和未知设置保留在 `device-settings.json`。合成时本机值优先，`ui` 和 `markdown` 的独立子字段分别应用优先级。 [Wave 2 分类](../../../crates/kiana-config/src/cloud_sync.rs) · [分层与隐私守卫](../../../crates/kiana-config/src/config_sync_engine/layers.rs)
- 便携设置的构造和入站解析复用字段白名单和值校验。校验拒绝 `trust.json`、信任字段、可识别凭据、绝对路径及可疑深层字段，覆盖 Windows 盘符、UNC、POSIX 和 `file:` URL。路径守卫也会将包含 URL 路径标记的自由文本保留在本机。`trust.json` 独立由本机信任存储持有，设置引擎排除该文件，集成测试验证其字节保持一致并拒绝指向该文件的设置文件符号链接。 [分层与隐私守卫](../../../crates/kiana-config/src/config_sync_engine/layers.rs) · [集成测试](../../../crates/kiana-config/tests/config_sync_engine.rs)
- CAS 比较候选的 `base_revision` 和当前修订，接受同一基线上的更大修订号。同一信封重放返回无变化。发生冲突时返回排序后的差异字段和当前快照，成功提交时保留前一快照供回滚。回滚使用快照的载荷对当前修订发起新提交，修订继续递增。可信来源的首次拉取可从已提交的账户快照初始化。已有账户快照的拉取继续检查 CAS 基线。 [CAS 与冲突结果](../../../crates/kiana-config/src/config_sync_engine.rs#L84)
- 同步计划要求显式 `AccountSync` 授权和可信对端。离线模式跳过出站载荷和拉取回调，同时允许本地持久化。临时模式只能拉取，结果在内存中返回，账户和设备设置均跳过目录创建、文件锁及写入。同步连接和身份核验由调用方提供。普通账户提交在文件锁内完成读、比较和发布，两层均复用同目录临时文件、同步和原子重命名，采用私有文件权限。 [计划与文件操作](../../../crates/kiana-config/src/config_sync_engine.rs#L182) · [原子写入实现](../../../crates/kiana-config/src/atomic_file.rs)
- JSON 文本全部使用 `kiana_json::js_object::stringify` 输出。信封中的三个 `u64` 在 JavaScript 安全整数范围内使用 JSON 数字，更大的值使用规范十进制字符串，覆盖 `u64::MAX`。账户设置的浮点偏好规范化覆盖整值浮点和负零，避免同一信封写盘后重放被误判为冲突。 [信封编码](../../../crates/kiana-config/src/config_sync_engine.rs#L28) · [数值规范化](../../../crates/kiana-config/src/config_sync_engine/layers.rs#L160)

## 严格 Clippy

基线命令退出 101，报告 9 处告警。调整 `lib.rs` 中一处 Markdown 列表换行，解决 4 处 `doc_lazy_continuation`。将 `async_trait` 为 `KeyringBackend` 自动添加的 4 处重复 `must_use` 限定在该 trait 内豁免，保留现有签名和宏展开行为。模型解析的一处冗余 `and_then` 改用等价的 `Option::and`。 [crate 根](../../../crates/kiana-config/src/lib.rs#L63) · [钥匙串接口](../../../crates/kiana-config/src/auth/keyring/backend.rs#L47) · [模型解析](../../../crates/kiana-config/src/models/resolver.rs#L4146)

本切片的代码改动位于 `crates/kiana-config`。验收前后核对根目录的 `Cargo.toml`、`Cargo.lock` 和该 crate 的 `Cargo.toml`，SHA-256 一致。外部依赖新增为 0，Git 写操作为 0，新引擎及测试中任务列出的四种 `serde_json` 文本序列化调用为 0。

## 指定验收和实际输出

以下各条命令使用任务指定的环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 指定命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-config -- --check` | 0 | 无输出 |
| `cargo check -p kiana-config --all-targets` | 0 | `Finished dev`，21.16 秒 |
| `cargo clippy -p kiana-config --lib --bins --no-deps -- -D warnings` | 0 | `Finished dev`，14.96 秒，编译及 Clippy 均无告警 |
| `cargo nextest run -p kiana-config --test config_sync_engine --test cloud_sync_config --lib --test-threads 4` | 100 | 145 项运行，144 项通过，1 项失败，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | `Architecture checks: PASS (2/2)` |

全目标编译和严格 Clippy 的完整输出分别如下。

```text
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 21.16s
```

```text
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 14.96s
```

指定 Nextest 的实际输出节选包含运行 ID、唯一失败的错误和汇总。失败位置是 `models/runtime.rs:3660:14`，测试在执行 HTTP 响应断言前就因创建回环套接字失败而终止。 [既有测试](../../../crates/kiana-config/src/models/runtime.rs#L3638)

```text
 Nextest run ID c5a14f09-079b-4f6d-98e2-e8002b8cacef with nextest profile: default
    Starting 145 tests across 3 binaries
    bind loopback: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
     Summary [   5.504s] 145 tests run: 144 passed, 1 failed, 0 skipped
        FAIL [   0.353s] ( 63/145) kiana-config models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding
error: test run failed
```

架构检查的完整输出如下。

```text
[PASS] ratchet (scanned_files=1819, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1819)
Architecture checks: PASS (2/2)
```

## 补充验证

开发过程中，首次全目标编译、严格 Clippy 和 Nextest 构建因信封原始 JSON 字段缺少 `serde` 借用标记退出 101。补齐该标记后重新执行全部指定命令，以上表格记录重跑结果。

单独复跑既有 HTTP 超时用例仍退出 100，报同一个 `PermissionDenied`。独立 Python 探针在创建 `AF_INET` TCP 套接字时同样返回 `PermissionError: [Errno 1] Operation not permitted`。保留既有测试后，补充执行以下过滤命令验证其余用例。

```bash
cargo nextest run -p kiana-config --lib --test-threads 4 -E 'test(=models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding)'
cargo nextest run -p kiana-config --test config_sync_engine --test cloud_sync_config --lib --test-threads 4 -E 'not test(=models::runtime::tests::runtime_injects_configured_http_read_timeout_with_fetch_decoding)'
```

```text
     Summary [   0.348s] 1 test run: 0 passed, 1 failed, 128 skipped
     Summary [   5.385s] 144 tests run: 144 passed, 1 skipped
```

过滤后命令退出 0。另执行 `cargo nextest run -p kiana-config --test model_resolver --test auth_keyring --test auth_storage_keyring --test-threads 4`，退出 0，包含现有模型解析黄金语料。

```text
     Summary [   0.434s] 46 tests run: 46 passed, 0 skipped
```

`git diff --check` 通过。
