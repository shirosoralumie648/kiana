# CLAUDE.md

> 架构决策（2026-11-11）：Pi 长期兼容约束已取消，见 `docs/implementation/kiana-v1/ADR-015-KIANA-NATIVE-PI-EXIT.md`。硬约束 #1 已按此修订。
> 架构决策（2026-11-25）：移植阶段结束，TS 溯源不再约束结构与注释，见 `docs/implementation/kiana-v1/ADR-016-PORT-COMPLETE-OWN-PRODUCT.md`。硬约束 #2、#3 已按此修订。

Kiana 是 Work-Centric Heterogeneous Agent Platform 的 Rust 实现（Work / Agent / Run /
Context / Event 五抽象）。Pi/TypeScript 实现仅作为历史资料（ADR-015、ADR-016）。
根 Cargo workspace 含 28 个 crate，使用 edition 2024，`rust-version = "1.97"`。
6 个核心可执行目标为 `kiana`、`kiana-rpc`、`kiana-host`、`kiana-env`、`kiana-ai`、
`kiana-evals`。`kiana-host` 提供桌面 HTTP sidecar、WP21 v3 stdio 与 ACP，依赖闭包不包含
`kiana-tui`、`kiana-interactive` 或 `kiana-coding-agent`。根工作区还含内部 schema
生成工具 `kiana-settings-schema` 和测试辅助二进制 `memory_test_helper`。
`desktop/` 是从根 workspace 排除的独立 Tauri 2 + SolidJS 工作区，前台入口为 `LiveWorkbench`。
TUI 与宿主控制面通过 `kiana-session::WorkEngine` 共用 Work 变更和验收规则。

查找原生能力的入口时，使用 [架构导览的能力表](docs/ARCHITECTURE_OVERVIEW.md#七项原生能力)。
其中包括 TS 扩展、WASM PTC、三语言 SDK 的 `call_host_tool`、ACP、SSH `--remote` 与
`kiana-env`、`kiana-protocol` 中的 Cloud Mesh Sync，以及 Cedar / OAP 与 `UpstreamGatewayPool`。

## 先读哪份文档

| 需要什么 | 读 |
|---|---|
| 项目总计划、当前进度、执行顺序与门禁 | `docs/plans/PROJECT-MASTER-PLAN.md` |
| Desktop 全功能 IDE、透明驾驶舱与 TUI UI/UX 规格 | `docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md` |
| 动态模型、真 Ultra、Agent 集群工作流与 7 层提示词规格 | `docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md` |
| v1.0/v1.1/v2.0 版本切分、CI/QA 与发布治理规范 | `docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md` |
| 整体心智模型、仓库地图、阅读路线 | `docs/START_HERE.md` |
| crate 划分、依赖边、共享约定、决策记录 | `ARCHITECTURE.md`（§4 共享约定、§5 模块树） |
| 注释怎么写、什么算合格 | `docs/COMMENT_STYLE.md` |
| 新人常犯的理解错误 | `docs/COMMON_MISTAKES.md` |
| 某个移植单元的规范与差距 | `spec/*.md` |
| 一次任务的完整时序 | `docs/EXECUTION_FLOW.md` |
| 术语 | `docs/GLOSSARY.md` |

只在任务需要时读对应文档，不要一次性加载全部。

## 常用命令

```bash
cargo check -p <crate>                    # 单 crate 检查（优先；全量很慢）
cargo nextest run -p <crate>              # 单 crate 测试（首选；比 cargo test 快，见 .config/nextest.toml）
cargo build -p kiana-env && cargo nextest run --workspace --profile ci  # 全量验收（先建 daemon；已知时序 flake 重试两次，FLAKY 需确认）
cargo test -p <crate>                     # 单 crate 测试（无 nextest 时，或需要 doctest）
cargo test --workspace                    # 全量：约 500 个测试二进制，耗时且吃磁盘
cargo test --doc -p <crate>               # doctest（nextest 不覆盖）
cargo build --release -p kiana-coding-agent
cargo fmt --check -p <crate>              # 只校验；禁止用 cargo fmt 修改文件
cargo clippy -p <crate>
cargo insta review                        # 审阅 insta 快照
python3 scripts/check_comment_only_diff.py --baseline <dir>
python3 scripts/comment_audit.py
```

## 硬性约束

1. **Kiana Native 契约优先**（ADR-015）：以 Work/Agent/Run/Context/Event 五抽象与
   `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` 为准。Pi/TS 参考实现不再要求逐行为
   一致；已持久化数据仍必须迁移、版本化、可回滚。
2. **`TS 源：packages/...` 注释只是历史溯源**（ADR-016），不构成行为或结构约束。重写相关代码时可以删除或改写；拆分、重构时不需要保持与 TS 文件的对应关系。
3. **JSON 不要直接用 `serde_json` 序列化**。凡是写入磁盘、发给模型或进入协议流的 JSON，必须走 `kiana-json`（`stringify`、`format_js_number`、`sort_js_keys`），保证输出字节稳定（数字格式、键序、转义）；已落盘的数据依赖这些格式，修改格式须走版本化迁移。见 `ARCHITECTURE.md` §4.3。
   `kiana-protocol` 的 `result`、`control_*` 与 `kiana-sdk` 写出的协议行和 schema
   参数遵守同一约定。结果键序见 [ADR-018](docs/implementation/kiana-v1/ADR-018-HEADLESS-CONTRACT.md)。
4. **单线程事件循环**：主程序运行在 `tokio::task::LocalSet` 上，rquickjs 与部分会话状态是
   `!Send`。出现 `spawn_local`、`Rc`、`RefCell` 是设计使然，不要改造成多线程。
5. **取消用 `CancellationToken`**，沿调用链显式传递；不要用轮询或超时替代取消语义。
6. **注释/文档类任务**：只允许改注释与 Markdown，禁止运行 `cargo fmt` 改文件（只能 `--check`），
   禁止重排代码；用 `scripts/check_comment_only_diff.py` 验证确实只动了注释。

## 测试与快照

- 快照测试用 `insta`；待审快照是 `*.snap.new`（已 gitignore），`*.snap` 需要提交。
- `[profile.test]` 设为 `debug = 0`。全量测试的二进制体积巨大（曾占满 100GB 磁盘），
  不要随意改回默认 debuginfo。
- 优先跑单 crate 测试；跑全量前先确认磁盘余量。

## 依赖与工具

- 依赖版本在 `Cargo.toml` 全部精确 pin。**不要升级版本**；新增依赖需同步
  `ARCHITECTURE.md` 附录 A。
- LSP：rust-analyzer 可用（定义跳转、引用、hover、文档符号）。首次索引本 workspace 较慢。
