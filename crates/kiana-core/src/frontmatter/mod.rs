//! utils/frontmatter.ts + 一个最小 YAML 1.2 子集解析器。
//!
//! TS: `packages/coding-agent/src/utils/frontmatter.ts`（40 行，使用 npm `yaml` 2.9.0）。
//!
//! ```ts
//! const normalizeNewlines = (value) => value.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
//! const extractFrontmatter = (content) => { ... };
//! export const parseFrontmatter = (content) => { ... };
//! export const stripFrontmatter = (content) => parseFrontmatter(content).body;
//! ```
//!
//! ## 提取规则（逐字）
//!
//! 1. 先 `stripBom`（[`crate::text::strip_bom`]），再把 `\r\n`、`\r` 归一为 `\n`；
//! 2. 不以 `---` 开头 → `{ frontmatter: {}, body: normalized }`；
//! 3. `endIndex = normalized.indexOf("\n---", 3)`，找不到 → 同上；
//! 4. `yamlString = normalized.slice(4, endIndex)`（**跳过开头的 `---\n`**）；
//!    `body = normalized.slice(endIndex + 4).trim()`（跳过 `\n---`，再 trim 两端空白）；
//! 5. `yamlString` falsy（`null` 或空串）→ `{}`；否则解析 YAML；
//!    `parse` 返回 `null`（空文档）→ `{}`。
//!
//! ## 与 TS 的接口差异（必要偏差）
//!
//! TS 的 `parseFrontmatter` 在 YAML 语法错误时 **throw**，调用方（`skills.ts` /
//! `prompt-templates.ts`）把它转成诊断消息。Rust 无法抛出，因此本模块返回
//! `Result<_, FrontmatterError>`；`FrontmatterError` 的 `Display` 逐字等于 TS
//! `error.message`（含 ` at line L, column C:` 与插入符上下文），
//! `strip_frontmatter` 同样返回 `Result`（TS 里它也会 throw）。
//!
//! ## 内置 YAML 子集
//!
//! workspace 没有 pin 任何 YAML crate（`docs/wiki/reference/spec/ca-cli.md` §8.2 第 13 条、`docs/wiki/reference/ARCHITECTURE.md`
//! §7.0），因此这里实现 `yaml` 包在本项目里实际用到的 YAML 1.2 子集：
//!
//! - block mapping / block sequence（含 `- key: value` 紧凑映射、同缩进序列）；
//! - flow sequence / flow map（`[a, b]`、`{a: 1}`、`[a: b]` 单对映射、尾随逗号）；
//! - 单/双引号标量（含跨行折叠、`''`、`\n`/`\xXX`/`\uXXXX`/`\UXXXXXXXX` 等转义）；
//! - `|` / `>` 块标量（chomping `+`/`-`、显式缩进指示符、tab 内容、根节点内容缩进 0、
//!   尾部空行与 EOF 换行的精确语义，逐行复刻 `resolveBlockScalar`）；
//! - 注释、空文档 → `{}`、多行 plain scalar 折叠与 `---`/`...` 文档标记；
//! - `&anchor` / `*alias`（未定义别名在组合成功后才报 yaml 的 “Unresolved alias” 错误）、
//!   `!tag` / `!!str` / `!!int` / `!!float` / `!!bool` / `!!null` / `!!binary` /
//!   `!!timestamp` 显式 tag（未知 tag 退化为字符串；`<<:` 在 core schema 里是普通键）；
//! - YAML 1.2 core schema 的标量解析（`yes`/`on` 保持字符串、`0o`/`0x`、`.inf`/`.nan`、
//!   布尔三写法、`null`/`~`）；
//! - 重复键按 YAML 值身份判重（`null` 与 `""`、`1` 与 `"1"` 不同；`1` 与 `1.0` 相同；
//!   `NaN` 永不相等），键按 JS 规则字符串化（`null`/`~` → `""`、`.inf` → `"Infinity"`）。
//!
//! 错误消息逐字复刻 `yaml` 的 `prettifyError`：`at line L, column C`（列按 UTF-16 code
//! unit，与 JS `string.length` 一致）、必要时附带上一行、插入符按 yaml 的 token 范围下划线，
//! 以及 `yaml` 特有的错误文案（`Missing , or : between flow … items`、
//! `Implicit keys need to be on a single line`、`Source contains multiple documents…` 等）。
//!
//! ## 已知偏差
//!
//! - 非 mapping 的 YAML 文档（标量/序列）在 TS 里会成为 `frontmatter` 本体；Rust 的
//!   `ParsedFrontmatter.frontmatter` 是 `Map`，因此退化为空 map（下游只按字段读，等价）。
//!   `---\n- foo: 1\n---`、`---\n!: v\n---`（yaml 把 `!:` 整体当 tag，得到根标量）等
//!   文档因此在 Rust 侧得到空 map。
//! - `.inf`/`.nan` 与溢出浮点（`1e400`）的**值**在 JS 是 `Infinity`/`NaN`；`serde_json`
//!   无法表示，落为 `null`；作为 mapping **键**时仍按 JS 规则字符串化为
//!   `"Infinity"`/`"-Infinity"`/`"NaN"`。
//! - block 的显式 `? key`（`? a\n: 1`、`? [1, 2]\n: v`、`? |\n  text\n: v`）、flow 的
//!   `? key`（`{? k}`、`[? a]` → `[{"a": null}]`、`[?]` → `[{"": null}]`）都已支持；
//!   `!!pairs`、flow 集合 key（`[1]: v` → `"[ 1 ]"`）、key 上的 anchor
//!   （`&x a: 1` 后 `*x` → `"a"`）也已复刻。
//! - 大整数（`2^63`、`2^63-1`）在 JS 里是同一个 Number（double）：作为 mapping 键时
//!   文本由 [`kiana_json::js_num::format_js_number`] 生成（`9223372036854776000`）；但值本身
//!   是 `f64`，直接 `serde_json::to_string` 会得到指数形式
//!   （`9.223372036854776e+18`）。需要 TS 文本时用 [`kiana_json::js_object::stringify`]。
//! - 自引用别名（`a: &x [*x]`、`a: &x\n  b: *x`）在 TS 里解析成**循环对象**；
//!   `serde_json::Value` 是树，无法表示循环，这里报
//!   `Unresolved alias (the anchor must be set before the alias): x`（不会 panic）。
//! - 孤立代理项（`\ud800`，或 `---😀\n---` 这类按 UTF-16 切出来的单独低代理项）无法用
//!   Rust 字符串表示：替换为 `U+FFFD` 或退化为空 map。合法的代理对转义
//!   （`😀`）会正确合并为星平面字符。
//! - 病态/边角输入的值或文案可能不同（双方通常都报错）：flow 里的 `- ` 块序列
//!   （`a: [- 1\n  ]` 在 yaml 里是 `Implicit keys of flow sequence pairs…`）、
//!   空 alias 键（`*: v` 在 yaml 里是 `Implicit map keys need to be followed by map
//!   values`）、flow 中 `1 'v': 2` 的 `BLOCK_IN_FLOW` 插入符跨度、block scalar 去缩进后
//!   紧跟的跨行隐式键、`%YAML` 指令、注释/空行夹在值与错误位置之间时的
//!   `at line/column`、嵌套块集合的 `All mapping items must start at the same column`
//!   列号。
//! - 错误发生在跨行 quoted scalar **之前**时，yaml 的错误恢复会跳过该 scalar token，
//!   而它的 lineCounter 不记录被跳过 token 内部的换行，于是错误片段会把该 scalar 的
//!   续行一起打印出来；Rust 按物理行显示（输入本身非法，只有片段文本不同）。
//! - JS 对象的整数键排序（数组下标键按数值升序排在最前）已实现；`null` 键 → `""`
//!   （`yaml` 包的怪异行为）也已复刻。
//! - 合法文档的值与错误消息已用 281 条 `yaml` 2.9.0 黄金语料锁定（见
//!   `tests/fixtures/yaml_corpus.json`）。
//!
//! ## 在系统中的位置
//!
//! 调用方通过 [`parse_frontmatter`] / [`strip_frontmatter`] 进入本模块
//! （返回类型是 [`ParsedFrontmatter`] / [`FrontmatterError`]）：
//!
//! - `kiana-resources` 的技能发现（`skills/discover.rs`）与 prompt 模板加载
//!   （`prompts/mod.rs`）把 `Err` 转成文件级诊断；技能发现只对 `SKILL.md`
//!   （`basename == "SKILL.md"`）上报 YAML 错误，其它散装 `.md` 静默跳过；
//! - `kiana-session` 的技能展开（`agent_session.rs`）用 `strip_frontmatter` 取正文，
//!   `Err` 时上报 `skill_expansion` 错误并原样返回未展开的命令文本；
//! - `kiana-extensions` 的 `virtual_modules.rs` 把本模块暴露成 JS 函数
//!   `parseFrontmatter`，`Err` 时以 `error.to_string()` 抛 JS 异常；
//! - `kiana-coding-agent` 的 `sdk_exports.rs` 以 `parseFrontmatter` /
//!   `stripFrontmatter` 的名字重导出这两个函数。
//!
//! ## 实现结构与流程
//!
//! 1. `extract_frontmatter`：剥 BOM、归一换行，再在 UTF-16 空间按 TS 的
//!    `indexOf("\n---", 3)` / `slice` 语义切出 YAML 文本与 body（见上方提取规则）；
//! 2. `parse_yaml`：创建一次性的 `Parser` 解析单个文档，成功后再检查被推迟的
//!    未定义别名错误（yaml 在 `toJS()` 阶段才解析别名）；
//! 3. `Parser`：手写递归下降。`chars: Vec<char>` 支持随机访问与 `state`/`restore`
//!    回滚（块映射的隐式 key 需要先试读再回退），`lines` 保留原始行文本供错误片段
//!    使用；`anchors`、`last_*`、`pending_key_start` 等字段记录跨 token 的上下文
//!    （逐字段含义见结构体注释）；
//! 4. 标量按 YAML 1.2 core schema 解析（`resolve_plain_scalar`）；映射键额外保留
//!    YAML 值身份（`KeyId`）用于重复键判定；最后 `js_order_object` 复刻 JS 对象的
//!    整数键排序。
//!
//! 除 `LazyLock<Regex>` 的正则缓存外没有全局状态，每次 `parse_frontmatter` 都新建
//! `Parser`。`Parser` 的 `Clone` 只用于 tab 缩进的无副作用探测
//! （`line_starts_block_collection`），克隆体上的改动全部丢弃。
//!
//! ## 使用注意
//!
//! - 只接受**单文档** YAML：出现第二个 `---`（即使其后没有内容），或 `...` 之后
//!   还有内容时，报 `Source contains multiple documents...`（与 `yaml.parse` 一致）；
//! - `body` 只在找到闭合的 `\n---` 时按 JS `trim` 去两端空白；没有 frontmatter
//!   或没有结束标记时，`body` 是剥 BOM、归一换行后的原文（保留首尾空白）；
//! - `line()` / `column()` 是 1-based，列按 UTF-16 code unit 计；未定义别名错误
//!   没有位置信息，二者均为 0；
//! - 带位置的错误消息已含 `at line L, column C` 与插入符片段；现有调用方均直接
//!   `to_string()` 使用，拼进更高层消息时不要再重复加位置；
//! - 错误文案与解析结果是对外契约：`tests/frontmatter.rs` 逐条断言具体的值与消息，
//!   `tests/fixtures/yaml_corpus.json` 的黄金用例由 `golden_tests` 比对；改解析
//!   行为后必须重新核对这两处（语料由 `yaml` 2.9.0 生成，代表 TS 侧行为）。

