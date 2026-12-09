# W20-S2 结果报告

完成了 `kiana-sandbox` 的 bubblewrap 发现与诊断、Landlock 可用性整改、降级文案、Seatbelt 路径报错、环境变量白名单和策略摘要。五条规定验收命令均返回 `0`，nextest 通过 142 项。Landlock 文件名通配保护仍有内核能力边界，见下文。

## 整改结果

| 项目 | 实现与验证 |
| --- | --- |
| PM-03 | bubblewrap 允许受信任的系统安装和用户安装。支持绝对 PATH 项及 `KIANA_BWRAP`，逐段校验执行文件、目录所有权、写权限及符号链接目标，排除工作区和策略可写根。探针最多保留 16 KiB stderr，并记录失败类别、路径、退出码或信号和截断状态。探针报告和 manager 提供结构化字段，显式后端失败的启动错误也包含可读诊断。 |
| PM-04 | 直接启动与 relay 启动都使用 manager 专属的 `0700` 临时目录并设置 `TMPDIR`、`TMP`、`TEMP`。允许必要的只读 `/proc` 元信息和常用 HOME 配置，保护凭据目录和默认 daemon socket 路径。Linux 内核测试覆盖临时目录隔离与清理、HOME 配置只读、测试凭据拒读、普通工作区文件移动，以及 cargo、npm、git、Python 的启动冒烟。 |
| PM-05 | 删除生产库的直接 stderr 打印，以 `SandboxDegradation` 和探针诊断字段交由调用方呈现，并用 Clippy 防止重新引入直接打印。错误提示指向当前 CLI 或配置入口。 |
| PM-06 | Seatbelt 路径报错提供原因、上下文和下一步。符号链接拒绝包含输入路径、链接组件及可解析的规范路径，并给出经过 shell 引用处理的 `--add-dir` 参数或对应配置项。验证了符号链接、循环、非目录组件及禁读路径的解析失败。 |
| PM-07 | 白名单覆盖 Windows 启动变量、大小写代理变量以及企业 CA 变量。Windows 按大小写不敏感比较变量名，继承环境继续过滤凭据、密钥和 `KIANA_MCP_*`。显式环境覆盖沿用既有合约。 |
| PM-08 | `SandboxPolicy::summary()` 和 `SandboxManager::summary()` 提供结构化字段与可读文本，包含读、写、禁读、网络、后端、降级和私有临时目录。Linux 失败缓存为 2 秒。调用 `invalidate_probe_cache()` 后，下次探测立即重新检查，清理前启动的探针结果不会重新写回缓存。 |

## 验收记录

| 原始命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-sandbox -- --check` | 0 | 格式通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-sandbox --target x86_64-pc-windows-msvc` | 0 | Windows MSVC 交叉编译检查通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-sandbox --all-targets -- -D warnings` | 0 | 零告警 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-sandbox --test-threads 4` | 0 | 142 通过，0 跳过。运行 ID `66c997d3-fd1e-4f94-8ea0-a0b1ed3debfb` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | ratchet 与 serde 均通过 |
| `grep -RFn --include='*.rs' 'eprintln!' crates/kiana-sandbox/src` | 1 | 未匹配任何生产源码，符合预期 |

补充检查中，Linux 的 4 项 bubblewrap 与 Landlock 实机冒烟均通过。macOS `x86_64-apple-darwin` 的 `cargo check --all-targets` 返回 `0`。Seatbelt 的报错及配置文件测试在 Linux 执行，原生 macOS `sandbox-exec` 未实机运行。

## 边界与范围

- Landlock 在启动时检查工作目录、可写根、显式替换的 HOME 及宿主 HOME 的常用配置路径中已有的 `.env`、`*.pem` 和 `*.key` 文件。Landlock 的加法路径规则无法提供覆盖任意宿主目录及启动后新增文件的动态通配拒读，因而 PM-04 的这部分严格要求仍有缺口。
- Linux 私有临时目录的生命周期由 manager 及其克隆持有。以包含凭据目录的整个 HOME 作为可写根时，Landlock 仍拒绝启动并提示收窄到项目目录。
- 本切片的改动位于 `crates/kiana-sandbox/` 和本报告。未写入 Cargo 清单、锁文件或其他 crate，也未执行 Git 写操作。PM-01 与 PM-02 按任务安排保留至 Wave 22。
