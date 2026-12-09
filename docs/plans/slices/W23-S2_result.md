# W23-S2 实施与验收报告

库级实施完成。六条验收命令中五条通过，全仓架构门禁因切片范围外的 ratchet 问题返回 1。

## 实施结果

| 追踪项 | 本次交付 |
| --- | --- |
| MEM-01 | `MemoryPreset` 提供 `Off`、`Balanced`、`Strict`、`Manual`。可信库级默认使用 `Balanced`，自动抽取仍需满足权限门禁。未受信任工作区只读，不初始化存储或启动抽取。支持 `KIANA_DISABLE_MEMORY=1`。 |
| MEM-03 / MEM-04 | `MemoryService` 提供 `remember`、`remember_with`、`forget`、`search`、`clear`。清空保留删除墓碑并清理派生摘要。主题解析容忍空行、注释、单引号以及缺失的描述和修订号，可由文件名补齐 ID。召回回执包含条目 ID、标题、层域、相关度、待复验状态和去重记录。`dismiss_recalled` 屏蔽下一次召回。新增与更新产生写入回执，可撤回仍与回执修订一致的变更。有风险或显式要求审核的提交可进入有界、带过期时间的 `PendingApproval` 队列，审批时重新检查权限和基础修订。 |
| MEM-05 / MEM-09 | 用户层按账号绑定，项目层按授权仓库身份同步，同一 Git common directory 的工作树共享仓库外存储。设备层绑定设备 ID，原件在出站前被拒绝，独立 `EnvCapabilityCard` 仅携带允许公开的能力字段。临时会话记忆保留在 RAM，关闭或到期后清除。版本化引用记录文件路径、Git 提交及符号或行哈希，召回前重新核验工作树。28 天未复验的条目退出活跃索引，召回可提示 `[STALE]`，条目保存在原层供复验恢复。 |
| MEM-10 / MEM-11 | `dream_consolidate` 归并同层重复条目，处理有明确取代关系的条目，报告仍需用户判断的冲突和过期候选。Claude Code `memdir` 导入识别 `MEMORY.md` 与主题文件，继续使用权限检查、脱敏和预算。便携导出过滤设备原件、不适合共享的内容和非活跃条目。`doctor` 报告索引、损坏主题、预算、过期和引用状态及抽取运行状态。 |

库级入口为 `remember_with`、`RecallReport::receipt`、`RecallSession::receipt`、`dream_consolidate`、`import_markdown_dir`、`export_portable_bundle` 和 `doctor`。本切片的调用范围是 `kiana-memory`。CLI 的 `/dream` 命令注册、TUI 徽标渲染及应用级默认开关属于宿主 crate，仍需接入这些库级接口。旧项目内记忆可以通过 `ScopePaths::legacy_project_at` 定位并显式导入。

原有 MEM-02/06/07/08 的回归继续覆盖中文写入与 CJK 召回、错误提示与时间单位、活跃度排序与索引截断、提示词边界与脱敏。新增或扩展的用例覆盖跨工作树共享、账号与设备绑定、出站拒绝和能力卡、临时层寿命、Markdown 修复、召回去重和单轮忽略、写入撤回与审批并发、28 天到期及复验、整理和迁移。

同步验证使用内存中继和 Worker 字段契约。Windows 验证使用 `x86_64-pc-windows-msvc` 交叉编译。

待审候选与撤回凭据由库服务实例在内存中管理。浅克隆或缺少可验证远端身份的项目继续使用本机项目库，等待重新绑定后同步。

## 验收结果

四条 Cargo 验收命令使用任务指定的 `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`。

| 验收命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-memory -- --check` | 0 | 通过 |
| `cargo check -p kiana-memory --target x86_64-pc-windows-msvc` | 0 | 通过 |
| `cargo clippy -p kiana-memory --all-targets -- -D warnings` | 0 | 通过 |
| `cargo nextest run -p kiana-memory --test-threads 4` | 0 | 163 项通过，0 跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | Serde 通过。全仓 ratchet 报告范围外超限。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 通过，新增违规 0 项 |

使用同一架构规则单独检查 `kiana-memory` 的 57 个生产源码文件，ratchet 和 Serde 均通过。全仓验收快照在 `kiana-sandbox` 与 `kiana-tui` 共报告 12 项超限。这些文件位于本切片的修改范围之外。

| 文件 | 超限项（实测 / 上限） |
| --- | --- |
| `crates/kiana-sandbox/src/bwrap.rs` | 内联测试行数 238 / 173 |
| `crates/kiana-sandbox/src/execution_policy.rs` | 最长函数行数 70 / 67 |
| `crates/kiana-sandbox/src/git_worktree.rs` | 内联测试行数 166 / 150 |
| `crates/kiana-sandbox/src/lib.rs` | 最长函数行数 82 / 79 |
| `crates/kiana-sandbox/src/proxy.rs` | 生产代码行数 614 / 600 |
| `crates/kiana-sandbox/src/violation.rs` | 内联测试行数 258 / 150 |
| `crates/kiana-tui/src/alt_screen/render.rs` | 生产代码行数 549 / 539，最长函数行数 274 / 265 |
| `crates/kiana-tui/src/components/editor/render.rs` | 最长函数行数 125 / 121 |
| `crates/kiana-tui/src/components/markdown/mod.rs` | 生产代码行数 920 / 917，最长函数行数 204 / 198 |
| `crates/kiana-tui/src/markdown/table.rs` | 生产代码行数 370 / 363 |

本次修改限定于 `crates/kiana-memory/**` 和本报告，未修改 Cargo 清单或锁文件，未执行 Git 写操作。