use serde_json::{Map, Value};

use crate::text::strip_bom;

mod error;
mod keys;
mod parser;
mod scalar;
mod tagged_scalar;

use parser::parse_yaml;

/// TS: `parseFrontmatter` 的返回类型（`{ frontmatter: T; body: string }`）。
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedFrontmatter {
    /// YAML 文档的根映射。没有 frontmatter、YAML 为空文档，或根节点不是 mapping
    /// （标量/序列）时为空 map（后者的 TS 差异见模块文档“已知偏差”）。
    pub frontmatter: Map<String, Value>,
    /// 去掉 frontmatter 后的正文，换行已归一为 `\n`。
    ///
    /// 找到闭合的 `\n---` 时按 JS `trim` 去两端空白；没有 frontmatter 或没有结束
    /// 标记时是剥 BOM、归一换行后的原文，**不**去空白（见模块文档“使用注意”）。
    pub body: String,
}

/// 内部错误类别（用于解析器在调用方转换为 yaml 的不同错误文案）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ErrorKind {
    Positioned,
    NestedMapping,
}

/// YAML 语法错误。
///
/// `Display` 逐字等于 TS `error.message`（`yaml` 包的完整消息，含 `at line L, column C:`
/// 与插入符上下文）。例外是未定义别名：它来自 `toJS()` 阶段，消息里没有位置与
/// 插入符，`line()`/`column()` 返回 0。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontmatterError {
    message: String,
    line: usize,
    column: usize,
    kind: ErrorKind,
}

