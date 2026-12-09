# Slice `W21-S4`: `kiana-ui-kit` PRD Stage 0 Quick-Win 清零（`GAP-04/05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-ui-kit/**` 与结果报告 `docs/plans/slices/W21-S4_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-ui-kit.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.1 & §15.4 `kiana-ui-kit` 行。

## 2. 核心整改清单（`GAP-04/05/06/07`）
1. **`GAP-04` [Quick-Win] 消除未绑定快捷键的残缺文案（`"•  to copy"`）并统一提示条**：
   - 当某动作未绑定任何快捷键时跳过或清晰省略其提示片段，杜绝输出 `"•  to copy"` 孤立残影，统一快捷键提示条分隔符与视觉层级。
2. **`GAP-05` [Quick-Win] 新版词级 Diff 补齐 CJK 分词规则（终结中文整句反显！）**：
   - 升级词级 Diff 分词器使连续中文/日文/韩文按自然单字/短词切分而非把整句中文当成单一超长词全行反显；合理处理 Tab 显示宽与语法高亮边界，补齐中英混合 Diff 回归测试。
3. **`GAP-06` [Quick-Win] 倒计时边界防御与分秒格式化**：
   - 杜绝显示 `0s` / `-1s` / `-0s`（安全钳制下限并支持 `1m 05s` 分秒格式化及交互暂停态渲染）。
4. **`GAP-07` [Quick-Win] `VisualLinePreview` / `DynamicBorder` / Logo 细节修复**：
   - 移除 JS `slice(-0)` 残余逻辑，窄屏保留关键操作键不被吞掉；`DynamicBorder` 极窄宽度不溢出；Logo 严格尊重 `NO_COLOR`。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-ui-kit -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-ui-kit --all-targets -- -D warnings
unset NO_COLOR && export TERM=xterm-256color COLORTERM=truecolor RUST_MIN_STACK=16777216 && CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-ui-kit --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
