# Rust 工作区的编译检查

Python 3.10 可以运行开发规则和继承检查。清单中若有连续四个或更多同类引号，旧解析器会停止并提示改用 Python 3.11 以上版本的标准库解析。

根工作区、`cloud` 和 `ide/native` 各自声明五条 Clippy 规则。正式代码不得使用 `unwrap()`、`dbg!` 和 `todo!`，每个 unsafe 块须解释安全条件。标准输出只用于确实需要它的场合，例如命令行交互和构建脚本，并在输出处说明理由。测试目标由 #515 跟进。

新增成员要在自己的 `Cargo.toml` 里写 `[lints]` 和 `workspace = true`。改动清单时，`python3 scripts/precheck.py --fast` 用离线 Cargo 元数据逐一核对实际成员，也检查 `crates/*/Cargo.toml` 有没有遗漏在根工作区之外。合进 next 前，每次和最新 next 合流后都会重新检查。批次 CI 通过开发规则检查运行同一脚本。

源码违规由完整预检和对应的 CI 检出。根清单变化时，Clippy 检查整个根工作区的库和二进制目标。仅改成员时检查相应包。云端按部署用的 WebAssembly 目标检查，IDE 原生模块按 release 配置检查。快档不运行 Clippy。