impl FrontmatterError {
    /// 消息文本（当前稳定契约，改动需同步测试）。
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 1-based 行号。
    pub fn line(&self) -> usize {
        self.line
    }

    /// 1-based 列号（按 UTF-16 code unit 计）。
    pub fn column(&self) -> usize {
        self.column
    }

    /// yaml 在 `toJS()` 阶段抛出的别名错误：`ReferenceError` 没有位置信息，
    /// 因此 `line()`/`column()` 为 0。
    fn unresolved_alias(name: &str) -> Self {
        Self {
            message: format!("Unresolved alias (the anchor must be set before the alias): {name}"),
            line: 0,
            column: 0,
            kind: ErrorKind::Positioned,
        }
    }
}

impl std::fmt::Display for FrontmatterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FrontmatterError {}

/// TS: `normalizeNewlines`。
///
/// 先替换 `\r\n` 再替换裸 `\r`，顺序不能反（否则 CRLF 会变成两个换行）。
fn normalize_newlines(value: &str) -> String {
    if !value.contains('\r') {
        return value.to_string();
    }
    value.replace("\r\n", "\n").replace('\r', "\n")
}

/// JS `String.prototype.trim`（含 `﻿`）。
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// 按 JS `String.prototype.trim` 的空白集合裁剪两端（集合见 `is_js_whitespace`）。
fn js_trim(value: &str) -> &str {
    value.trim_matches(is_js_whitespace)
}

