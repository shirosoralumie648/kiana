//! 识别用户明确说“记住”的请求、助手声称已记住的短语以及疑似密钥内容（#289）。
//!
//! 纯函数、不读环境也不写盘；分类器供宿主直接保存、TUI 上下文判定共用。

/// 明说要记下来的词。整句话就是这件事时，由程序直接保存，不用问模型。
const REMEMBER: &[&str] = &[
    "帮我记一下",
    "帮我记住",
    "帮忙记住",
    "请帮我记",
    "帮我记",
    "请记一下",
    "记一下",
    "请记住",
    "请记",
    "记一条",
    "加个记忆",
    "存进记忆",
    "存到记忆里",
    "存到记忆",
    "记入记忆",
    "写进记忆",
    "记到记忆里",
    "保存到记忆",
    "牢记",
    "谨记",
    "记住",
    "记好",
    "别忘了",
    "不要忘记",
    "不能忘",
    "不准忘",
];

/// “记”前面可以有的话；再长就是在说别的事，顺带提到“记住”。
const LEADS: &[&str] = &[
    "",
    "好",
    "好的",
    "对了",
    "另外",
    "还有",
    "把这个",
    "把这条",
    "把下面这条",
    "请把这个",
    "请把这条",
];

/// 以后一直要遵守的规矩。也可能是在回答模型刚问的话或提新要求，所以保存以后照常发给模型。
const STANDING: &[&str] = &[
    "从今往后",
    "以后不要",
    "以后别",
    "以后都",
    "以后要",
    "以后请",
    "以后按",
    "以后提交",
    "以后不再",
    "下次不要",
    "下次别",
    "下次要",
    "下次请",
    "往后这个",
    "往后都",
    "往后要",
    "今后",
    "统一用",
    "默认用",
    "一直用",
    "始终用",
    "每次都要",
    "一律",
    "永远不要",
    "永远别",
    "永远用",
    "请不要再",
    "不要再",
    "不准再",
    "禁止再",
    "别再",
];

/// 明确否定记忆的短语：出现即不算“要求记住”。
const NEGATIONS: &[&str] = &[
    "别记住",
    "不要记住",
    "不用记",
    "不必记",
    "无需记",
    "不需要记",
    "别记",
    "不要记",
    "不用保存到记忆",
    "别保存",
    "不要保存",
    "忘掉",
    "忘记这条",
];

/// 疑问/教学句式：在讨论“记住”这个概念，而不是下指令。
const QUESTION_HINTS: &[&str] = &["怎么", "为什么", "为何", "如何", "是不是", "吗", "？", "?"];

/// 除了记事还要做别的事：整句都得交给模型。
const MORE_WORK: &[&str] = &[
    "\n", "然后", "顺便", "接着", "帮我", "帮忙", "请把", "现在", "另外", "先把", "再把", "；", ";",
];

const MAX_BODY_CHARS: usize = 160;

/// 用户要记下来的一条内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryRequest {
    pub body: String,
    /// 整句话就是让程序记事，不需要模型再做什么。
    pub only: bool,
}

/// 判断用户这句话是不是要记进长期记忆。
///
/// 拿不准时返回 `None`：话照常发给模型，模型也能用 `memory` 工具保存。
pub fn classify_memory_request(text: &str) -> Option<MemoryRequest> {
    let text = text.trim();
    if text.starts_with('/')
        || NEGATIONS
            .iter()
            .chain(QUESTION_HINTS)
            .any(|word| text.contains(word))
    {
        return None;
    }
    let request = explicit(text).or_else(|| standing(text))?;
    let length = request.body.chars().count();
    (2..=MAX_BODY_CHARS).contains(&length).then_some(request)
}

fn explicit(text: &str) -> Option<MemoryRequest> {
    let (at, word) = REMEMBER
        .iter()
        .filter_map(|word| text.find(word).map(|at| (at, *word)))
        .min_by_key(|(at, word)| (*at, usize::MAX - word.len()))?;
    let lead = text[..at].trim_end_matches(is_separator);
    let rest = &text[at + word.len()..];
    // “请记录日志”“记住用户上次选的语言”是在说要写的功能。
    if !LEADS.contains(&lead) || rest.starts_with('录') || rest.starts_with("用户") {
        return None;
    }
    let body = clean_body(rest.strip_prefix('得').unwrap_or(rest));
    (!MORE_WORK.iter().any(|word| body.contains(word))).then(|| MemoryRequest {
        body: body.to_owned(),
        only: true,
    })
}

fn standing(text: &str) -> Option<MemoryRequest> {
    let body = clean_body(text);
    // “别再改了”说的是手上这件事；带逗号的多半还交代了别的。
    if !STANDING.iter().any(|word| body.starts_with(word))
        || body.ends_with('了')
        || body.contains(['，', ',', '。', '；', ';', '\n'])
    {
        return None;
    }
    // 连同“以后不要”“别再”一起存，否则意思会反过来。
    Some(MemoryRequest {
        body: body.to_owned(),
        only: false,
    })
}

fn is_separator(character: char) -> bool {
    character.is_whitespace() || matches!(character, '：' | ':' | '，' | ',' | '。')
}

fn clean_body(text: &str) -> &str {
    text.trim_start_matches(|character| {
        is_separator(character) || matches!(character, '“' | '"' | '「')
    })
    .trim_end_matches(['”', '"', '」', '。', '！', '!'])
    .trim()
}

/// 助手是否声称“已记住”。只匹配精确短语，不匹配普通“记住”二字。
pub fn claims_memory_saved(text: &str) -> bool {
    ["已记住", "我记住了", "已经记住"]
        .iter()
        .any(|phrase| text.contains(phrase))
}

/// 是否包含疑似密钥、密码、token 或私钥（命中则拒绝写入记忆）。
pub fn contains_secret(text: &str) -> bool {
    if kiana_memory::redact_secrets(text).text != text {
        return true;
    }
    if text.contains("-----BEGIN") && text.contains("PRIVATE KEY") {
        return true;
    }
    let lower = text.to_lowercase();
    for key in [
        "password",
        "passwd",
        "pwd",
        "密码",
        "api_key",
        "apikey",
        "access_token",
        "auth_token",
        "secret_key",
        "client_secret",
    ] {
        let mut from = 0;
        while let Some(found) = lower[from..].find(key) {
            let start = from + found + key.len();
            let after = lower[start..].trim_start();
            if let Some(value) = after
                .strip_prefix('=')
                .or_else(|| after.strip_prefix("："))
                .or_else(|| after.strip_prefix(':'))
            {
                let value = value.trim_start().trim_matches(|c| c == '"' || c == '\'');
                let first = value.split_whitespace().next().unwrap_or("");
                if looks_like_secret_value(first) {
                    return true;
                }
            }
            from = start;
        }
    }
    false
}

fn looks_like_secret_value(value: &str) -> bool {
    if value.len() < 6 {
        return false;
    }
    if value.starts_with('<') || value.starts_with("your_") || value.starts_with("${") {
        return false;
    }
    if matches!(
        value,
        "true" | "false" | "null" | "none" | "nil" | "password" | "changeme"
    ) {
        return false;
    }
    value.chars().any(|c| c.is_ascii_alphanumeric())
}

/// 给显式保存生成单行短名称（不超过 40 字）。
pub fn memory_title(body: &str) -> String {
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = flat.chars().take(36).collect();
    if short.is_empty() {
        "用户偏好".to_string()
    } else {
        short
    }
}

#[cfg(test)]
mod tests;
