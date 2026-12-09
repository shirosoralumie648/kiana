# Slice `W20-S11`: `kiana-ai` PRD Stage 0 止血与 Quick-Win 清零（`GAP-03/05/06/07/10` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-ai/**` 与结果报告 `docs/plans/slices/W20-S11_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**严禁破坏 7/7 WASM 严格可移植环**（`check_wasm_portability.py --strict-all` 必须 0 blockers）！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-ai.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.2 & §15.4 `kiana-ai` 行。

## 2. 核心整改清单（`GAP-03/05/06/07/10` + 清零全部 `kiana-ai` CPO 静态红线）
1. **`GAP-03` [Must-Have] 拆解 `HttpError`，彻底终结 `"fetch failed"` 排障失明**：
   - 将网络/DNS/TLS 证书/企业代理/本地端口连接拒绝/超时等底层错误拆分为结构化诊断分类与清晰三段式人话提示（原因 + 端点上下文 + 可复制下一步排查建议，如 `SSL_CERT_FILE` / `HTTP_PROXY` / 检查本地服务端口），严禁把所有错误压扁为裸 `"fetch failed"`；保留对敏感 URL 账密与 API Key 的严格脱敏。
2. **`GAP-05` [Quick-Win] 清扫 `kiana-ai` CLI 与 `auth.json` 移植残影**：
   - 清除帮助文档中的 `npx` 用法提示、禁止密钥明文回显、将 `auth.json` 异常从 V8/Node 风格报错改为清晰人话与行号/字段级提示。
3. **`GAP-06` [Quick-Win] 清除 `text_verbosity.rs` 等库内裸写 `stderr`**：
   - 移除 `crates/kiana-ai/src/**` 中非 CLI 入口的裸 `eprintln!`/`println!`（仅合法 `src/bin/**` 或带明确 `// cpo-allow:` 理由的 CLI 入口可保留 stdout/stderr 输出），改为结构化告警/返回值上报。
4. **`GAP-07` [Quick-Win] 环境变量与凭证路径兼容补齐**：
   - 兼容 `GOOGLE_API_KEY`（与 `GEMINI_API_KEY` 同等识别并按清晰优先级记录）与 Windows 下 GCP ADC 默认路径（`%APPDATA%\gcloud\application_default_credentials.json`），注意若引入新 `KIANA_*` 环境变量请先核查 `crates/kiana-config/src/settings/env_registry.rs`（避免未登记的 `KIANA_*` 字面量触发门禁失败，标准第三方变量如 `GOOGLE_API_KEY` 不受限）。
5. **`GAP-10` [Should-Have] 精准 CJK / 中文 Token 估算器底座**：
   - 修复中文/CJK 字符 Token 估算低估 5–7 倍问题（按 Unicode 码位区间区分 CJK/假名/韩文/Emoji/ASCII 单词/代码标点，中文/CJK 按 ~0.6–0.75 token/char 或保守上限估算，英文按 ~4 chars/token），确保中英混合与纯中文文本的 Token 估算误差显著收窄，并提供单测覆盖中英/代码/超长 CJK 场景。
6. **清零 `crates/kiana-ai/src/**` 全部 CPO 红线静态命中**：
   - 运行 `python3 scripts/check_cpo_redlines.py --check --strict --json` 检查所有 `crates/kiana-ai/src/` 命中项并逐一清零（如合法 CLI 入口 `cli.rs` 的交互式输出需明确标注或重构至合规 CLI 边界，所有 TS/Node/V8/npx 残影必须 0 命中！）。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-ai -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-ai --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-ai --test-threads 4
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
并在报告中汇报 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-ai/` 剩余违规数（目标 **0**）及任何因沙箱禁回环网络跳过的测试以便宿主机复跑。
