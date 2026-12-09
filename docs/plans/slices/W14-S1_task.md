# Slice W14-S1: `kiana-json` — 修复流式解析 P0 (`KJ-01`) + 原生 64 位整数 (`KJ-02`) + 权威 Canonical JSON (`KJ-05`)

## 背景与范围
- 负责 crate：`crates/kiana-json`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；保持 100% 纯 Rust WASM 可移植、零 `unsafe`、显式迭代栈防爆栈）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-json.md`（重点 `KJ-01`、`KJ-02`、`KJ-03`、`KJ-04`、`KJ-05`、`KJ-06`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的任务
1. **`KJ-01` [P0]：彻底修复 `parse_streaming` 与 `partial` 流式宽容解析缺陷**
   - 核查 `crates/kiana-json/src/js_parse.rs`（`parse_streaming` 第 3/4 级回退）与 `crates/kiana-json/src/js_parse/partial.rs`：
   - 消除“容器内错误被 `ALLOW_ALL` 静默吞掉导致第 4 级 `repair` 回退对所有对象/数组不可达”的致命缺陷，使含字符串内裸控制字符（`\n`/`\t` 等）或非法转义的流式对象/数组也能正确解析而不静默丢键；
   - 修复 `partial.rs` 对 `"__proto__"` 键的静默丢弃；
   - 将数字/转义截断严格限定在当前 token 范围 `[start..index]` 内，正确处理 `123.`、`1E+` 等不完整数字后缀；
   - 新增/补充回归测试覆盖上述全部 P0 场景，并确保既有 16 份黄金夹具与全部既有测试 100% 向后兼容！
2. **`KJ-05` [P1]：提供权威显式栈 Canonical JSON 序列化模块（消除全仓 5 套冲突实现）**
   - 在 `crates/kiana-json/src/canonical.rs`（≤ 320 行，导出自 `lib.rs`）提供零递归（显式栈）权威规范序列化入口：
     - `stringify_canonical_lexical(&serde_json::Value) -> String`（UTF-8 字典序键排序，支持精确 64 位整数输出，对齐 RFC 8785 / Python `sort_keys=True`）；
     - `stringify_canonical_utf16(&serde_json::Value) -> String`（UTF-16 码元序键排序，兼容 `kiana-chord` 历史指纹）；
   - 补齐 `KJ-02` [P1] 原生精确 64 位整数序列化与解析辅助（`stringify_native(&serde_json::Value) -> String` / `parse_native(&str)`：优先保留 `i64`/`u64` 精度而非强制截断至 `2^53` 浮点；严格保留现有 `stringify`/`parse` JS 兼容行为零破坏！）。
3. **`KJ-03`/`KJ-04` [P1]：热路径零拷贝快路径与 `classify_json_prefix`**
   - 为 `repair` 无修改场景提供无多余分配快路径（如直接借用/快速扫描）；
   - 暴露零分配 `classify_json_prefix(&str) -> JsonPrefixState`（`Complete | Prefix | Invalid`）并扩展终态宽容修复（尾逗号等）测试。
4. **验证**：确保新增/修改代码覆盖充分单测与集成测试，且 0 Clippy `-D warnings`、0 WASM 阻塞项。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-json -- --check
cargo check -p kiana-json --all-targets
cargo clippy -p kiana-json --all-targets --no-deps -- -D warnings
cargo nextest run -p kiana-json --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S1_result.md`。
