# W20-A2 执行结果

2026-12-03。CPO 静态守卫已接入 CI，三条指定验收命令均退出 `0`。本次扫描覆盖 2,101 个 Rust 源文件。75 个文件中的 167 处命中已纳入初始基线，日常棘轮检查发现 0 处新增。

## 实现

- [静态守卫](../../../scripts/check_cpo_redlines.py)使用 Python 3 标准库，扫描 `crates/*/src/**/*.rs`。它跳过 Rust 注释和仅测试编译的代码，识别测试专用的外部模块，并保留生产代码对共享模块的检查。它检查任务列明的移植残影、内部里程碑和 `not connected` 空壳文案，也检测 Pack 0.1 列出的旧 `npx` 用法提示和 `dropped thinking blocks` 文案。编译期路径读取如 `env!("CARGO_MANIFEST_DIR")` 不计入用户文案。
- 库中的裸 `println!` 和 `eprintln!` 会被检查。合法 CLI 入口、`src/bin/`、`logging.rs`、`output_guard.rs` 和带有非空理由的 `// cpo-allow: <reason>` 仅豁免裸输出检查，相关字符串仍接受文案扫描。
- [棘轮基线](../../../.config/cpo-redline-baseline.json)按文件记录命中指纹及出现次数。指纹结合规则、文本或宏调用，以及可识别的函数上下文。行号变化保留原指纹。即使文件内总数不变，出现新的指纹也会被拦截，同一指纹的次数增加同样会被拦截。`--check` 只读，输出下降的文件和清零进展。`--init-baseline` 创建首份基线，后续只允许收紧。`--json` 输出包含路径、行号和规则的结构化结果。
- [CI 工作流](../../../.github/workflows/gate-check.yml)在架构检查后运行 `python3 scripts/check_cpo_redlines.py --check`。已在本地解析工作流，确认该步骤适用于 `push` 和 `pull_request`，兼容现有 Wave D-1 工作流单测。

## 基线与验收

| 检查类别 | 初始命中数 |
| --- | ---: |
| TS、Node 和 V8 移植残影 | 83 |
| 库内裸输出 | 62 |
| 内部里程碑和文档路径 | 21 |
| 空壳命令文案 | 1 |
| 合计 | 167 |

| 指定验收命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 2,101 个文件，167 处基线命中，0 处新增 |
| `python3 -m unittest discover -s scripts -v` | 0 | 84 项全通过，其中 12 项为 [CPO 守卫测试](../../../scripts/test_check_cpo_redlines.py) |
| `python3 scripts/check_architecture.py` | 0 | 架构检查 5/5 通过 |

另跑了 `python3 scripts/check_cpo_redlines.py --init-baseline`，退出 `0`。`python3 scripts/check_cpo_redlines.py --check --strict --json` 对 167 处存量命中退出 `1`，符合 Gate 21 的零容忍设置。单测验证清零后严格模式退出 `0`，以及收紧基线后旧命中回归会被拦截。

本切片覆盖 PRD §15.2 第 1、3、5 条红线中任务指定的静态信号，并纳入 §15.3 Pack 0.1 的部分文案。文案按源码字面量匹配，运行时拼接及实际界面可见性仍需运行验收。本任务只修改了授权路径，Git 用于只读核对。[PRD §15.2 与 §15.3](../../specs/KIANA_MASTER_PRD_v2.md)
