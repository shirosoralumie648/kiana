# Slice `REL-S2-doctor`: `kiana doctor --bundle` 脱敏诊断包与稳定错误码排障映射

## 上位依据
- [docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md) §5、§6
- 注：`REL-S2` 的仓库开源/协作文件部分（`CHANGELOG.md`、`CONTRIBUTING.md`、`CODEOWNERS`、Issue/PR 模板、`SECURITY.md`）已由 `REL-S2-repo` 完成，本切片聚焦 Rust 诊断包与脱敏模块。

## 精确可写路径（严格边界）
- `crates/kiana-desktop-core/src/redact.rs`（新增统一脱敏核心，及 `crates/kiana-desktop-core/src/lib.rs` 导出）
- `crates/kiana-coding-agent/src/doctor.rs` 与 `crates/kiana-coding-agent/src/doctor/**`（新增子模块拆分，保持单文件 ≤ 600 生产行、不膨胀既有 `doctor.rs` ratchet！）
- `crates/kiana-coding-agent/src/cli/**`（仅新增 `doctor --bundle <path>` 参数接线）
- `docs/guide/troubleshooting.md`（补齐稳定错误码章节）
- `docs/plans/slices/REL-S2-doctor_result.md`

**严禁修改**：根 `Cargo.toml`/`Cargo.lock`、`.config/arch-ratchet.json`、`CHANGELOG.md`、`SECURITY.md`；严禁执行 git 写命令。

## 核心交付要求
1. **统一脱敏引擎（`crates/kiana-desktop-core/src/redact.rs`）**：
   - 脱敏覆盖所有常见凭证与敏感信息：API Key（`sk-*`、`sk-ant-*`、`AIza*`、`ghp_*`/`github_pat_*`、`Bearer <token>`）、`ksh:` 句柄/密钥、HTTP/SOCKS 代理 URL 中的 `user:pass@`、`KIANA_HOST_TOKEN` / `KIANA_MCP_*`、以及用户隐私绝对路径（将 `/home/<user>` / `/Users/<user>` / `C:\Users\<user>` 归一化为 `~`）；
   - 同时提供脱敏摘要统计（共替换了多少类多少处敏感内容）供导出前预览确认。
2. **`kiana doctor --bundle <path>` 脱敏诊断包**：
   - 在 `crates/kiana-coding-agent/src/doctor/` 下新建拆分小模块（`bundle.rs`、`error_codes.rs` 等，严禁把既有 `doctor.rs` 推超 ratchet 线！）；
   - 生成结构化自包含诊断归档（使用现有依赖支持的 zip/tar.gz 或标准归档格式，**不改根 `Cargo.toml`**，优先检查工作区已有压缩 crate 如 `flate2`/`zip`；若仅有标准库+现有依赖请选用已引入的稳定格式并在 CLI help 与报告中明确注明）；
   - 诊断包包含：`manifest.json`（含 Kiana 版本、OS/arch、终端特征、配置摘要、模型/Provider 脱敏状态、LSP/Sidecar 健康状态）、`doctor_checks.json`（附稳定错误码如 `E_MODEL_AUTH_MISSING`、`E_PATH_OUTSIDE_WORKSPACE`、`E_ETAG_CONFLICT`、`E_SECRET_DETECTED`、`E_DAEMON_HANDSHAKE_FAILED`、`E_LSP_NOT_FOUND`）、近期脱敏日志尾段与 `redaction_report.json`；
   - 支持 `--bundle-preview` 先打印脱敏清单预览再写入目标路径。
3. **稳定错误码排障文档（`docs/guide/troubleshooting.md`）**：
   - 为所有 `doctor` 与 IDE Local Daemon 稳定错误码建立精确排障条目（现象 → 根因 → 验证命令 → 修复步骤），并保证 `check_architecture.py --check-docs` 通过。

## 验收命令与证据输出
1. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo clippy -p kiana-desktop-core -p kiana-coding-agent --all-targets -- -D warnings` 退出 0；
2. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo nextest run -p kiana-desktop-core -p kiana-coding-agent` 全绿，包含**反泄漏红队单测**（注入假 OpenAI/Anthropic/GitHub/Bearer/代理账密/`ksh:`/个人主目录路径 → 生成真实 bundle → 解包扫描所有条目断言 0 处明文泄漏）；
3. 真实运行编译后的 `kiana doctor --bundle /tmp/kiana-doctor-verify.tar.gz`（或 `.zip`）验证退出码 0 且解包结构合法；
4. `python3 scripts/check_architecture.py && python3 scripts/check_cpo_redlines.py --check` 退出 0；
5. 完整验收证据写入 `docs/plans/slices/REL-S2-doctor_result.md`。
