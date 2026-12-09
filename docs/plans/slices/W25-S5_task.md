# Slice `W25-S5`: `kiana-sdk` Stage 3A 全量闭环 + 官方多语言薄封装 SDK（TypeScript `@kiana/sdk` & Python `kiana-sdk` · `SDK-PM-01/02/03/08/09/10`）

## 1. 严格边界与禁令
- **唯一可修改路径**：
  - `crates/kiana-sdk/**`
  - `sdks/typescript/**`（新建，零 npm 依赖、Node 22+ 原生 `node:child_process`/`node:readline`/`node --test` 直接可运行可测！）
  - `sdks/python/**`（新建，纯 Python 3 标准库 `subprocess`/`json`/`unittest` 直接可运行可测！）
  - `docs/plans/slices/W25-S5_result.md`
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 Rust crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**Rust 侧必须继续通过 7/7 WASM 严格可移植环与 Windows MSVC 交叉检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-sdk.md`、`docs/plans/slices/W24-S1_result.md`（注意 `ResultObject` 新增了 `error_code`/`error_category`/`exit_code`/`duration_ms` 等可选字段，确保 `kiana-sdk` 同步适配编译零告警！）与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.4 & §15.4 `kiana-sdk` 行。

## 2. 核心整改清单（`SDK-PM-01/02/03/08/09/10` 全清，实现 `kiana-sdk` 10/10 闭环 + 官方 TS/Py 双语言 SDK）
1. **`SDK-PM-01` [Must-Have] 细分 `SdkError` 归因并前置暴露启动崩溃**：
   - 将笼统的 `SdkError` 细分为清晰可编程匹配变体（区分二进制未找到/安装路径错、鉴权失败、权限拦截、预算/轮次超限、协议解析错、超时与进程异常退出，并映射 `CiExitCode` `0/2/3/4/5/130`）；
   - `connect()` 启动期即前验握手/早期崩溃并透出 `stderr` 诊断，不再延迟到首条 `prompt()` 才暴露崩溃。
2. **`SDK-PM-03` [Must-Have] 高频核心能力补齐**：
   - 支持注册自定义工具回调、多模态输入块（文本 + 图片/附件）、按轮泛型结构化输出解析 `prompt_structured<T>()` 与直接查询 `session_id()`；
   - 默认权限策略对齐安全只读基线（绝不默认滑向危险全放开）。
3. **`SDK-PM-08/09/10` [Should/Nice-to-Have] 启动前参数冲突校验、强类型事件/轮次聚合与 Mock/Replay 测试替身**：
   - 启动前校验明显参数冲突（如互相矛盾的权限或模式选项）给出清晰报错；
   - 补齐强类型审批/执行事件与单轮工具调用聚合摘要视图；
   - 提供开箱即用的 `MockTransport` / `ReplayTransport` 测试替身抽象，方便下游应用写确定性离线单测；清理文档/模块注释清晰区分 `KianaClient` 与远控纯契约。
4. **`SDK-PM-02` [Must-Have] 官方薄封装 TypeScript（`sdks/typescript/`）与 Python（`sdks/python/`）SDK**：
   - **`sdks/typescript/`**（`@kiana/sdk`，零第三方依赖，`package.json` + `src/index.ts` + `tests/sdk.test.ts` + `README.md`）：封装 `kiana --print --output-format stream-json --input-format stream-json` 子进程协议、支持流式 `textDelta` 迭代、`prompt()`、结构化 `CiExitCode` 错误分类、自定义权限回调与完整确定性替身进程测试（`node --test tests/sdk.test.ts` 退出 0）；
   - **`sdks/python/`**（`kiana-sdk`，纯标准库，`pyproject.toml` + `kiana_sdk/__init__.py` + `tests/test_sdk.py` + `README.md`）：同等封装流式协议、`prompt()`、`CiExitCode` 异常层级、权限回调与完整 `unittest` 替身进程测试（`python3 -m unittest discover -s sdks/python/tests -v` 退出 0）。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-sdk -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-sdk --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-sdk --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-sdk --test-threads 4
cd /home/ctyun/code/kiana/sdks/typescript && node --test tests/*.test.ts
cd /home/ctyun/code/kiana && python3 -m unittest discover -s sdks/python/tests -v
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
