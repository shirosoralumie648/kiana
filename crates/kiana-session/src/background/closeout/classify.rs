//! 后台命令扣费来源分类。

use super::ChargeSource;
use crate::background::journal::BackgroundTaskRecord;

const EXTERNAL_CREDENTIAL_ENV_MARKERS: &[&str] = &[
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "OPENROUTER_API_KEY",
    "DEEPSEEK_API_KEY",
    "MISTRAL_API_KEY",
    "COHERE_API_KEY",
    "GROQ_API_KEY",
    "XAI_API_KEY",
];

const EXTERNAL_MODEL_CLIS: &[&str] = &[
    "claude",
    "codex",
    "opencode",
    "gemini",
    "aider",
    "sgpt",
    "llm",
    "cursor-agent",
    "amp",
    "goose",
    "qwen",
];

/// 根据命令行文本判断扣费来源。保守默认 `Unknown`。
pub fn classify_command(command: &str) -> ChargeSource {
    if tokens(command).iter().any(|token| {
        EXTERNAL_CREDENTIAL_ENV_MARKERS
            .iter()
            .any(|marker| token.contains(marker))
            || (token.contains("_API_KEY") && token.contains('='))
    }) {
        return ChargeSource::ExternalCredentials;
    }
    // `npm run dev & codex exec …` 里每一段都会运行：有一段花钱就算花钱，
    // 每一段都确定只在本机跑，才说不花钱。
    let command = command.replace("&>", ">").replace(">&", ">");
    let mut sources = command
        .split([';', '|', '&', '(', ')', '`', '\n'])
        .filter(|segment| !segment.trim().is_empty())
        .map(classify_segment)
        .collect::<Vec<_>>();
    sources.dedup();
    match sources.as_slice() {
        // A preview command may execute project code or contact an API. Its
        // name is useful for stop behavior, but does not prove zero charges.
        [ChargeSource::LocalOnly] => ChargeSource::Unknown,
        [only] => *only,
        _ if sources.contains(&ChargeSource::ExternalCredentials) => {
            ChargeSource::ExternalCredentials
        }
        _ => ChargeSource::Unknown,
    }
}

pub(crate) fn looks_like_preview(command: &str) -> bool {
    let command = command.replace("&>", ">").replace(">&", ">");
    let parts: Vec<_> = command
        .split([';', '|', '&', '(', ')', '`', '\n'])
        .filter(|part| !part.trim().is_empty())
        .collect();
    !parts.is_empty()
        && parts
            .iter()
            .all(|part| classify_segment(part) == ChargeSource::LocalOnly)
}

fn tokens(command: &str) -> Vec<String> {
    command
        .split(|c: char| {
            c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>' | '`')
        })
        .map(|token| token.trim_matches(|c| c == '\'' || c == '"').to_string())
        .filter(|token| !token.is_empty())
        .collect()
}

/// 只含一条命令的片段。
fn classify_segment(segment: &str) -> ChargeSource {
    let tokens = tokens(segment);
    let mut index = 0;
    while index < tokens.len() && is_env_assignment(&tokens[index]) {
        index += 1;
    }
    if tokens.get(index).map(String::as_str) == Some("env") {
        index += 1;
        while index < tokens.len() && is_env_assignment(&tokens[index]) {
            index += 1;
        }
    }
    if tokens.get(index).map(String::as_str) == Some("sudo") {
        index += 1;
    }
    let Some(executable) = tokens.get(index) else {
        return ChargeSource::Unknown;
    };
    let base = executable
        .rsplit('/')
        .next()
        .unwrap_or(executable)
        .to_ascii_lowercase();
    let args: Vec<String> = tokens[index + 1..]
        .iter()
        .map(|token| token.to_ascii_lowercase())
        .collect();
    if EXTERNAL_MODEL_CLIS.contains(&base.as_str()) {
        return ChargeSource::ExternalCredentials;
    }
    let via_runner = matches!(base.as_str(), "npx" | "bunx")
        || (base == "pnpm" && args.first().map(String::as_str) == Some("dlx"));
    if via_runner && let Some(package) = args.iter().find(|arg| !arg.starts_with('-')) {
        let package = package.rsplit('/').next().unwrap_or(package);
        if EXTERNAL_MODEL_CLIS.contains(&package) {
            return ChargeSource::ExternalCredentials;
        }
    }
    if is_local_preview_command(&base, &args) {
        return ChargeSource::LocalOnly;
    }
    ChargeSource::Unknown
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_local_preview_command(base: &str, args: &[String]) -> bool {
    let first = args.first().map(String::as_str);
    match base {
        "npm" | "pnpm" | "yarn" | "bun" => {
            let script = if matches!(first, Some("run" | "run-script")) {
                args.get(1).map(String::as_str)
            } else {
                first
            };
            matches!(script, Some("dev" | "start" | "preview" | "serve"))
        }
        "next" | "nuxt" | "astro" | "remix" => {
            matches!(first, Some("dev" | "start" | "preview" | "serve"))
        }
        "ng" | "webpack" | "rails" => matches!(first, Some("serve" | "server" | "start")),
        "hugo" => matches!(first, Some("server" | "serve")),
        "jekyll" | "mkdocs" => matches!(first, Some("serve" | "server")),
        "docusaurus" => matches!(first, Some("start" | "serve")),
        "uvicorn" | "gunicorn" | "http-server" | "serve" | "live-server" | "vite" | "parcel"
        | "snowpack" => true,
        "python" | "python3" | "py" => {
            if args.iter().any(|arg| arg == "-m") {
                args.iter().any(|arg| {
                    matches!(
                        arg.as_str(),
                        "http.server" | "uvicorn" | "fastapi" | "flask"
                    )
                })
            } else {
                args.iter().any(|arg| arg.ends_with("manage.py"))
                    && args.iter().any(|arg| arg == "runserver")
            }
        }
        "flask" => matches!(first, Some("run")),
        "fastapi" => matches!(first, Some("dev" | "run")),
        "django-admin" => matches!(first, Some("runserver")),
        "manage.py" => matches!(first, Some("runserver")),
        "bundle" => {
            args.iter().any(|arg| arg == "rails")
                && args.iter().any(|arg| arg == "server" || arg == "s")
        }
        "php" => {
            args.iter().any(|arg| arg == "-s")
                || (args.iter().any(|arg| arg == "artisan")
                    && args.iter().any(|arg| arg == "serve"))
        }
        _ => false,
    }
}

/// 根据 `BackgroundTaskSpec` 的字段推断扣费来源。
pub(crate) fn infer_spec_charge_source(
    tool: &str,
    description: Option<&str>,
    work_backed: bool,
) -> ChargeSource {
    if work_backed {
        ChargeSource::WorkBudget
    } else if matches!(tool, "agent" | "subagent") {
        ChargeSource::MeteredChannel
    } else if tool == "bash" {
        classify_command(description.unwrap_or_default())
    } else {
        ChargeSource::Unknown
    }
}

/// 从持久化记录推断扣费来源（内存 side table 缺失时使用）。
pub(crate) fn infer_record_charge_source(record: &BackgroundTaskRecord) -> ChargeSource {
    if record.work_backed {
        return ChargeSource::WorkBudget;
    }
    match record.tool.as_str() {
        "agent" | "subagent" => ChargeSource::MeteredChannel,
        "bash" => classify_command(record.description.as_deref().unwrap_or_default()),
        _ => ChargeSource::Unknown,
    }
}
