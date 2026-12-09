# REL-S1 验收记录

## 交付

- `gate-contract` 增加桌面隔离与 i18n 目录检查。`verify` 对 37 个工作区 crate 的库和二进制运行 Clippy，并为 TUI 快照设置 `COLORTERM=truecolor`。G0 认证命令同步记录新参数和环境变量，保留原有证据、Windows 与 macOS Seatbelt 检查。
- `desktop-and-sdks` 在 Ubuntu 上使用 Node 22、Python 3.10 和 Rust stable，检查桌面 UI、Tauri shell 和两个 SDK。`supply-chain-audit` 独立运行 cargo-deny、cargo-audit，并在桌面目录含 npm 锁文件时运行 `npm audit --audit-level=high`。两个新增作业均沿用 `push` 和 `pull_request` 触发器。
- 根 `deny.toml` 使用显式 SPDX 白名单，覆盖开发依赖与 `Cargo.lock` 中实际需要的许可证。GPL、AGPL 和 SSPL 均在白名单之外。RustSec 漏洞和撤回版本会使检查失败，当前无公告豁免。重复版本保留告警。[cargo-deny 许可证配置](https://embarkstudios.github.io/cargo-deny/checks/licenses/cfg.html) · [cargo-deny 公告配置](https://embarkstudios.github.io/cargo-deny/checks/advisories/cfg.html)

## 本机验收

| 检查 | 退出码 | 实际输出或结果 |
| --- | --- | --- |
| 任务 §3 的 YAML 验收（Python 3.10 + PyYAML） | 0 | `OK: gate-check.yml validated with 6 jobs.` |
| 任务 §3 的 TOML 验收（本机已有的 Python 3.14） | 0 | `OK: deny.toml valid TOML.` |
| `python3 scripts/check_desktop_isolation.py` | 0 | `OK: desktop remains isolated` |
| `python3 scripts/check_i18n_catalog.py` | 0 | `OK: i18n catalogs agree` |
| Linux/macOS 作业的 Bash 语法检查 | 0 | `OK: 26 Bash step bodies passed syntax checking.` |
| npm 审计锁文件条件 | 0 | 用测试替身验证有锁文件时调用 `npm audit --audit-level=high`，无锁文件时输出跳过提示。 |
| Python SDK | 0 | `Ran 7 tests`，`OK`。 |
| 桌面 UI 的 Node 单元测试（本机已安装的依赖） | 0 | 8 个测试文件通过。 |
| TypeScript SDK（本机 Node 26.12.1） | 1 | `tests/sdk.test.ts` 失败。诊断运行有 1 项通过、6 项失败，其中测试子进程在等待输入时以 13 退出。CI 的 Node 22 环境待验证。 |

本机 PATH 未安装 `actionlint`、`cargo-deny` 和 `cargo-audit`，因此没有对应实测输出。完整 GitHub Actions、全工作区 Clippy、Tauri 检查、桌面生产构建和联网审计待 CI 验证。

验收期间，工作区出现了其他工作生成的 `desktop/ui/package-lock.json`，本次核查时仍未跟踪。桌面 UI 的 `npm ci` 要求 CI 检出 `package-lock.json` 或 `npm-shrinkwrap.json`。缺少锁文件的检出会使 UI 安装失败，npm 审计步骤会记录跳过。[npm ci 文档](https://docs.npmjs.com/cli/v10/commands/npm-ci/)

本切片仅写入 `.github/workflows/gate-check.yml`、`deny.toml` 和本记录。所有 Git 命令均为只读。
