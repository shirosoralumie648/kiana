# Slice `U1-S1`: `kiana-host --protocol http` 本地回环 Daemon（IDE/FS/Git/PTY/透明事件）与 Tauri CSP 握手

## 1. 严格边界与禁令
- **唯一可修改路径**：
  - `crates/kiana-host/**`
  - `crates/kiana-rpc-print/src/daemon/**`
  - `crates/kiana-desktop-core/**`
  - `desktop/src-tauri/**`
  - `docs/plans/slices/U1-S1_result.md`
- **绝对禁止修改**：根 `Cargo.toml` / `Cargo.lock`、`desktop/ui/**` 或其他无关 crate；禁止任何 `git` 写操作；必须保持 `scripts/check_desktop_isolation.py` 退出 0、生产路径 0 `serde_json::to_string`（统一 `kiana-json`）、严守 `check_architecture.py --check-ratchet`（新文件 ≤ 600 行、单函数 ≤ 120 行）。
- **权威依据**：
  - `docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md` §6、§12
  - `protocol/ide-local-v1.schema.json`（`U0-S1` 产物）

## 2. 核心交付清单
1. **`kiana-host` 新增 `--protocol http` 模式（完整保留 `--protocol wp21` 与 `--protocol acp`）**：
   - 支持 `kiana-host --protocol http --listen 127.0.0.1:0 --token-env KIANA_HOST_TOKEN --print-ready-json [--cwd <path>] [--log <path>]`；
   - 严禁绑定非回环地址（拒绝 `0.0.0.0` / `::`）；绑定成功后向 stdout 首行输出精确 JSONL 握手帧（`ok`, `protocol: "kiana-local-http-v1"`, `base_url`, `ws_url`, `pid`, `protocol_schema: 3`, `capabilities`）；
   - 复用 `kiana-rpc-print::daemon` 的 `/healthz`、`/pair`、`/rpc`、`/events/ticket`、`/events/latest`、`WS/SSE /events` 并校验回环 `Origin` 与 Bearer Token。
2. **在 Local Daemon 新增 U1 所需 IDE 基础端点（全部强制 Space 根路径边界校验，越界返 `403 E_PATH_OUTSIDE_WORKSPACE`）**：
   - `GET /api/v1/spaces`、`POST /api/v1/spaces/open`（支持打开本地目录、探测 Git 分支/Worktree 与 Workspace Trust 状态）
   - `GET /api/v1/spaces/:id/tree`（目录树 + Git 状态 + Agent 足迹占位）
   - `GET /api/v1/spaces/:id/file`（返回内容 + 强哈希 `etag` + `language_id` + 截断保护）与 `PUT /api/v1/spaces/:id/file`（带 `expected_etag` 原子写入，不匹配返回 `409 E_ETAG_CONFLICT` + `disk_content`/`disk_etag`）
   - `POST /api/v1/spaces/:id/file-ops`（`mkdir`/`create`/`rename`/`delete` 安全边界操作）
   - `GET /api/v1/spaces/:id/git/status` 与 `GET /api/v1/spaces/:id/git/diff`（输出逻辑/树分组 diff 与 hunks）
   - `POST /api/v1/spaces/:id/terminals` + `WS /api/v1/spaces/:id/terminals/:tid`（交互式 PTY 会话 + resize + 退出清理，继承安全环境白名单不泄密钥）
   - 在 `/events` 投影基础 `cockpit.exec_cell` 与 `cockpit.decision` 事件结构，支持带 `anchors` 的 `steer` RPC 参数。
3. **升级 `desktop/src-tauri` 侧车监管与安全 CSP**：
   - Sidecar 拉起 `kiana-host --protocol http --listen 127.0.0.1:0 --token-env KIANA_HOST_TOKEN --print-ready-json`（32 字节随机 hex Token 仅注子进程环境，不写日志）；
   - 暴露受控 Tauri command `get_daemon_endpoint()` 与原生目录选择对话框命令；
   - 按规格 §12.1 更新 `desktop/src-tauri/tauri.conf.json` CSP，仅放行本地回环 `http://127.0.0.1:* ws://127.0.0.1:*` 及 Monaco 所需样式/Worker，不放开公网 `connect-src` 或 `script-src`。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-host -p kiana-rpc-print -p kiana-desktop-core -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-host -p kiana-rpc-print -p kiana-desktop-core --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-host -p kiana-rpc-print -p kiana-desktop-core --test-threads 4
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check --manifest-path desktop/src-tauri/Cargo.toml
python3 scripts/check_desktop_isolation.py
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
将完整实现、端到端 HTTP/WS 实测与验收输出写入 `docs/plans/slices/U1-S1_result.md`。
