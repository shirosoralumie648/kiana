# W17-S1 执行结果

`kiana-export` 的四项整改已实现。格式检查、严格 Clippy 和 103 项测试通过。全仓架构验收在执行期间有一轮通过，复跑时由范围外的 `kiana-tools` ratchet 限额报错。下游还有一处旧 `ExportOptions` 结构体字面量需要迁移，位置见下文。

## 实现与回归覆盖

| 整改项 | 实现与验证 |
| --- | --- |
| EXP-001 | 所有主题样式颜色经过十六进制或指定颜色函数白名单，语法非法或不安全的值回退到派生色。内置 HTML 模板设置 `no-referrer` 和任务要求的 CSP。Markdown 与工具预渲染片段在惰性模板中解析，再按各自的 DOM 白名单重建。链接按协议过滤并使用 `target="_blank" rel="noopener noreferrer"`，工具片段保留安全的 ANSI 行和受限内联样式。测试覆盖样式注入、`url(...)`、回退色、安全响应策略和查看器净化入口。 |
| EXP-002 | CSS 和 HTML 分别在原模板上做单遍字面量拼接。插入文本中的占位符和美元符号原样保留。内联脚本转义大小写混合的 `</script` 和 `<!--`，会话载荷使用 base64。回归测试验证消息解码后的精确内容、脚本标签数量、成本美元前缀及 vendored 正则。四个 HTML SHA-256 夹具和查看器资产基线更新为 Kiana Native 产物，原 JSON 载荷夹具继续通过。 |
| EXP-003 | `ExportOptions` 新增 `redact`、`include_system_prompt`、`include_tools` 和 `strip_images`，默认分别为 `Off`、`true`、`true` 和 `false`。`Secrets` 复用 `kiana-core` 的规则，并补充短令牌和键值检测，覆盖 PEM 私钥、API Key、GitHub/AWS 密钥、Bearer 和密码。遍历会话副本中的嵌套字段、工具参数与提示。工具渲染先使用处理过的条目，再扫描生成的片段。`FullSanitize` 另以 `~` 遮蔽 `header.cwd` 的家目录前缀。裁剪测试验证会话父子关系仍可追踪。 |
| EXP-005 | 增加 `ExportFormat::{Html, Markdown, PlainText}`、`export_session`、`export_from_file_with_format`、`export_to_markdown` 和 `export_to_plain_text`，保留原 HTML 和文件导出函数签名，并提供 `export_to_html` 别名。Markdown 与纯文本包含可读预览和完整 JSON 载荷，测试覆盖消息字面量、未知字段和实时／离线导出一致性。离线入口以只读句柄读取会话，在内存迁移历史格式，并在截断输出前比较文件身份。带旧 mtime 且末尾无换行的 v1 测试验证原文件内容和 mtime 不变、未生成迁移备份，并覆盖目标与原文件或其硬链接相同的情形。 |

## 指定验收命令

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-export -- --check` | 0 | 通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-export --all-targets -- -D warnings` | 0 | 通过，零告警 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-export --test-threads 4` | 0 | 103 项通过，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 最后一次运行中全仓 serde 通过。ratchet 的报项均在 `crates/kiana-tools`。 |

验收初跑中 Nextest 退出 100，原因是四份待更新的整页哈希和一条转义测试期望漏写 `>`。更新后全量通过，运行 ID 为 `8f8be3bd-e6f7-4708-8032-fe48ec37204a`。架构检查较早一次退出 0，扫描 1,966 个文件。最后一次退出 1，扫描 1,978 个文件。在同一架构脚本中仅对 `kiana-export` 的 16 个生产源文件运行相同检查，两项均通过。

**最后一次全仓 ratchet 报项**

| `crates/kiana-tools/src/` 下的文件 | 实测 / 限额 |
| --- | --- |
| `bash.rs` | 最长函数 346 / 336 |
| `edit.rs` | 生产行数 802 / 799，最长函数 278 / 275 |
| `read/text.rs` | 最长函数 189 / 120 |
| `write.rs` | 最长函数 124 / 120 |

## 兼容性与验证范围

- [kiana-session 的现有调用](../../../crates/kiana-session/src/agent_session/navigation.rs#L365)逐一列出了 `ExportOptions` 的旧字段。Rust 结构体新增公开字段后，该处需补 `..Default::default()`。已经使用 `Default`、构造函数或结构体更新语法的调用可继续使用原默认值。以相同的旧式字面量直接编译确认报错 `E0063`。另一次 `cargo check -p kiana-session --lib` 退出 101，编译停在 `kiana-tools` 的模块与函数解析错误处。两处均位于任务允许范围外。
- Node 语法检查和 JSDOM 查看器验证通过，覆盖安全链接、Markdown、ANSI 样式和 CJK 渲染。Firefox 在当前沙箱未能启动，浏览器对 CSP 和 Referrer Policy 的实际执行未验证。Windows 文件身份判断通过独立目标的 Rust 编译检查，Windows 运行时未验证。
- 脱敏按已知凭据模式匹配。CLI 和其他现有调用仍默认使用 `Off`。本次编辑范围为 `crates/kiana-export/**` 与本报告。
