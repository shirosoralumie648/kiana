# W14-S1 验收结果

2026-12-03（北京时间）。`kiana-json` 实现及回归测试已完成。任务指定的六条命令均已执行，其中五条通过。全仓架构命令在 `kiana-env` 和 `kiana-sandbox` 报出超限，按同一规则核验本切片的 9 个生产源文件，违规数为 0。

## 交付内容

- **KJ-01 流式和部分解析。** `parse_streaming` 优先完整解析及字符串修复，随后在部分解析扫描当前字符串时修复裸换行、制表符和非法转义。修复发生在容器接收值之前，保留已读到的坏字符串字段及其后的可用数据。未完成的转义和小数、指数后缀只在当前 token 内回退，`123.`、`1E+` 分别返回 `123`、`1`。部分对象中的 `__proto__` 按普通键处理。单独调用 `partial::parse` 时仍由原有掩码控制截断，并对字符串使用严格语法校验。 [流式入口](../../../crates/kiana-json/src/js_parse.rs) · [部分解析](../../../crates/kiana-json/src/js_parse/partial.rs)
- **KJ-02 精确 64 位整数。** `parse_native` 与原有解析器共享 JSON 语法和 512 层显式容器栈，按文本顺序保留对象键，直接保存范围内的 `i64` 与 `u64` 整数字面量。小数、指数和超出整数范围的数字走浮点路径，溢出成非有限值时报错。`stringify_native` 按对象现有键序写出，整数以精确十进制输出，浮点文本继续采用 ECMAScript 格式。回归测试覆盖 `2^53 + 1`、`2^53 + 2`、`i64::MIN`、`i64::MAX`、`u64::MAX` 及原有 JS 数字行为。 [原生整数测试](../../../crates/kiana-json/tests/native_parse.rs)
- **KJ-03、KJ-04 修复和前缀分类。** `repair_cow` 按 UTF-8 字节扫描，无改动时直接借用原文。现有 `repair` 保留 `Option<String>` 签名，`parse_with_repair` 复用借用路径，只在文本变动时重试。新增 `parse_with_terminal_repair` 显式启用尾逗号修复，支持嵌套闭合容器，并继续拒绝重复逗号、前置逗号、尾部杂质和未闭合文档。`classify_json_prefix` 只扫描字节，用固定容量显式栈判定 `Complete`、`Prefix` 或 `Invalid`，不构造 `Value`，也不申请堆内存。 [修复测试](../../../crates/kiana-json/tests/json_repair.rs) · [前缀测试](../../../crates/kiana-json/tests/json_prefix.rs)
- **KJ-05 规范序列化。** `canonical.rs` 共 148 行。两个规范入口共用显式栈，逐层排序对象键，保留数组顺序。UTF-8 入口采用与 Python `sort_keys=True` 相同的字符串键序并精确输出 64 位整数。RFC 8785 §3.2.3 定义的是 UTF-16 码元序，本切片把该键序用于 UTF-16 入口，并沿用 Chord 历史的 ECMAScript 双精度数字格式。集成测试验证非 BMP 键序分歧、转义、历史指纹输入字节，以及 64 KiB 线程栈上的 8,192 层混合容器。按本切片的 crate 修改边界，审计列出的 5 处调用方实现尚未迁移。 [规范写出测试](../../../crates/kiana-json/tests/canonical.rs) · [RFC 8785 §3.2.3](https://www.rfc-editor.org/rfc/rfc8785.html#section-3.2.3) · [Python `json` 文档](https://docs.python.org/3/library/json.html#json.dump)

## 兼容性与改动核对

16 份黄金夹具前后 SHA-256 一致。旧夹具记录了本次要求修复的行为，测试对下列具体输入断言修复后的结果，其余向量沿用原有判定。

| 输入 | 修复后的断言 |
| --- | --- |
| `12.` | 部分解析和流式解析返回 `12`，流式完整标记为 `false`。严格解析及现有终态修复入口仍报未结束的小数错误。 |
| `[123., 4` | 启用 `NUM` 时部分解析返回 `[123,4]`，关闭 `NUM` 时仍返回 `[]`。 |
| 两条含 `__proto__` 的部分对象夹具 | 保留该键、值以及对应键序。 |
| 未闭合且包含裸制表符的部分字符串 | 直接调用 `partial::parse` 时报告当前 token 内的位置 2，错误类型为 `Syntax`。 |

实现和测试改动限于 `crates/kiana-json`，根 `Cargo.toml` 与 `Cargo.lock` 的 SHA-256 与开工前一致。未执行 Git 写操作。源码无 `unsafe`，源码和测试无任务禁用的 `serde_json` 写出调用。按仓库脚本的计数方式，三个新生产文件分别为 148、220、151 行，最长新函数为 47 行。已有生产文件在各自架构基线内。`git diff --check -- crates/kiana-json` 通过。

## 命令与实测输出

使用 `rustc 1.99.1`、`cargo-nextest 0.9.151`。六条命令均使用任务规定的环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 验收命令 | 退出码 | 最终输出摘录 |
| --- | ---: | --- |
| `cargo fmt -p kiana-json -- --check` | 0 | 无输出 |
| `cargo check -p kiana-json --all-targets` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.52s`` |
| `cargo clippy -p kiana-json --all-targets --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.56s`` |
| `cargo nextest run -p kiana-json --test-threads 4` | 0 | `Starting 109 tests across 13 binaries` · `Summary [   0.647s] 109 tests run: 109 passed, 0 skipped` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | `Architecture checks: FAIL (1/2)` |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | `WASM portability checks: PASS (strict-all)`，受检 7 个 crate 均为 `blockers=0` |

Clippy 首轮报出 `tests/parse_v8.rs` 的两处禁止调用。替换为本 crate 的写出入口后，保留整数类型断言，并补上完整解析与部分回退两条路径的测试。最终 nextest 运行 ID 为 `4e5866d5-8de2-423f-84f1-8c41af3d4cff`。本机完整控制台日志位于 `/tmp/kiana-w14-s1-acceptance.m43ilL/`。

全仓架构检查早期快照通过，最终复跑的工作树快照在三个超出本切片修改范围的文件中报出以下失败。

```text
[FAIL] ratchet (scanned_files=1849, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-env/src/frame.rs: inline_test_lines 157 exceeds limit 153
  crates/kiana-sandbox/src/execution_policy.rs: max_fn_lines 70 exceeds limit 67
  crates/kiana-sandbox/src/lib.rs: max_fn_lines 81 exceeds limit 79
[PASS] serde (scanned_files=1849)
Architecture checks: FAIL (1/2)
```

复用架构脚本的 `check_ratchet` 和 `check_serde`，仅传入 `crates/kiana-json/src` 的源文件，输出为 `kiana-json scanned_files=9`、`ratchet_errors=0`、`serde_errors=0`。

另行尝试 `cargo check --locked --offline -p kiana-json --lib --target wasm32-unknown-unknown`，因当前工具链缺少该目标的 `std` 和 `core`，返回 `E0463`。使用本机 `rust-src` 离线构建标准库的尝试缺少 `wasip1` 的缓存。因此本次 WASM 验证覆盖任务指定的静态依赖检查，目标交叉编译未完成。
