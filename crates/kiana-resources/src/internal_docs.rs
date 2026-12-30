//! 编译期内嵌的 Kiana 用户文档，供 `internal_docs` 工具离线查询。
//!
//! 内容直接 `include_str!` 自仓库 `docs/wiki/user/*.md`，与二进制版本严格一致；
//! 不读取磁盘上的 docs 目录，安装包断网也能查。

/// 一篇内嵌的用户文档。
pub struct EmbeddedDoc {
    /// 文件名（如 `mcp.md`）。
    pub name: &'static str,
    /// 不带扩展名的主题名（如 `mcp`）。
    pub slug: &'static str,
    /// Markdown 正文。
    pub content: &'static str,
}

/// 全部 `docs/wiki/user/*.md`（按文件名排序）。
pub static USER_DOCS: &[EmbeddedDoc] = &[
    EmbeddedDoc {
        name: "README.md",
        slug: "README",
        content: include_str!("../../../docs/wiki/user/README.md"),
    },
    EmbeddedDoc {
        name: "account-pm.md",
        slug: "account-pm",
        content: include_str!("../../../docs/wiki/user/account-pm.md"),
    },
    EmbeddedDoc {
        name: "account-security.md",
        slug: "account-security",
        content: include_str!("../../../docs/wiki/user/account-security.md"),
    },
    EmbeddedDoc {
        name: "accounts.md",
        slug: "accounts",
        content: include_str!("../../../docs/wiki/user/accounts.md"),
    },
    EmbeddedDoc {
        name: "agent-and-work.md",
        slug: "agent-and-work",
        content: include_str!("../../../docs/wiki/user/agent-and-work.md"),
    },
    EmbeddedDoc {
        name: "background-tasks.md",
        slug: "background-tasks",
        content: include_str!("../../../docs/wiki/user/background-tasks.md"),
    },
    EmbeddedDoc {
        name: "backup.md",
        slug: "backup",
        content: include_str!("../../../docs/wiki/user/backup.md"),
    },
    EmbeddedDoc {
        name: "cli.md",
        slug: "cli",
        content: include_str!("../../../docs/wiki/user/cli.md"),
    },
    EmbeddedDoc {
        name: "cloud-api-keys.md",
        slug: "cloud-api-keys",
        content: include_str!("../../../docs/wiki/user/cloud-api-keys.md"),
    },
    EmbeddedDoc {
        name: "cloud-console.md",
        slug: "cloud-console",
        content: include_str!("../../../docs/wiki/user/cloud-console.md"),
    },
    EmbeddedDoc {
        name: "cloud-usage-devices.md",
        slug: "cloud-usage-devices",
        content: include_str!("../../../docs/wiki/user/cloud-usage-devices.md"),
    },
    EmbeddedDoc {
        name: "cloud.md",
        slug: "cloud",
        content: include_str!("../../../docs/wiki/user/cloud.md"),
    },
    EmbeddedDoc {
        name: "daemon.md",
        slug: "daemon",
        content: include_str!("../../../docs/wiki/user/daemon.md"),
    },
    EmbeddedDoc {
        name: "fleet-localization.md",
        slug: "fleet-localization",
        content: include_str!("../../../docs/wiki/user/fleet-localization.md"),
    },
    EmbeddedDoc {
        name: "getting-started.md",
        slug: "getting-started",
        content: include_str!("../../../docs/wiki/user/getting-started.md"),
    },
    EmbeddedDoc {
        name: "github-action.md",
        slug: "github-action",
        content: include_str!("../../../docs/wiki/user/github-action.md"),
    },
    EmbeddedDoc {
        name: "headless.md",
        slug: "headless",
        content: include_str!("../../../docs/wiki/user/headless.md"),
    },
    EmbeddedDoc {
        name: "hooks.md",
        slug: "hooks",
        content: include_str!("../../../docs/wiki/user/hooks.md"),
    },
    EmbeddedDoc {
        name: "i18n.md",
        slug: "i18n",
        content: include_str!("../../../docs/wiki/user/i18n.md"),
    },
    EmbeddedDoc {
        name: "ide.md",
        slug: "ide",
        content: include_str!("../../../docs/wiki/user/ide.md"),
    },
    EmbeddedDoc {
        name: "integrations.md",
        slug: "integrations",
        content: include_str!("../../../docs/wiki/user/integrations.md"),
    },
    EmbeddedDoc {
        name: "interactive-mode.md",
        slug: "interactive-mode",
        content: include_str!("../../../docs/wiki/user/interactive-mode.md"),
    },
    EmbeddedDoc {
        name: "jetbrains.md",
        slug: "jetbrains",
        content: include_str!("../../../docs/wiki/user/jetbrains.md"),
    },
    EmbeddedDoc {
        name: "keybindings.md",
        slug: "keybindings",
        content: include_str!("../../../docs/wiki/user/keybindings.md"),
    },
    EmbeddedDoc {
        name: "kiana-ide.md",
        slug: "kiana-ide",
        content: include_str!("../../../docs/wiki/user/kiana-ide.md"),
    },
    EmbeddedDoc {
        name: "mcp-write-outcomes.md",
        slug: "mcp-write-outcomes",
        content: include_str!("../../../docs/wiki/user/mcp-write-outcomes.md"),
    },
    EmbeddedDoc {
        name: "mcp.md",
        slug: "mcp",
        content: include_str!("../../../docs/wiki/user/mcp.md"),
    },
    EmbeddedDoc {
        name: "memory.md",
        slug: "memory",
        content: include_str!("../../../docs/wiki/user/memory.md"),
    },
    EmbeddedDoc {
        name: "models-and-providers.md",
        slug: "models-and-providers",
        content: include_str!("../../../docs/wiki/user/models-and-providers.md"),
    },
    EmbeddedDoc {
        name: "notification-center.md",
        slug: "notification-center",
        content: include_str!("../../../docs/wiki/user/notification-center.md"),
    },
    EmbeddedDoc {
        name: "permissions.md",
        slug: "permissions",
        content: include_str!("../../../docs/wiki/user/permissions.md"),
    },
    EmbeddedDoc {
        name: "personal-desk-web.md",
        slug: "personal-desk-web",
        content: include_str!("../../../docs/wiki/user/personal-desk-web.md"),
    },
    EmbeddedDoc {
        name: "phone-continue.md",
        slug: "phone-continue",
        content: include_str!("../../../docs/wiki/user/phone-continue.md"),
    },
    EmbeddedDoc {
        name: "project-instructions.md",
        slug: "project-instructions",
        content: include_str!("../../../docs/wiki/user/project-instructions.md"),
    },
    EmbeddedDoc {
        name: "sandbox.md",
        slug: "sandbox",
        content: include_str!("../../../docs/wiki/user/sandbox.md"),
    },
    EmbeddedDoc {
        name: "security.md",
        slug: "security",
        content: include_str!("../../../docs/wiki/user/security.md"),
    },
    EmbeddedDoc {
        name: "sessions.md",
        slug: "sessions",
        content: include_str!("../../../docs/wiki/user/sessions.md"),
    },
    EmbeddedDoc {
        name: "settings.md",
        slug: "settings",
        content: include_str!("../../../docs/wiki/user/settings.md"),
    },
    EmbeddedDoc {
        name: "skills-and-extensions.md",
        slug: "skills-and-extensions",
        content: include_str!("../../../docs/wiki/user/skills-and-extensions.md"),
    },
    EmbeddedDoc {
        name: "subagents.md",
        slug: "subagents",
        content: include_str!("../../../docs/wiki/user/subagents.md"),
    },
    EmbeddedDoc {
        name: "team-evidence.md",
        slug: "team-evidence",
        content: include_str!("../../../docs/wiki/user/team-evidence.md"),
    },
    EmbeddedDoc {
        name: "team-required-inputs.md",
        slug: "team-required-inputs",
        content: include_str!("../../../docs/wiki/user/team-required-inputs.md"),
    },
    EmbeddedDoc {
        name: "telemetry-and-offline.md",
        slug: "telemetry-and-offline",
        content: include_str!("../../../docs/wiki/user/telemetry-and-offline.md"),
    },
    EmbeddedDoc {
        name: "tools.md",
        slug: "tools",
        content: include_str!("../../../docs/wiki/user/tools.md"),
    },
    EmbeddedDoc {
        name: "troubleshooting.md",
        slug: "troubleshooting",
        content: include_str!("../../../docs/wiki/user/troubleshooting.md"),
    },
    EmbeddedDoc {
        name: "usage.md",
        slug: "usage",
        content: include_str!("../../../docs/wiki/user/usage.md"),
    },
    EmbeddedDoc {
        name: "web.md",
        slug: "web",
        content: include_str!("../../../docs/wiki/user/web.md"),
    },
    EmbeddedDoc {
        name: "work-paired-check.md",
        slug: "work-paired-check",
        content: include_str!("../../../docs/wiki/user/work-paired-check.md"),
    },
    EmbeddedDoc {
        name: "work-recurrence.md",
        slug: "work-recurrence",
        content: include_str!("../../../docs/wiki/user/work-recurrence.md"),
    },
    EmbeddedDoc {
        name: "work-rework-handoff.md",
        slug: "work-rework-handoff",
        content: include_str!("../../../docs/wiki/user/work-rework-handoff.md"),
    },
    EmbeddedDoc {
        name: "work-run-history.md",
        slug: "work-run-history",
        content: include_str!("../../../docs/wiki/user/work-run-history.md"),
    },
    EmbeddedDoc {
        name: "work-teams.md",
        slug: "work-teams",
        content: include_str!("../../../docs/wiki/user/work-teams.md"),
    },
    EmbeddedDoc {
        name: "work-ticket-watch.md",
        slug: "work-ticket-watch",
        content: include_str!("../../../docs/wiki/user/work-ticket-watch.md"),
    },
    EmbeddedDoc {
        name: "work-tool-progress.md",
        slug: "work-tool-progress",
        content: include_str!("../../../docs/wiki/user/work-tool-progress.md"),
    },
];

