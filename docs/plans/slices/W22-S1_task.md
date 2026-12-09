# Slice `W22-S1`: `kiana-sandbox` Stage 1 全量闭环（受管域名 Loopback Proxy、`classify_denial` 违规归因卡、`sandbox.toml` 继承预设与降级提醒 · `PM-01/02/09/10/11`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-sandbox/**` 与结果报告 `docs/plans/slices/W22-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；生产源码禁止新增任何裸 `eprintln!`/`println!`；**必须继续通过 `x86_64-pc-windows-msvc` 交叉编译检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-sandbox.md`、`docs/adr/ADR-W09.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §8.3 & §15.4 `kiana-sandbox` 行。

## 2. 核心整改清单（`PM-01/02/09/10/11` 全清，冲击 `SEC-01/03` 实测门禁！）
1. **`PM-01` [Must-Have] 受管域名白名单 Loopback HTTP/HTTPS/SOCKS Proxy（彻底解决「全断网 vs 全放开」二元死局！）**：
   - 在 `crates/kiana-sandbox/src/` 实现真实可用的受管本地回环 Proxy（支持 `HTTP` 明文转发与 `HTTPS CONNECT` **零 MITM TLS 透传**，在代理层按允许域名白名单校验 `Host`/目标域，沙箱内子进程禁止直连公网与直发 DNS，彻底阻断 DNS 隧道外泄与 SSRF/内网段/IMDS 169.254.169.254！）；
   - 内置开箱即用包仓域名预设（`crates.io`/`static.crates.io`/`index.crates.io`、`registry.npmjs.org`、`pypi.org`/`files.pythonhosted.org`、`github.com`/`api.github.com`/`objects.githubusercontent.com`）并支持企业上游代理（`HTTP_PROXY`/`HTTPS_PROXY`）级联与 `sandbox.excluded` 显式例外清单；
   - `ProxyOnly` 模式下由 `SandboxManager` 自动注入代理环境变量（`HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY`）与生命周期清理（Drop 自动关闭回环监听）。
2. **`PM-02` [Must-Have] 沙箱拦截归因引擎 `classify_denial` + 一键提权重试诊断卡**：
   - 基于命令退出码、`stderr`、`EACCES`/`EPERM`/`EROFS`/代理拒绝日志与当前 `SandboxPolicy`，精准识别并结构化归因拦截类别（`ReadDenied` / `WriteDenied` / `NetworkDomainDenied` / `NetworkDisabled` / `SyscallDenied` / `SymlinkEscape`），输出人类可读诊断卡与结构化单次提权重试建议（`suggested_retry`：精确所需最小目录或域名，严禁建议关闭整个沙箱！）。
3. **`PM-09` & `PM-10` [Should-Have] 跨平台与 Git Worktree 打磨 + `sandbox.toml` 继承预设**：
   - 支持声明式 `sandbox.toml` 配置预设与 `extends` 继承（内置 `strict` / `dev-packages` / `offline` 等预设）；
   - 保护 `.git` 安全的同时放行正常本地 Git / Worktree 工作流（如 `.git/index.lock`、`.git/worktrees` 必要最小读写，同时继续保护 `.git/hooks` 与 `.git/config` 防投毒！）；
   - 原生 Windows 降级/无 OS 沙箱模式保留路径护栏与 `denyRead` 策略校验；修复 WSL2 长脚本误杀问题；在 `SandboxManager::summary()` 中清晰暴露 Landlock 降级持久提醒字段。
4. **`PM-11` [Nice-to-Have] 代理级受控凭据头注入（“凭证不进沙箱”底座）**：
   - 为受管 Loopback Proxy 提供可选域绑定请求头注入接口（仅当目标域严格精确匹配预设绑定域名且经过 TLS/安全边界校验时在代理侧注入授权头，子进程环境零密钥暴露），配完整单测验证跨域名绝不泄露凭据！

## 3. 验收命令（全部必须退出 0；若沙箱禁回环 TCP，请列出受限用例由主控在宿主机全量复跑）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-sandbox -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-sandbox --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-sandbox --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-sandbox --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