/// TS 的私有 `extractFrontmatter`。
///
/// 两项结果：`yaml_string` 是待解析的 YAML 文本（`None` 表示没有 frontmatter 块），
/// `body` 是去掉头部后的正文。
struct ExtractedFrontmatter {
    /// `None`：输入不以 `---` 开头，或找不到结束的 `\n---`。
    yaml_string: Option<String>,
    /// 换行已归一；只有找到结束标记时才按 JS `trim` 去两端空白。
    body: String,
}

/// 定位 `---` 头部并把内容拆成 YAML 文本与 body（TS 的私有 `extractFrontmatter`）。
///
/// 所有查找/切片都在 UTF-16 code unit 空间进行，复刻 JS 的 `indexOf` / `slice`（见
/// 函数内注释）；`slice(4, endIndex)` 若落在代理对中间，Rust 侧用 `from_utf16_lossy`
/// 得到 U+FFFD 而不是 panic。`yaml_string` 为 `None` 时 `body` 是不 trim 的归一化
/// 原文（测试 `returns_body_when_no_frontmatter_present` 锁定此行为）。
fn extract_frontmatter(content: &str) -> ExtractedFrontmatter {
    let normalized = normalize_newlines(&strip_bom(content));

    if !normalized.starts_with("---") {
        return ExtractedFrontmatter {
            yaml_string: None,
            body: normalized,
        };
    }

    // TS 的 `indexOf` / `slice` 都按 UTF-16 code unit 计索引；按字节切片会在
    // `---` 后紧跟非 ASCII 字符时切进多字节序列（JS 不会 panic）。这里逐字复刻
    // JS 语义：在 UTF-16 空间查找 `"\n---"`，再按 UTF-16 切片。
    let units: Vec<u16> = normalized.encode_utf16().collect();
    let mut end_index = None;
    let mut index = 3usize;
    while index + 4 <= units.len() {
        if units[index] == u16::from(b'\n')
            && units[index + 1] == u16::from(b'-')
            && units[index + 2] == u16::from(b'-')
            && units[index + 3] == u16::from(b'-')
        {
            end_index = Some(index);
            break;
        }
        index += 1;
    }
    let Some(end_index) = end_index else {
        return ExtractedFrontmatter {
            yaml_string: None,
            body: normalized,
        };
    };

    // `slice(4, endIndex)` 可能从代理对中间开始（TS 得到孤立低代理项）；Rust 的
    // String 无法表示孤立代理项，`from_utf16_lossy` 将其替换为 U+FFFD。
    let yaml_string = if 4 <= end_index {
        String::from_utf16_lossy(&units[4..end_index])
    } else {
        String::new()
    };
    let body = js_trim(&String::from_utf16_lossy(&units[end_index + 4..])).to_string();

    ExtractedFrontmatter {
        yaml_string: Some(yaml_string),
        body,
    }
}

