//! `kiana import` 的参数解析与帮助文本。

use super::types::{ScopeArg, TOOL_ORDER, Tool};

#[derive(Clone, Debug)]
pub struct CliArgs {
    pub from: Vec<Tool>,
    pub scope: ScopeArg,
    pub project: Option<String>,
    pub select: Vec<String>,
    pub skip: Vec<String>,
    pub dry_run: bool,
    pub apply: bool,
    pub json: bool,
    pub undo: bool,
    pub undo_all: bool,
    pub help: bool,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            from: TOOL_ORDER.to_vec(),
            scope: ScopeArg::All,
            project: None,
            select: Vec::new(),
            skip: Vec::new(),
            dry_run: false,
            apply: false,
            json: false,
            undo: false,
            undo_all: false,
            help: false,
        }
    }
}

pub fn parse_args(args: &[String]) -> Result<CliArgs, String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(CliArgs {
            help: true,
            ..CliArgs::default()
        });
    }
    let mut parsed = CliArgs::default();
    let mut from_values: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let (name, inline) = split_option(arg);
        match name {
            "--from" => {
                let value = option_value(args, &mut index, name, inline)?;
                from_values.push(value);
            }
            "--scope" => {
                let value = option_value(args, &mut index, name, inline)?;
                parsed.scope = parse_scope(&value)?;
            }
            "--project" => {
                let value = option_value(args, &mut index, name, inline)?;
                if value.is_empty() {
                    return Err("--project 需要目录路径".to_string());
                }
                parsed.project = Some(value);
            }
            "--select" => {
                let value = option_value(args, &mut index, name, inline)?;
                if value.is_empty() {
                    return Err("--select 需要 item id".to_string());
                }
                parsed.select.push(value);
            }
            "--skip" => {
                let value = option_value(args, &mut index, name, inline)?;
                if value.is_empty() {
                    return Err("--skip 需要 item id".to_string());
                }
                parsed.skip.push(value);
            }
            "--dry-run" => {
                reject_inline(name, inline)?;
                parsed.dry_run = true;
            }
            "--apply" => {
                reject_inline(name, inline)?;
                parsed.apply = true;
            }
            "--json" => {
                reject_inline(name, inline)?;
                parsed.json = true;
            }
            "--undo" => {
                reject_inline(name, inline)?;
                parsed.undo = true;
            }
            "--undo-all" => {
                reject_inline(name, inline)?;
                parsed.undo_all = true;
            }
            other if other.starts_with('-') => {
                return Err(format!("未知选项：{other}"));
            }
            other => {
                return Err(format!("未知参数：{other}"));
            }
        }
        index += 1;
    }
    parsed.from = parse_from(&from_values)?;
    validate_conflicts(&parsed)?;
    Ok(parsed)
}

fn split_option(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((name, value)) if name.starts_with("--") => (name, Some(value)),
        _ => (arg, None),
    }
}

fn option_value(
    args: &[String],
    index: &mut usize,
    name: &str,
    inline: Option<&str>,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value.to_string());
    }
    let Some(next) = args.get(*index + 1) else {
        return Err(format!("{name} 缺少参数值"));
    };
    if next.starts_with("--") {
        return Err(format!("{name} 缺少参数值"));
    }
    *index += 1;
    Ok(next.clone())
}

fn reject_inline(name: &str, inline: Option<&str>) -> Result<(), String> {
    if inline.is_some() {
        return Err(format!("{name} 不接受参数值"));
    }
    Ok(())
}

fn parse_scope(value: &str) -> Result<ScopeArg, String> {
    match value {
        "all" => Ok(ScopeArg::All),
        "global" => Ok(ScopeArg::Global),
        "project" => Ok(ScopeArg::Project),
        other => Err(format!(
            "非法的 --scope 值：{other}（可用 all、global、project）"
        )),
    }
}

fn parse_from(values: &[String]) -> Result<Vec<Tool>, String> {
    if values.is_empty() {
        return Ok(TOOL_ORDER.to_vec());
    }
    let mut chosen = Vec::new();
    for value in values {
        if value == "all" {
            return Ok(TOOL_ORDER.to_vec());
        }
        let Some(tool) = Tool::parse(value) else {
            return Err(format!(
                "非法的 --from 值：{value}（可用 claude、claude-desktop、codex、cursor、gemini、all）"
            ));
        };
        if !chosen.contains(&tool) {
            chosen.push(tool);
        }
    }
    Ok(TOOL_ORDER
        .iter()
        .copied()
        .filter(|tool| chosen.contains(tool))
        .collect())
}

fn validate_conflicts(args: &CliArgs) -> Result<(), String> {
    if args.dry_run && args.apply {
        return Err("--dry-run 与 --apply 不能同时使用".to_string());
    }
    if args.undo && args.undo_all {
        return Err("--undo 与 --undo-all 不能同时使用".to_string());
    }
    if (args.undo || args.undo_all)
        && (args.apply || !args.select.is_empty() || !args.skip.is_empty())
    {
        return Err("--undo/--undo-all 不能与 --apply、--select、--skip 同时使用".to_string());
    }
    for id in &args.select {
        if args.skip.contains(id) {
            return Err(format!("同一个 item 不能同时 --select 和 --skip：{id}"));
        }
    }
    Ok(())
}

pub fn help_text() -> &'static str {
    "\
从 Claude Code、Claude Desktop、Codex、Cursor 和 Gemini CLI 导入指令、技能、命令、MCP 连接和设置。

用法：
  kiana import [options]

选项：
  --from <tool>       要扫描的工具：claude、claude-desktop、codex、cursor、gemini、all（可重复，默认 all）
  --scope <scope>     扫描范围：all、global、project（默认 all）
  --project <dir>     项目根目录（默认当前目录）
  --select <id>       额外勾选某个 manifest item（可重复）
  --skip <id>         跳过某个 manifest item（可重复）
  --dry-run           只预览，不写任何文件（不传 --apply 时默认也是预览）
  --apply             应用当前勾选的 item
  --json              输出机器可读的 JSON
  --undo              撤销最近一次导入批次
  --undo-all          按相反顺序撤销所有导入批次
  --help, -h          显示帮助

说明：
  预览按 usable、needsChanges、cannotImport 分类列出所有发现项；默认只勾选 usable 项。
  hooks 只会暂存到 <agentDir>/import/pending-hooks.json 等待审核，不会自动启用。
  密钥不会写入导入结果，需要登录的 MCP 服务器会提示使用 kiana mcp login <server>。
"
}