const DEFAULT_MAX_CHARS: usize = 16_000;
const MAX_MAX_CHARS: usize = 64_000;
const MAX_QUERY_RESULTS: usize = 6;

/// 根据内置文档工具参数离线检索用户文档，返回纯文本结果与命中的来源文件名。
pub fn query_internal_docs(
    topic: Option<&str>,
    query: Option<&str>,
    offset: usize,
    max_chars: Option<usize>,
) -> (String, Vec<String>) {
    let budget = max_chars
        .unwrap_or(DEFAULT_MAX_CHARS)
        .clamp(500, MAX_MAX_CHARS);
    if let Some(raw) = topic.map(str::trim).filter(|s| !s.is_empty()) {
        return read_topic(raw, offset, budget);
    }
    let q = query.unwrap_or("").trim();
    if q.is_empty() {
        return (catalog_text(), Vec::new());
    }
    search_docs(q, budget)
}

fn normalize_topic(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_owned();
    }
    for prefix in ["docs/wiki/user/", "wiki/user/", "user/"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_owned();
            break;
        }
    }
    if let Some(stem) = s.strip_suffix(".md") {
        s = stem.to_owned();
    }
    s.trim_end_matches('/').to_owned()
}

fn find_doc(raw: &str) -> Option<&'static EmbeddedDoc> {
    let norm = normalize_topic(raw);
    if norm.is_empty() {
        return None;
    }
    let lower = norm.to_ascii_lowercase();
    USER_DOCS
        .iter()
        .find(|doc| doc.slug.eq_ignore_ascii_case(&lower) || doc.name.to_ascii_lowercase() == lower)
}

