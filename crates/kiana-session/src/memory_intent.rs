//! 识别用户明确说“记住”的请求、助手声称已记住的短语以及疑似密钥内容（#289）。
//!
//! 纯函数、不读环境也不写盘；分类器供宿主直接保存、TUI 上下文判定共用。

/// 明确的记忆指令触发词（按从长到短优先匹配，避免只截到“记住”半截）。
const TRIGGERS: &[&str] = &[
    "从今往后",
    "以后都不要",
    "以后不要",
    "下次不要再",
    "不要再",
    "请不要再",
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
    "以后都",
    "以后要",
    "以后请",
    "以后用",
    "以后按",
    "以后提交",
    "下次要",
    "下次请",
    "往后",
    "今后",
    "统一用",
    "默认用",
    "一直用",
    "始终用",
    "每次都",
    "一律",
    "永远",
    "以后别",
    "下次别",
    "别再",
    "别再用",
    "不准再",
    "禁止再",
    "以后不再",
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
const QUESTION_HINTS: &[&str] = &[
    "怎么",
    "为什么",
    "为何",
    "如何",
    "是不是",
    "能不能记住",
    "吗？",
    "吗?",
    "？",
    "?",
];

/// 判断用户这句话是否明确要求把某条事实记入长期记忆，返回要点正文。
pub fn classify_memory_request(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.len() > 2000 {
        return None;
    }
    if NEGATIONS.iter().any(|word| trimmed.contains(word)) {
        return None;
    }
    if ["用来记住", "来记住", "自动记住", "帮助模型记住"]
        .iter()
        .any(|hint| trimmed.contains(hint))
    {
        return None;
    }
    if QUESTION_HINTS.iter().any(|hint| trimmed.contains(hint)) {
        return None;
    }
    let pos = TRIGGERS
        .iter()
        .filter_map(|trigger| trimmed.find(trigger))
        .min();
    let Some(at) = pos else {
        // 只有出现明确记忆指令特征（“记住/以后都/别再”等）时才识别；裸陈述句不在此列。
        return None;
    };
    let matched = TRIGGERS
        .iter()
        .filter(|trigger| trimmed[at..].starts_with(**trigger))
        .max_by_key(|trigger| trigger.len())?;
    let rest = trimmed[at + matched.len()..].trim_start_matches(|ch: char| {
        matches!(ch, '：' | ':' | '，' | ',' | '。' | ' ' | '“' | '"' | '「')
    });
    let body = rest
        .trim_end_matches(|ch: char| matches!(ch, '”' | '"' | '」' | '。' | '！' | '!'))
        .trim();
    let body = if body.is_empty() { trimmed } else { body };
    if body.chars().count() < 2 {
        return None;
    }
    Some(body.chars().take(160).collect())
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
mod tests {
    use super::*;

    #[test]
    fn recognizes_at_least_28_of_30_phrasings_without_false_claims() {
        let cases = [
            "记住：提交信息写英文",
            "请记住以后提交信息都用英文",
            "帮我记一下，这个项目用 pnpm 不用 npm",
            "帮我记住部署前要先跑迁移",
            "记一下，测试环境在 staging-2",
            "请记一下 release 分支不直接推",
            "记一条：代码注释用中文",
            "加个记忆，编辑器用 nvim",
            "把这个存进记忆：日志统一 JSON",
            "存到记忆里：接口前缀是 /api/v2",
            "记入记忆：数据库迁移只前进不回滚",
            "写进记忆：错误信息用英文",
            "牢记主干分支叫 dev",
            "谨记这个仓库不用 rebase",
            "别忘了我们每周三发版",
            "不要忘记预提交钩子会跑 fmt",
            "以后都先跑测试再提交",
            "以后要用 pnpm 安装依赖",
            "以后请用简体中文回复",
            "以后提交前先格式化",
            "下次要合并前先 rebase 主分支",
            "往后这个项目统一用 tokio",
            "今后默认分支叫 main",
            "统一用英文写 commit message",
            "默认用 4 空格缩进",
            "每次都要先构建再打包",
            "一律走 kiana-json 序列化",
            "以后别直接 push master",
            "别再往 main 分支推代码",
            "不要在测试里写死 sleep",
        ];
        let recognized = cases
            .iter()
            .filter(|text| classify_memory_request(text).is_some())
            .count();
        assert!(recognized >= 28, "recognized {recognized}/30");
        for text in cases {
            assert!(!claims_memory_saved(text));
        }
        assert!(
            classify_memory_request("以后都用英文回复")
                .unwrap()
                .contains("英文回复")
        );
    }

    #[test]
    fn ignores_questions_negations_and_normal_code_talk() {
        for text in [
            "别记住这个值，只是临时变量",
            "不要记住上面的密码",
            "怎么让模型记住上下文？",
            "为什么编译器要记住变量类型？",
            "这段代码用来记住用户选择的语言，为什么放在缓存里",
            "如何记住一个闭包的状态",
            "你刚才记住了什么吗？",
            "帮我记一下这道题为什么选 B 吗？",
            "普通的代码讨论，没有下指令",
            "变量名就叫 remember_user，理解这段 Rust 代码",
        ] {
            assert!(
                classify_memory_request(text).is_none(),
                "unexpected match: {text}"
            );
        }
        assert!(claims_memory_saved("我已经记住了这条规则"));
        assert!(claims_memory_saved("好的，已记住。"));
        assert!(claims_memory_saved("我记住了，下次照做。"));
        assert!(!claims_memory_saved("这段代码用来记住上下文"));
        assert!(!claims_memory_saved("要怎样才能记住一个值"));
    }

    #[test]
    fn blocks_keys_passwords_and_tokens_but_allows_plain_facts() {
        for secret in [
            "API key 是 sk-abcdefghijklmnop1234567890",
            "密码是 password=hunter2secret",
            "数据库 password: SuperSecret99",
            "password：我的口令abc123",
            "token = ghp_abcdefghijklmnopqrstuvwxyz123456",
            "私钥 -----BEGIN OPENSSH PRIVATE KEY-----\nabc",
        ] {
            assert!(contains_secret(secret), "should detect secret: {secret}");
        }
        for plain in [
            "提交信息写英文",
            "密码轮换每季度做一次",
            "token 预算是 2000",
            "password=<你的密码>",
        ] {
            assert!(!contains_secret(plain), "false positive: {plain}");
        }
    }
}
