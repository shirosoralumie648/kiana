# Slice `W20-S8`: `kiana-codemode` PRD Stage 0 报错/幻觉清零与模型兜底（`CM-04/05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-codemode/**` 与结果报告 `docs/plans/slices/W20-S8_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：阅读 `reports/crate-pm-audit/kiana-codemode.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §7.1 & §15.4 `kiana-codemode` 行。

## 2. 核心整改清单（`CM-04/05/06/07` 全清）
1. **`CM-04` [Quick-Win] 超时/中断预算/OOM/微任务报错标明“卡在哪 + 怎么改”**：
   - 在运行时记录最近/正在进行的工具调用名与序号；当脚本触发超时、内存 OOM 或未决微任务失败时，输出清晰三段式诊断（具体卡在哪次工具调用、已执行步数、下一步拆分脚本或缩小批量的建议）。
2. **`CM-05` [Quick-Win] 清除 L1 prelude 虚构 `searchTools` 与 Node.js 考古文案**：
   - 排查并删除 prelude/提示文案中引用不存在 `searchTools` 的引导（避免模型二次幻觉），清理 Rust 错误中泄露的 Node.js 考古措辞。
3. **`CM-06` [Quick-Win] 兜底模型高频低级失误**：
   - 预处理自动剥离模型习惯包裹在脚本外层的 Markdown 代码围栏（```` ```js ```` / ```` ```ts ```` / ```` ``` ````）；
   - 返回值序列化时对 `Set`/`Map` 做有损信息提示或安全转数组/对象（避免静默变 `{}`），对未 `await` 的顶层/返回值 `Promise`（若直接返回 pending/fulfilled promise）或未捕获 rejection 给出明确诊断而非静默丢失！
4. **`CM-07` [Quick-Win] 改进 Rust 集成配置 DX 与无参工具签名**：
   - 暴露清晰的顶层限额构建器/字段（无需翻找深层 `base()`）；
   - 完善内建全局 TypeScript 声明生成；修复无参工具的 TS 签名不再误导模型必须传入 `args`。

## 3. 测试与验收（全部必须通过）
- 补充全面单测覆盖超时/OOM 定位卡点调用、无 `searchTools` 幻觉、自动剥离 Markdown 代码围栏、`Set`/`Map` 与未捕获 rejection 诊断、无参工具 TS 签名。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-codemode -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-codemode --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-codemode --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S8_result.md`。
