## 背景
crates/kiana-session/src/agent_session/ 是一个目录模块，正在分批从原来 20444 行的单文件拆出来。
第 1 批已经提交：mod.rs 里有 `mod types; mod snapshot; mod nested_host; mod setup; mod tests;`，可以参照它们的写法
（开头 `//!` 文档 + `use super::*;`，mod.rs 里用 `pub use` / `pub(crate) use` / `use 子模块::{...}` 把项带回来）。

## 硬性规则
- 只移动代码，不改任何逻辑、名称、注释文字、属性、语句顺序。被移动的区段内部顺序保持原样。
- 每个新子模块开头：2–4 行 `//!` 模块文档（这个文件放什么、被谁使用），然后 `use super::*;`，必要时再加其他 `use`。
- 允许的改动只有：(a) 新增 `mod`/`use`/`pub use`/`pub(crate) use` 声明；(b) 新增子模块 `//!` 文档；
  (c) 给因跨模块访问而需要的私有项（函数、类型、常量、字段、方法）加 `pub(super)`。原来是 pub / pub(crate) 的保持原样。
- 保持所有现有路径可用：`kiana_session::agent_session::X`（其他 crate 有 112 个文件在用）和 `crate::agent_session::X`
  都必须继续能解析。原来是 `pub`/`pub(crate)` 的项，要在 mod.rs 里用同等可见性 re-export。
- 文件很大，不要整个读进上下文。在 /tmp 下写 Python 切分脚本（不要放进仓库），用锚点字符串定位、按行切块，
  再按 `cargo check` 报错补 `use` 和 `pub(super)`。每个区段要带上紧挨在它前面的 `///` 文档注释和 `#[...]` 属性。
- 格式：禁止运行 `cargo fmt` 或 `rustfmt` 改文件。原文件本来就有格式差异，不要去修。但你自己新增或改动的行
  （use 块、加了 `pub(super)` 后超过 100 列的行）要手工按 rustfmt 风格写好。
- 构建目录：~/.cargo/config.toml 把 target-dir 设到 /data/cargo-target（整个 /data 已对你开放写权限）。不要设置
  CARGO_TARGET_DIR，不要往仓库里的 ./target 构建。磁盘不够时可以删除 /data/cargo-target 下的构建产物
  （如 `cargo clean -p <crate>` 或删 incremental 目录），但要在汇报里说明删了什么。
- 不改 Cargo.toml、不升级依赖，不碰 crates/kiana-session/src/agent_session/ 之外的文件。不要 git commit。

## 完成标准（全部自己跑一遍）
1. `cargo check -p kiana-session --all-targets` 通过，没有 warning（尤其是 unused import）。
2. `cargo check --workspace --all-targets` 通过。
3. `cargo nextest run -p kiana-session` 全部通过（当前基线：1037 passed, 5 skipped）。
4. `rustfmt --edition 2024 --check crates/kiana-session/src/agent_session/mod.rs 2>&1 | grep -c '^Diff in'`
   不超过 FMT_BASELINE（它会跟随 mod 声明检查全部子模块）。

## 汇报
新文件清单和行数、新增 `pub(super)` 的项目、mod.rs 新增的 use/re-export、4 条检查的结果（贴关键输出）、
以及任何偏离本说明的地方和原因。
