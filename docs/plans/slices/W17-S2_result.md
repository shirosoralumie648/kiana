# W17-S2 结果报告

## 实现与回归覆盖

| 项目 | 实现和验证范围 |
| --- | --- |
| TOOLS-001 读态隔离 | `ReadStateRegistry` 为每个会话维护独立的文件指纹、可见行范围和最近读取选择。没有会话身份的旧入口使用 `default`。`fork_scope` 克隆基线，但子作用域首次读取仍返回正文。读、写、编辑、补丁和 Notebook 编辑共享作用域规则。测试在同一文件和工具实例上并发运行 A/B，验证首次读取均有正文，以及 A 写入后 B 的 `write` 和 `edit` 都返回 `FileChangedSinceRead`。另有会话上下文、作用域克隆和清理测试。 |
| TOOLS-002 模糊编辑与原子写入 | 模糊整行匹配要求首尾边界没有未匹配的非空白残余。替换块按公共缩进去缩进，再整体平移到目标基准。普通写入、编辑和补丁共用同目录随机暂存文件，继承权限、同步文件后原子发布，在 Unix 上同步可打开的父目录。终段符号链接或 Windows 重解析点会被拒绝。测试覆盖同行前后残余、多级缩进、暂存后退出、终段链接和并发创建。中断测试用子进程退出模拟提交前中断。补丁原子性以单个目标文件为单位，多文件失败沿用回滚。 |
| TOOLS-003 Shell 安全 | 沙箱启用或项目不受信任时，跳过宿主机快照并记录诊断。相对 `HOME` 或配置注入的 `HOME` 不用于发现 Bash 启动文件。Bash 和快照生成器使用进程清理守卫，正常等待回收后注销跟踪，Future 提前销毁时清理进程树。继承环境过滤数据库口令、通用凭据名称及私钥变量，代理 URL 移除用户信息。可信宿主显式配置的环境覆盖沿用原有语义。测试使用无害标记文件和实际子进程验证这些行为。 |
| TOOLS-004 流式分页与并发 | 普通本地文本超过整读阈值后按块解码、计算全文件指纹，并且只保留有界的目标页和可选源码解析缓冲。输出按行、字节和 token 预算控制。回归测试在超过 300 KiB 的 UTF-8/CRLF 文件中读取靠后的页面，验证原始行号、UTF-8 内容及写入门禁范围。`read`、`grep`、`find`、`ls`、`lsp` 使用 `ConcurrencySafety::Shared`。LSP 直接使用共享管理器和客户端，移除了专用 OS 线程及消息转发。 |
| CodeComp AST 截断 | 使用预置 tree-sitter 语法处理 Rust、TypeScript、TSX、JavaScript 和 Python。超限时保留顶层声明和预算容许的目标代码块，对省略部分标注行数。读后写门禁只登记输出中完整可见的原文行。已知源码路径的纯文本工具输出使用结构化预览，完整 artifact 保留，并沿用凭据脱敏。遇到不支持的语言、解析失败或超时、源码超过 4 MiB 时使用行截断。回归覆盖大型 Rust、TypeScript 和 Python 源码、TSX/JavaScript、目标行窗、语法回退和 artifact。 |

## 生产接线边界

- 当前生产子代理复用父会话注册的工具，调用时暴露的 `session_manager()` 仍是父会话。工具侧能消费上下文会话 ID 和 `with_read_scope` 提供的显式子代理 ID，测试覆盖这两个入口。同工作区生产子代理还需要由 `kiana-session` 在普通、恢复及嵌套工具调度时传入实际子会话身份。该接线超出本切片允许的路径，真实生产调度的跨子代理隔离未完成。
- `ReadToolOptions::default()` 默认开启行号，显式 `ReadTextSettings` 支持关闭行号和配置读取预算等参数。无选项的独立旧入口保留原输出格式。生产会话使用新默认值，但会话的已合并 `tools.read` 配置尚未传入构造器。现有工具上下文没有该设置接口，接线也在 `kiana-session` 范围内。
- 验收环境为 Linux。Windows 重解析点防护保留在对应平台分支，未在 Windows 上执行测试。

## 验收命令

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-tools -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-tools --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-tools --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

| 命令 | 最终退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-tools -- --check` | 0 | 通过。 |
| `cargo clippy -p kiana-tools --all-targets -- -D warnings` | 0 | 通过，零告警。 |
| `cargo nextest run -p kiana-tools --test-threads 4` | 0 | 602 项通过，0 项失败，0 项跳过。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | serde 通过。全仓棘轮唯一报错为切片范围外的 `crates/kiana-session/src/agent_session/navigation.rs`，生产行数 438，基线为 437。 |

用同一架构脚本的检查函数单独扫描 `kiana-tools` 的 50 个生产源文件，棘轮和 serde 均通过，退出码为 0。复测确认分页输出、Bash 僵尸进程回收和无色终端下的渲染测试均已修复。渲染测试在独立进程中设置终端能力，保留原有颜色断言。

本次只编辑 `crates/kiana-tools/**` 和本报告。根 `Cargo.toml`、`Cargo.lock` 及 `kiana-tools/Cargo.toml` 的 SHA-256 与开始时一致。未执行 Git 写操作。
