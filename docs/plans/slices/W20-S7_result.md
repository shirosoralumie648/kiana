# W20-S7 结果报告

已在 `kiana-lsp` 实施 GAP-05、GAP-06 和 GAP-07。四条指定验收命令最终均通过，退出码均为 `0`。

## 实现与验证

| 项目 | 实现 | 回归验证 |
| --- | --- | --- |
| GAP-05 进程诊断 | 异步读取语言服务器的 `stderr`，环形缓冲最多保留 **4 KiB、32 行**。进程监视器在发布退出错误前限时读取尾部。`LspError` 和 `ServerStatus` 提供结构化诊断，包括可取得的退出状态、Unix 信号和 `stderr` 尾部。运行期请求超时可返回仍在运行的进程快照，此时退出状态为空。 | 模拟服务器覆盖大量输出后的启动退出（43）、初始化协议失败、启动和请求及关闭超时、运行退出（47）、Unix `SIGKILL`、回退期间的状态和重启耗尽后的失败原因。缓冲区单测覆盖未换行尾部、跨读块的 UTF-8 字符和非法字节。 |
| GAP-06 错误与空态 | 缺少可执行文件、初始化失败和文件无可用服务器时，库层提示原因和后续操作。Rust、TypeScript、Python 和 Go 预设附可复制的安装命令。耗尽自动重启时记录实际尝试次数和最后一次失败。九项查询提供可读名称及空态提示接口。 | 校验各语言安装命令、未知文件类型的配置指引、可读超时和查询空态，并验证零次与一次重启的文案。 |
| GAP-07 配置 | 显式 `env` 保留合法值，包括认证相关变量和 `RUSTC_WRAPPER`。继续过滤继承环境中的凭据，并在继承环境和显式配置中拦截 `LD_*`、`DYLD_*` 等注入项。`fileExtensions` 和 `extensionToLanguage` 支持精确文件名并补充常见语言 ID。`disabled` 默认 `false`，设为 `true` 后跳过该服务的路由和进程启动。 | 使用实际子进程验证显式环境变量和黑名单，覆盖无扩展名及常见后缀、精确文件名覆写、旧配置默认值，以及禁用项没有启动记录且可选用启用的后备服务。 |

安装指引包括 `rustup component add rust-analyzer`、`npm install -g typescript-language-server typescript`、`pip install pyright` 和 `go install golang.org/x/tools/gopls@latest`。

## 指定验收命令

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-lsp -- --check` | `0` | 通过。 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-lsp --all-targets -- -D warnings` | `0` | 全部目标通过，无警告。 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-lsp --test-threads 4` | `0` | 47 项通过，真实 `rust-analyzer` 用例默认跳过。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `0` | 全仓 `ratchet` 与 `serde` 均通过，本次扫描 2,121 个源文件。 |

对 `crates/kiana-lsp/src` 单独运行同一检查器的 `ratchet` 和 `serde` 校验，15 个源文件全部通过，退出码 `0`。

补充执行 `KIANA_LSP_E2E=1 CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-lsp --test-threads 4 --run-ignored only -E 'test(=rust_analyzer_go_to_definition)'`，退出码 `0`。真实 `rust-analyzer` 成功跳转到定义，随后正常退出并被回收。

首轮 `nextest` 退出码为 `100`。测试发现写入任务等待子进程退出时持有标准输入，造成正常关闭超时。现已调整释放顺序，写入完成即释放句柄，让子进程收到 EOF。早期全仓架构检查因 `kiana-lsp` 以外的超限项退出 `1`，后续在共享工作树复验时通过。

## 边界与剩余影响

`kiana-tools` 的现有适配层为缺二进制、无可用服务器及查询零结果生成了自己的提示。库层的新文案已经可用，当前工具界面的这几条提示仍由该适配层决定。库层命名配置允许 `disabled: true` 省略 `command`，而 `kiana-tools` 目前只转发带非空 `command` 的配置项。

工作树在开始前已有并行修改。本次写入限于允许的 `kiana-lsp` 源码、测试及本报告。已核对工作区和目标 crate 的 `Cargo.toml`、工作区 `Cargo.lock` 的 SHA-256，未执行 Git 写操作。生产和 wire 路径通过了 Serde 规则检查。
