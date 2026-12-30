# Rust 工作区的编译检查

**在做**（#514，最后核对 2026-12-30）

根工作区、`cloud` 和 `ide/native` 各自声明同样的五条 Clippy 规则。正式代码不得使用 `unwrap()`、`dbg!` 和 `todo!`，每个 unsafe 块须解释安全条件。标准输出只用于确实需要它的场合，例如命令行交互和构建脚本，并在输出处说明理由。测试目标由 #515 跟进。

新增成员要在自己的 `Cargo.toml` 里写 `[lints]` 和 `workspace = true`。检查脚本按 Cargo 识别的实际成员逐一核对，也检查 `crates/*/Cargo.toml` 有没有遗漏在根工作区之外。接入检查只核对清单，源码违规由 Clippy 检出。