fn read_topic(raw: &str, offset: usize, budget: usize) -> (String, Vec<String>) {
    if let Some(doc) = find_doc(raw) {
        return (render_slice(doc, offset, budget), vec![doc.name.to_owned()]);
    }
    // 主题名找不到时，退回全文检索，避免模型因为猜错文件名而空手而归。
    let (mut text, sources) = search_docs(raw, budget);
    text.push_str(&format!(
        "\n\n(Topic `{raw}` was not an exact document slug; showing keyword search results instead.)\n\n{}",
        catalog_text()
    ));
    (text, sources)
}

fn render_slice(doc: &EmbeddedDoc, offset: usize, budget: usize) -> String {
    let total = doc.content.chars().count();
    let start = offset.min(total);
    let body: String = doc.content.chars().skip(start).take(budget).collect();
    let end = start + body.chars().count();
    let mut out = format!(
        "Source: docs/wiki/user/{} (chars {}-{} of {}, built-in docs match this binary version)\n\n{}",
        doc.name, start, end, total, body
    );
    if end < total {
        out.push_str(&format!(
            "\n\n[Truncated. Call internal_docs again with topic=\"{}\" and offset={} to read the next chunk.]",
            doc.slug, end
        ));
    }
    out
}

fn catalog_text() -> String {
    let mut lines = vec![
        "Built-in Kiana user documentation (offline, version-matched). Pass topic=\"<slug>\" to read a page (e.g. topic=\"mcp\") or query=\"<keywords>\" to search. Pages:".to_owned(),
    ];
    for doc in USER_DOCS {
        let title = doc
            .content
            .lines()
            .next()
            .unwrap_or("")
            .trim_start_matches('#')
            .trim();
        lines.push(format!("- {} ({}) — {}", doc.slug, doc.name, title));
    }
    lines.join("\n")
}

