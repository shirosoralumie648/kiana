# W20-S1 `kiana-json` 整改结果

`KJ-PM-01..06` 已实现。全部 5 条规定验收命令最终退出码均为 `0`，`kiana-json` 的 131 项测试全部通过。[任务说明](W20-S1_task.md) · [crate 评审](../../../reports/crate-pm-audit/kiana-json.md) · [主 PRD §15.4](../../specs/KIANA_MASTER_PRD_v2.md)

## 交付内容

| 条目 | 实现和验证 |
| --- | --- |
| `KJ-PM-01` | `parse_diagnostic` 和 `parse_config_json_diagnostic` 提供错误分类、原文 1-based 行号与 UTF-16 列号、出错行和 `^` 指示符。`JsonDiagnostic::format_user_error(true)` 隐去整行原文，保留错误分类和坐标，`Display` 和 `Debug` 默认脱敏。测试覆盖 CRLF、制表符、中文、非 BMP 字符、终端控制字符和含密钥的异常输入。 |
| `KJ-PM-02` | `parse_llm_json` 和 `parse_with_terminal_repair` 支持 Markdown 围栏、行注释和块注释、单引号字符串、未加引号的标识符键、Python `True`、`False`、`None` 和尾逗号。合法 JSON 走严格解析，`try_repair` 逐字节返回合法原文。测试覆盖组合修复、字符串内相似文本和拒绝截断文档。 |
| `KJ-PM-03` | `parse_native`、`parse_native_with_repair`、`parse_streaming_native`、`partial::parse_native` 和 `stringify_native_pretty` 连通原生路径。测试覆盖 `2^53+1`、`i64::MIN`、`i64::MAX`、`u64::MAX`、嵌套对象、未闭合快照和 Pretty 往返。 |
| `KJ-PM-04` | `strip_utf8_bom`、配置解析入口 `parse_config_json` 和宽容入口自动剥离前导 BOM。严格 JS 解析仍拒绝前导 BOM，错误显示明确指出 `UTF-8 BOM (U+FEFF)`，代码帧以 `<U+FEFF UTF-8 BOM>` 显示，`.message` 保留 V8 黄金文本。字符串值中的 U+FEFF 保留。 |
| `KJ-PM-05` | 修复失败的 `ParseError::position` 和结构化诊断指向原文，覆盖围栏、BOM、注释、转义扩展和尾逗号组合。旧 `parse_with_repair` 的 `.message` 保留黄金文本，其中的位置后缀可能指向修复后的文本。`partial::parse` 的空输入显示为 `JSON input is empty`，旧 `.message` 保留兼容文本。嵌套错误通过 `cause` 和 `Error::source()` 保留根因及原文坐标。 |
| `KJ-PM-06` | `stringify_pretty_with_indent` 支持字符串和 Tab 缩进，`try_repair` 在修复后仍无效时返回 `None`，旧 `repair` 保留原有行为。根部公开 `is_array_index`。`to_radix_string` 遇非法进制安全回退为十进制，`try_to_radix_string` 返回范围错误。 |

既有 `format_js_number`、`sort_js_keys`、V8 和 API 黄金测试均通过。非法 radix 的旧测试原先要求 panic，已更新为检验两个越界方向的安全回退。交付改动限于 `crates/kiana-json/**` 和本报告。运行前后 `Cargo.toml`、`Cargo.lock` 和 `crates/kiana-json/Cargo.toml` 的 SHA-256 一致，未执行 Git 写操作。

## 验收命令和退出码

| 实际执行的命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-json -- --check` | `0` | 通过。 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-json --all-targets -- -D warnings` | `0` | 通过，零警告。 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-json --test-threads 4` | `0` | 131 项通过，0 失败，0 跳过。 |
| `python3 scripts/check_wasm_portability.py --strict-all` | `0` | 7 个受检 crate 均通过，`kiana-json` 的 blockers 为 0。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `0` | 最后一次复跑全工作区架构棘轮和 Serde 均通过，扫描 2101 个 Rust 文件。 |

补充复核使用相同的 `check_ratchet`、`check_serde` 函数和现有 `.config/arch-ratchet.json`，范围为 `crates/kiana-json/src/**/*.rs`。两项均通过，扫描 13 个 Rust 文件，退出码为 `0`。附加 Rustdoc 构建启用 `-D rustdoc::broken_intra_doc_links`，退出码为 `0`。
