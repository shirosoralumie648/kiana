# Slice `W21-S12b`: `kiana-coding-agent` PRD Stage 0 CLI Quick-Win 与 CPO 红线归零（`PM-05/06/07` + 0 CPO 红线）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-coding-agent/**` 与结果报告 `docs/plans/slices/W21-S12b_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-coding-agent.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.2 & §15.4 `kiana-coding-agent` 行。

## 2. 核心整改清单（`PM-05/06/07` + 清零 `kiana-coding-agent` 全部 4 处 CPO 静态红线）
1. **`PM-05` [Quick-Win] 主流选项全面支持 `--flag=value` 语法并修复末尾缺值报错**：
   - 修复输入 `kiana --model=gpt-4o` 等 `--flag=value` 形式错报 `Unknown option` 的问题，使所有带值长选项同时支持 `--flag value` 与 `--flag=value`；末尾缺值时明确提示 `Option --<name> requires a value` 而非 `Unknown option`。
2. **`PM-06` [Quick-Win] 管道 `stdin` + `-p` `\n\n` 分隔与 `@image` 智能缩放**：
   - 修复管道标准输入与 `-p` 提示词零分隔符粘连的问题（使用 `\n\n` 清晰分隔）；允许 `@image` 遵循合理的智能缩放设置而非强制关闭。
3. **`PM-07` [Quick-Win] 统一 CLI 语种、补全 `config --help` 全 8 子命令并修复 `doctor` Summary 错位**：
   - 统一 CLI 帮助与提示语种；在 `kiana config --help` 完整展示全部 8 个配置子命令；修复 `doctor` 报告 Summary 错位及环境变量鉴权误报。
4. **清零 `crates/kiana-coding-agent/src/**` 全部 4 处 CPO 静态红线命中**：
   - 清除 `cli/args/help.rs:21` 中的内部里程碑代号 `WP21`；
   - 治理 `app/ephemeral_rpc.rs:146` 与 `app/session_runtime.rs:296,303` 中的裸 `eprintln!`（改为结构化诊断/tracing 或受控 CLI stderr 通道）；
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-coding-agent/` 违规数为 **0**！

## 3. 验收命令（全部必须退出 0；若沙箱禁回环 TCP，请标明受限用例由主控宿主机复跑）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-coding-agent -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-coding-agent --all-targets -- -D warnings
unset NO_COLOR && export TERM=xterm-256color COLORTERM=truecolor RUST_MIN_STACK=16777216 && CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-coding-agent --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