/// TS: `parseFrontmatter(content)`。
///
/// YAML 语法错误返回 [`FrontmatterError`]（TS 里是 throw）。`yamlString` 为空/空文档时
/// `frontmatter` 是空 map。
///
/// 流程：`extract_frontmatter` 切出 YAML 文本与 body → YAML 文本缺失/为空时不解析
/// YAML，直接返回空 map 与已切好的正文 → `parse_yaml` 解析 → 根节点不是 mapping
/// 时退化为空 map。
///
/// # Errors
///
/// 语法错误（重复键、未闭合 flow 集合、单文档模式下出现第二个文档、未定义别名、
/// 非法转义等）返回 [`FrontmatterError`]。它的 `Display` 已是完整的 TS 错误消息
/// （带位置的错误含 `at line/column` 与插入符片段，未定义别名只有消息本身），
/// 调用方直接转成诊断或 JS 异常即可。
pub fn parse_frontmatter(content: &str) -> Result<ParsedFrontmatter, FrontmatterError> {
    let extracted = extract_frontmatter(content);
    let Some(yaml_string) = extracted.yaml_string else {
        return Ok(ParsedFrontmatter {
            frontmatter: Map::new(),
            body: extracted.body,
        });
    };
    if yaml_string.is_empty() {
        return Ok(ParsedFrontmatter {
            frontmatter: Map::new(),
            body: extracted.body,
        });
    }

    let parsed = parse_yaml(&yaml_string)?;
    let frontmatter = match parsed {
        Value::Object(map) => map,
        // TS 会把标量/序列原样作为 frontmatter；下游只按字段读取，等价于空 map（见模块文档）。
        _ => Map::new(),
    };
    Ok(ParsedFrontmatter {
        frontmatter,
        body: extracted.body,
    })
}

/// TS: `stripFrontmatter(content)` —— `parseFrontmatter(content).body`（YAML 错误时返回 `Err`）。
///
/// 只需要正文的调用方（如技能展开）用它；它内部完整执行一次 [`parse_frontmatter`]，
/// 同时需要头部字段时直接读 `ParsedFrontmatter::body`，不要解析两遍。
///
/// # Errors
///
/// 与 [`parse_frontmatter`] 相同；YAML 错误时没有 body 可返回（TS 同样会 throw）。
pub fn strip_frontmatter(content: &str) -> Result<String, FrontmatterError> {
    Ok(parse_frontmatter(content)?.body)
}

#[cfg(test)]
#[path = "tests.rs"]
mod golden_tests;