fn query_terms(q: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tok in q
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && !c.is_ascii_punctuation())
        .filter(|t| !t.is_empty())
    {
        out.push(tok.to_owned());
    }
    // 对无空格的中文短语再切出二字组，提升中文问题的召回。
    let cleaned: String = q
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    for chunk in cleaned.split_whitespace() {
        let chars: Vec<char> = chunk.chars().collect();
        if chars.len() >= 2 && chars.iter().any(|c| !c.is_ascii()) {
            for pair in chars.windows(2) {
                out.push(pair.iter().collect());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn topic_aliases(slug: &str) -> &'static [&'static str] {
    match slug {
        "mcp" => &[
            "mcp",
            "mcp服务器",
            "mcp server",
            "mcpserver",
            "模型上下文协议",
        ],
        "keybindings" => &[
            "快捷键",
            "按键",
            "热键",
            "keybinding",
            "keybindings",
            "keyboard shortcut",
            "键盘",
        ],
        "permissions" => &[
            "权限",
            "只读",
            "审批",
            "permission",
            "permissions",
            "readonly",
            "read-only",
            "read only",
            "授权",
        ],
        "settings" => &["设置", "settings", "配置文件", "settings.json"],
        "cli" => &["命令行", "参数", "flag", "cli", "启动选项"],
        _ => &[],
    }
}

fn doc_score(doc: &EmbeddedDoc, query: &str, terms: &[String]) -> usize {
    let text = doc.content.to_lowercase();
    let title = text.lines().next().unwrap_or("");
    let mut score = 0usize;
    for term in terms {
        let count = text.matches(term.as_str()).count();
        if count == 0 {
            continue;
        }
        let weight = if term.chars().count() >= 4 || !term.is_ascii() {
            12
        } else {
            6
        };
        score += count.min(8) * weight;
        if term.chars().count() >= 2 && title.contains(term.as_str()) {
            score += 30;
        }
    }
    for alias in topic_aliases(doc.slug) {
        for term in terms {
            if term == alias
                || (term.chars().count() >= 2 && alias.contains(term.as_str()))
                || (alias.chars().count() >= 2 && term.contains(alias))
            {
                score += 250;
            }
        }
    }
    if !query.is_empty() && text.contains(&query.to_lowercase()) {
        score += 120;
    }
    score
}

fn search_docs(query: &str, budget: usize) -> (String, Vec<String>) {
    let terms = query_terms(query);
    let mut ranked: Vec<(usize, &EmbeddedDoc)> = USER_DOCS
        .iter()
        .map(|doc| (doc_score(doc, query, &terms), doc))
        .filter(|(score, _)| *score > 0)
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(b.1.name)));
    if ranked.is_empty() {
        return (
            format!(
                "No built-in user doc matched `{query}`.\n\n{}",
                catalog_text()
            ),
            Vec::new(),
        );
    }
    let per_doc = (budget / ranked.len().min(MAX_QUERY_RESULTS)).max(600);
    let mut out = Vec::new();
    let mut sources = Vec::new();
    for (score, doc) in ranked.into_iter().take(MAX_QUERY_RESULTS) {
        let pos = find_relevant_offset(doc.content, &terms);
        let body: String = doc.content.chars().skip(pos).take(per_doc).collect();
        out.push(format!(
            "Source: docs/wiki/user/{} (relevance {}, match offset {})\n\n{}",
            doc.name, score, pos, body
        ));
        sources.push(doc.name.to_owned());
    }
    out.push(format!(
        "Use internal_docs with topic=\"<slug>\" (e.g. topic=\"{}\") to read a full page.",
        sources
            .first()
            .map(|s| s.trim_end_matches(".md"))
            .unwrap_or("README")
    ));
    (out.join("\n\n---\n\n"), sources)
}

fn find_relevant_offset(content: &str, terms: &[String]) -> usize {
    let lower = content.to_lowercase();
    let mut best: Option<usize> = None;
    for term in terms.iter().filter(|t| t.chars().count() >= 2) {
        if let Some(byte_pos) = lower.find(term.as_str()) {
            let char_pos = lower[..byte_pos].chars().count();
            let window = char_pos.saturating_sub(300);
            best = Some(best.map_or(window, |b| b.min(window)));
        }
    }
    best.unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embeds_all_user_docs_and_answers_acceptance_queries() {
        assert!(USER_DOCS.len() >= 40);
        for (query, expected_doc, needle) in [
            ("怎么添加 MCP 服务器", "mcp.md", "kiana mcp add"),
            ("怎么改快捷键", "keybindings.md", "keybindings.json"),
            ("怎么设成只读", "permissions.md", "read-only"),
        ] {
            let (text, sources) = query_internal_docs(None, Some(query), 0, Some(40_000));
            assert_eq!(
                sources.first().map(String::as_str),
                Some(expected_doc),
                "{query}: {sources:?}"
            );
            assert!(text.contains(needle), "{query} missing {needle}");
        }
    }

    #[test]
    fn reads_topics_by_slug_or_path_and_paginates() {
        let (full, _) = query_internal_docs(Some("mcp.md"), None, 0, Some(1_000));
        let (text, sources) = query_internal_docs(Some("docs/wiki/user/mcp.md"), None, 0, None);
        assert_eq!(sources, vec!["mcp.md"]);
        assert!(text.starts_with("Source: docs/wiki/user/mcp.md"));
        assert!(text.len() > full.len());
        let (part2, _) = query_internal_docs(Some("mcp"), None, 1_000, Some(1_000));
        assert!(part2.contains("chars 1000-"));
        let (catalog, _) = query_internal_docs(None, None, 0, None);
        assert!(catalog.contains("keybindings"));
    }
}
