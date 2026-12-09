# Slice `W21-S7`: `kiana-extensions` PRD Stage 0 Quick-Win 清零（`GAP-05/06/07` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-extensions/**` 与结果报告 `docs/plans/slices/W21-S7_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-extensions.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.3 & §15.4 `kiana-extensions` 行。

## 2. 核心整改清单（`GAP-05/06/07` + 清零 `kiana-extensions` 全部 5 处 CPO 静态红线）
1. **`GAP-05` [Quick-Win] 清除加载失败泄露 `CARGO_MANIFEST_DIR` 路径并保留真实错误原因**：
   - 彻底消除加载失败把编译机 `CARGO_MANIFEST_DIR` 路径暴露给用户的泄露问题，保留并清晰呈现真实的读文件/模块解析/语法失败根因。
2. **`GAP-06` [Quick-Win] 统一注册校验防 `panic!` 并透出 `package.json`/`.tsx`/`.mjs` 发现告警**：
   - 对扩展注册回调参数做统一前验（错误类型返回结构化错误而非触发 Rust `panic!`）；扩展发现阶段不再静默吞掉损坏 `package.json` 或不支持 `.tsx`/`.mjs` 入口的告警。
3. **`GAP-07` [Quick-Win] 确定性扩展排序与同名命令冲突明确诊断**：
   - 对目录 `readdir` 结果按字典序排序消除平台不确定性；发生同名斜杠命令冲突时给出清晰归属来源与冲突告警（不再毫无察觉地靠无序 `:1/:2` 静默改名）。
4. **清零 `crates/kiana-extensions/src/**` 全部 5 处 CPO 静态红线命中**（`loader/host_registration.rs` & `loader/project_trust.rs` 中的 `Cannot read properties of`）：
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-extensions/` 违规数为 **0**！

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-extensions -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-extensions --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-extensions --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
