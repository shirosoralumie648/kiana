# W6-S2 执行结果

## 实施范围

以拆分前磁盘上的 4,151 行 `crates/kiana-permissions/src/policy.rs` 为基线，SHA-256 为 `41819983417bedf51743a93f1864c8d9e49d5336bb1f299e0947a997ee704964`。已删除旧文件，并新增 `crates/kiana-permissions/src/policy/` 下的 10 个生产文件和 1 个纯测试文件。

六个公开类型继续定义在原 `policy` 模块中，`src/lib.rs` 保留原有模块可见性和 crate 根再导出。比对确认 63 项公开声明一致，六个类型的字段、派生 trait 和 Serde 属性一致。原文件中的 382 条 Rust 注释均已迁移，三处指向私有实现的文档链接保留原文字并改用行内代码。786 个 Rust 字面量的种类和数量完全一致，包括许可、拒绝和诊断文案；43 项原有单测格式化后逐字节一致。

复核覆盖了原工作区中已有的 82 行未提交增量，其中包括只读 bash 的工作区路径限制、Workspace 模式对不安全前置环境变量赋值的检查及对应单测。权限评估保留原有锁范围、分支顺序和提前返回，规则匹配、配置诊断和落盘 JSON 保留原有条件与字段。三个等价的 `Option` 表达式采用 `?`、`map` 和 `is_none_or`，用于通过新文件自身的 Clippy 检查。

改动范围为策略模块和本报告。基线与最终校验值确认工作区 `Cargo.toml`、`Cargo.lock`、目标 crate 的 `Cargo.toml`、`src/lib.rs` 和目标 crate 的既有修改文件都保持原有字节。未引入依赖，未执行 Git 写命令。

## 文件与函数行数

| 文件 | 职责 | 总行数 | 最长生产函数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块入口、类型定义、CLI 规则入口 | 319 | 11 |
| `engine.rs` | 引擎状态、工作区和规则更新、glob 编译、会话批准 | 410 | 58 |
| `engine_settings.rs` | 设置、命令行和环境变量加载 | 446 | 90 |
| `evaluate.rs` | 评估流程、边界和审批优先级 | 343 | 109 |
| `mode_decision.rs` | 模式默认决策、只读门控和工作区路径检查 | 368 | 114 |
| `rule_domain.rs` | 域名规则校验和匹配辅助 | 99 | 44 |
| `rule_matching.rs` | 规则匹配、命令约束和 shell 虚拟操作 | 417 | 46 |
| `rule_serialization.rs` | 规则到设置 JSON 的写回 | 131 | 112 |
| `rule_settings.rs` | 规则文本和设置对象解析、诊断与回退 | 509 | 98 |
| `rules.rs` | 规则构造、决策、原因和显示文本 | 210 | 35 |
| `tests.rs` | 原内联测试和测试专用兼容助手 | 1,067 | 豁免 |

最大生产文件为 509 行，最长生产函数为 114 行，均满足 600 行和 120 行上限。七个超长函数按既有逻辑提取了私有助手。

## 验收环境

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

## 规定命令与结果

已执行六条命令。四条通过。严格 Clippy 和全仓 Serde 检查仍报告切片范围之外的既有问题，因此整体验收未全绿。

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-permissions -- --check` | 0 | 通过，标准输出和标准错误为空 |
| `cargo check -p kiana-permissions --all-targets` | 0 | 通过，全部目标编译检查成功 |
| `cargo clippy -p kiana-permissions --all-targets -- -D warnings` | 101 | 失败，工作区依赖的既有 lint 被提升为错误 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-permissions --no-deps` | 0 | 通过，文档生成，无警告 |
| `cargo nextest run -p kiana-permissions --test-threads 4` | 0 | 通过，280 项通过，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | Ratchet 通过，Serde 因其他 crate 的两处既有调用失败 |

### 编译与文档输出摘录

```text
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 20s
 Documenting kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 29s
   Generated /data/cargo-target/doc/kiana_permissions/index.html
```

### Nextest 输出摘录

```text
    Starting 280 tests across 16 binaries
        PASS [   0.016s] (123/280) kiana-permissions policy::tests::leading_assignments_require_explicit_permission
        PASS [   0.452s] (280/280) kiana-permissions::read_only_shell read_only_shell_acceptance_matrix
     Summary [   1.046s] 280 tests run: 280 passed, 0 skipped
```

### 严格 Clippy 输出摘录

拆分前运行同一命令已报告 `kiana-ai` 的 3 处禁用序列化调用和 `kiana-sandbox` 的 1 处 `collapsible_if`。以下为拆分后最终运行的错误和定位。

```text
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:279:9
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:344:5
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:568:5
error: could not compile `kiana-ai` (build script) due to 3 previous errors
error: this `if` statement can be collapsed
   --> crates/kiana-sandbox/src/spawn.rs:146:21
error: could not compile `kiana-sandbox` (lib) due to 1 previous error
```

使用 `cargo clippy -p kiana-permissions --all-targets --no-deps --keep-going -- -D warnings` 补查目标 crate。该命令退出 101，诊断均来自下列既有文件，11 个新策略文件均无 Clippy 诊断。

```text
error: this `if` statement can be collapsed
    --> crates/kiana-permissions/src/command.rs:2859:20
error: this `if` statement can be collapsed
    --> crates/kiana-permissions/src/command.rs:2915:20
error: this `if` statement can be collapsed
   --> crates/kiana-permissions/src/request.rs:917:9
error: this `if` statement can be collapsed
   --> crates/kiana-permissions/src/request.rs:923:9
error: this `if` statement can be collapsed
    --> crates/kiana-permissions/src/shell.rs:1439:20
error: could not compile `kiana-permissions` (lib) due to 5 previous errors
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-permissions/src/mode.rs:108:24
error: equality checks against false can be replaced by a negation
    --> crates/kiana-permissions/src/shell.rs:2127:17
error: could not compile `kiana-permissions` (lib test) due to 7 previous errors
```

### 全仓架构检查输出

```text
[PASS] ratchet (scanned_files=1518, baseline_entries=537, data_table_exempt_files=0, data_table_prod_lines=0)
[FAIL] serde (scanned_files=1518)
  crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495: use kiana-json instead of serde_json::to_string
  crates/kiana-interactive/src/render_core/approval.rs:1249: use kiana-json instead of serde_json::to_string
Architecture checks: FAIL (1/2)
```

拆分前运行同一命令已报告相同的两处 `kiana-interactive` 违规。对拆分目录中的 11 个 Rust 文件单独运行 Serde 检查后，又以 Rust 词法过滤检查了任务列出的四个禁用调用 `serde_json::to_string`、`to_string_pretty`、`to_vec` 和 `to_writer`，命中数为 0。
