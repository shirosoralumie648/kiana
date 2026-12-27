//! 分享前敏感检查与确认的契约测试。
//!
//! 覆盖 50 条合成语料的遮罩召回、最终/选中/全部范围、干净输出、确认门禁，
//! 以及旧导出契约不被改变。

use std::collections::{HashMap, HashSet};
use std::fs;

use crate::common;
use common::*;

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{AssistantContentBlock, Message, ToolCall};
use kiana_core::redact::{ScanContext, SensitiveKind, scan_sensitive};
use kiana_session_core::export::ExportOptions;
use kiana_session_core::export::share::{
    ShareError, ShareFormat, ShareMessage, ShareRequest, ShareRole, ShareScope, confirm_share,
    list_share_messages, parse_message_selection, preview_share, render_share,
};
use kiana_session_core::session_manager::SessionManager;

fn context() -> ScanContext {
    ScanContext {
        home_dir: Some("/opt/kiana".to_owned()),
        cwd: Some("/data/kiana-fast/wt-269".to_owned()),
    }
}

fn plain_request(scope: ShareScope, format: ShareFormat) -> ShareRequest {
    ShareRequest {
        scope,
        format,
        keep_ids: Vec::new(),
    }
}

fn share_message(text: &str) -> ShareMessage {
    ShareMessage {
        role: ShareRole::User,
        text: text.to_string(),
        tool_name: None,
    }
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn assistant_with_tool_call(
    text: &str,
    id: &str,
    name: &str,
    arguments: serde_json::Value,
) -> AgentMessage {
    let AgentMessage::Standard(Message::Assistant(mut message)) = assistant_message(text, 2) else {
        unreachable!("common::assistant_message 总是 Standard::Assistant");
    };
    message
        .content
        .push(AssistantContentBlock::ToolCall(ToolCall {
            id: id.to_string(),
            name: name.to_string(),
            arguments: serde_json::from_value(arguments).expect("object"),
            ..Default::default()
        }));
    AgentMessage::Standard(Message::Assistant(message))
}

const CORPUS: [(&str, SensitiveKind); 50] = [
    (
        "配置里有 sk-FAKE00000000000000000000",
        SensitiveKind::Secret,
    ),
    ("aws=AKIAFAKE000000000000", SensitiveKind::Secret),
    (
        "ghp_FAKE0000000000000000000000000000",
        SensitiveKind::Secret,
    ),
    ("xoxb-1234567890-abcdefghijkl", SensitiveKind::Secret),
    (
        "Bearer abcdefghijklmnopqrstuvwxyz012345",
        SensitiveKind::Secret,
    ),
    ("password: hunter2secret", SensitiveKind::Secret),
    ("api_key = FAKE_API_KEY_VALUE_12345", SensitiveKind::Secret),
    (
        "-----BEGIN RSA PRIVATE KEY-----\nMIIBFAKE\n-----END RSA PRIVATE KEY-----",
        SensitiveKind::Secret,
    ),
    ("X-Api-Key: FAKE_HEADER_KEY_123456", SensitiveKind::Secret),
    ("MY_SECRET_TOKEN=abcdef123456", SensitiveKind::Secret),
    (
        "DATABASE_URL=postgres://localhost:5432/app",
        SensitiveKind::EnvContent,
    ),
    ("APP_ENV=production", SensitiveKind::EnvContent),
    ("LOG_LEVEL=debug", SensitiveKind::EnvContent),
    (
        "HTTP_PROXY=http://proxy.local:8080",
        SensitiveKind::EnvContent,
    ),
    ("MAIL_FROM=hello@example.com", SensitiveKind::EnvContent),
    ("export NODE_ENV=development", SensitiveKind::EnvContent),
    ("BASE_PATH=/opt/app/data", SensitiveKind::EnvContent),
    ("FEATURE_FLAGS=\"alpha,beta\"", SensitiveKind::EnvContent),
    ("SERVICE_PORT=8080", SensitiveKind::EnvContent),
    (
        "SENTRY_DSN=https://sentry.example.com/1",
        SensitiveKind::EnvContent,
    ),
    ("联系 alice@example.com 获取", SensitiveKind::Email),
    ("support@kiana.dev", SensitiveKind::Email),
    ("first.last+tag@sub.example.co.uk", SensitiveKind::Email),
    ("USER_NAME@EXAMPLE.COM", SensitiveKind::Email),
    ("邮箱：bob_99@mail.example.cn", SensitiveKind::Email),
    ("team@example.org.", SensitiveKind::Email),
    ("admin@company.internal", SensitiveKind::Email),
    ("jane.doe@example.io", SensitiveKind::Email),
    ("<carol@example.com>", SensitiveKind::Email),
    ("a1@b2.dev", SensitiveKind::Email),
    ("电话：13800138000", SensitiveKind::Phone),
    ("手机 138-0013-8000", SensitiveKind::Phone),
    ("+86 138 0013 8000", SensitiveKind::Phone),
    ("(415) 555-2671", SensitiveKind::Phone),
    ("555-123-4567", SensitiveKind::Phone),
    ("call me at 5551234567", SensitiveKind::Phone),
    ("tel: +1 202 555 0143", SensitiveKind::Phone),
    ("whatsapp 447700900123", SensitiveKind::Phone),
    ("contact: 010-12345678", SensitiveKind::Phone),
    ("客服热线 400-123-4567", SensitiveKind::Phone),
    (
        "文件在 /home/alice/project/notes.md 里",
        SensitiveKind::LocalPath,
    ),
    ("/Users/bob/Desktop/report.pdf", SensitiveKind::LocalPath),
    (
        "C:\\Users\\carol\\Documents\\draft.docx",
        SensitiveKind::LocalPath,
    ),
    ("~/work/kiana/config.toml", SensitiveKind::LocalPath),
    ("/root/.ssh/id_rsa", SensitiveKind::LocalPath),
    ("/var/folders/ab/cd/T/tmpfile.txt", SensitiveKind::LocalPath),
    ("/private/tmp/session.log", SensitiveKind::LocalPath),
    ("/tmp/kiana-build-123", SensitiveKind::LocalPath),
    (
        "/data/kiana-fast/wt-269/src/main.rs",
        SensitiveKind::LocalPath,
    ),
    ("/opt/kiana/work/readme.md", SensitiveKind::LocalPath),
];

#[test]
fn share_corpus_recall_is_at_least_95_percent_without_leaks() {
    let context = context();
    let mut totals: HashMap<SensitiveKind, usize> = HashMap::new();
    let mut recalled: HashMap<SensitiveKind, usize> = HashMap::new();
    for (text, kind) in CORPUS {
        *totals.entry(kind).or_default() += 1;
        let messages = [share_message(text)];
        let rendered = render_share(&messages, ShareFormat::Markdown, &[], &context);
        if rendered.findings.iter().any(|finding| finding.kind == kind) {
            *recalled.entry(kind).or_default() += 1;
        } else {
            eprintln!("missing {kind:?}: {text}");
        }
        for finding in &rendered.findings {
            let raw = &messages[finding.message_index].text[finding.start..finding.end];
            assert!(
                !rendered.masked_content.contains(raw),
                "leaked {raw:?} in {:?}",
                rendered.masked_content
            );
        }
    }
    for (kind, total) in &totals {
        let got = recalled.get(kind).copied().unwrap_or(0);
        assert!(got * 100 >= total * 95, "recall {kind:?} {got}/{total}");
    }
    let total: usize = totals.values().sum();
    let got: usize = recalled.values().sum();
    assert!(got * 100 >= total * 95, "recall {got}/{total}");
}

#[test]
fn share_corpus_html_output_has_no_raw_values() {
    let context = context();
    for (text, _) in CORPUS {
        let messages = [share_message(text)];
        let rendered = render_share(&messages, ShareFormat::Html, &[], &context);
        assert!(rendered.output.starts_with("<!doctype html>"));
        assert!(!rendered.output.contains("session-data"));
        assert!(!rendered.output.contains("application/json"));
        for finding in &rendered.findings {
            let raw = &messages[finding.message_index].text[finding.start..finding.end];
            assert!(
                !rendered.output.contains(raw),
                "leaked {raw:?} in html for {text:?}"
            );
            assert!(
                !rendered.masked_content.contains(raw),
                "leaked {raw:?} in masked content for {text:?}"
            );
        }
    }
}

#[test]
fn share_corpus_covers_all_five_kinds() {
    let context = context();
    let mut kinds = HashSet::new();
    for (text, _) in CORPUS {
        for finding in scan_sensitive(text, &context) {
            kinds.insert(finding.kind);
        }
    }
    for kind in [
        SensitiveKind::Secret,
        SensitiveKind::EnvContent,
        SensitiveKind::Email,
        SensitiveKind::Phone,
        SensitiveKind::LocalPath,
    ] {
        assert!(kinds.contains(&kind), "missing kind {kind:?}");
    }
}

#[test]
fn list_share_messages_uses_visible_indices_and_hides_internal_ids() {
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    let first_id = manager
        .append_message(user_message("第一问\n还有第二行", 1))
        .unwrap();
    manager
        .append_message(assistant_message("第一答", 2))
        .unwrap();
    manager
        .append_message(system_message("系统提示", 3))
        .unwrap();
    manager.append_message(user_message("   ", 4)).unwrap();
    manager
        .append_message(assistant_message("最后回答", 5))
        .unwrap();

    let list = list_share_messages(&manager, &context());
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].index, 1);
    assert_eq!(list[0].role, ShareRole::User);
    assert_eq!(list[0].summary, "第一问");
    assert_eq!(list[1].index, 2);
    assert_eq!(list[1].role, ShareRole::Assistant);
    assert_eq!(list[1].summary, "第一答");
    assert_eq!(list[2].index, 3);
    assert_eq!(list[2].summary, "最后回答");
    for item in &list {
        assert!(!item.summary.contains(&first_id));
    }
}

#[test]
fn list_share_messages_masks_sensitive_summaries() {
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    manager
        .append_message(user_message("联系 alice@example.com 获取", 1))
        .unwrap();
    let list = list_share_messages(&manager, &context());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].summary, "联系 [已隐藏邮箱] 获取");
    assert!(!list[0].summary.contains("alice@example.com"));
}

#[test]
fn final_scope_uses_the_last_non_empty_assistant_message() {
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    manager.append_message(user_message("问题", 1)).unwrap();
    manager
        .append_message(assistant_message("第一个回答", 2))
        .unwrap();
    manager.append_message(user_message("追问", 3)).unwrap();
    manager
        .append_message(assistant_message("最后回答", 4))
        .unwrap();
    manager.append_message(assistant_message("   ", 5)).unwrap();

    let preview = preview_share(
        &manager,
        &plain_request(ShareScope::Final, ShareFormat::Markdown),
        &context(),
    )
    .unwrap();
    assert!(preview.masked_content.contains("最后回答"));
    assert!(!preview.masked_content.contains("第一个回答"));
    assert!(!preview.masked_content.contains("问题"));
    assert_eq!(preview.token.len(), 16);
    assert!(preview.token.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert!(preview.findings_summary.is_empty());
    assert!(!preview.masked_content.contains("## Session data"));
    assert!(!preview.masked_content.contains("session-data"));
    assert_eq!(
        preview_share(
            &manager,
            &plain_request(ShareScope::Final, ShareFormat::Markdown),
            &context(),
        )
        .unwrap()
        .token,
        preview.token
    );
}

#[test]
fn selected_scope_reads_one_based_visible_indices() {
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    manager.append_message(user_message("问题", 1)).unwrap();
    manager
        .append_message(assistant_message("第一个回答", 2))
        .unwrap();
    manager.append_message(user_message("追问", 3)).unwrap();
    manager
        .append_message(assistant_message("最后回答", 4))
        .unwrap();

    assert_eq!(parse_message_selection("2,4-6").unwrap(), vec![2, 4, 5, 6]);
    assert_eq!(parse_message_selection("3,3,1").unwrap(), vec![1, 3]);

    let selected = ShareScope::Selected(parse_message_selection("1,3").unwrap());
    let preview = preview_share(
        &manager,
        &plain_request(selected.clone(), ShareFormat::Markdown),
        &context(),
    )
    .unwrap();
    assert!(preview.masked_content.contains("问题"));
    assert!(preview.masked_content.contains("追问"));
    assert!(!preview.masked_content.contains("第一个回答"));
    assert!(!preview.masked_content.contains("最后回答"));

    let error = preview_share(
        &manager,
        &plain_request(ShareScope::Selected(vec![99]), ShareFormat::Markdown),
        &context(),
    )
    .unwrap_err();
    assert_eq!(error, ShareError::InvalidSelection("99".to_string()));

    let error = preview_share(
        &manager,
        &plain_request(ShareScope::Selected(Vec::new()), ShareFormat::Markdown),
        &context(),
    )
    .unwrap_err();
    assert!(matches!(error, ShareError::InvalidSelection(_)));
}

#[test]
fn full_scope_includes_tool_summary_but_not_raw_args_or_system_prompt() {
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    manager
        .append_message(system_message("系统提示 MARKER_SYSTEM", 0))
        .unwrap();
    manager
        .append_message(user_message("请运行工具", 1))
        .unwrap();
    manager
        .append_message(assistant_with_tool_call(
            "我先运行。",
            "call-1",
            "bash",
            serde_json::json!({"command": "RAW_TOOL_ARG_MARKER"}),
        ))
        .unwrap();
    manager
        .append_message(tool_result_message(
            "call-1",
            "bash",
            "工具输出：第一行\n第二行",
            3,
        ))
        .unwrap();
    manager
        .append_message(assistant_message("最终结论", 4))
        .unwrap();

    let preview = preview_share(
        &manager,
        &plain_request(ShareScope::Full, ShareFormat::Markdown),
        &context(),
    )
    .unwrap();
    for needle in [
        "请运行工具",
        "我先运行。",
        "## 工具：bash",
        "工具输出：第一行",
        "最终结论",
    ] {
        assert!(preview.masked_content.contains(needle), "missing {needle}");
    }
    for banned in [
        "MARKER_SYSTEM",
        "RAW_TOOL_ARG_MARKER",
        "call-1",
        "## Session data",
        "session-data",
    ] {
        assert!(
            !preview.masked_content.contains(banned),
            "leaked {banned} in {:?}",
            preview.masked_content
        );
    }
}

#[test]
fn render_share_masks_all_findings_and_keep_ids_restore_one() {
    let context = context();
    let text = "联系 alice@example.com，电话 13800138000，文件 /home/alice/work/notes.md，密码 password: hunter2secret";
    let messages = [share_message(text)];
    let rendered = render_share(&messages, ShareFormat::Markdown, &[], &context);
    let kinds: HashSet<SensitiveKind> = rendered
        .findings
        .iter()
        .map(|finding| finding.kind)
        .collect();
    for kind in [
        SensitiveKind::Secret,
        SensitiveKind::Email,
        SensitiveKind::Phone,
        SensitiveKind::LocalPath,
    ] {
        assert!(kinds.contains(&kind), "missing kind {kind:?}");
    }
    for finding in &rendered.findings {
        let raw = &messages[finding.message_index].text[finding.start..finding.end];
        assert!(!rendered.masked_content.contains(raw), "leaked {raw:?}");
    }
    for placeholder in [
        "[已隐藏密钥]",
        "[已隐藏邮箱]",
        "[已隐藏电话]",
        "[已隐藏本地路径]",
    ] {
        assert!(rendered.masked_content.contains(placeholder));
    }

    let email_id = rendered
        .findings
        .iter()
        .find(|finding| finding.kind == SensitiveKind::Email)
        .unwrap()
        .occurrence_id;
    let kept = render_share(
        &[share_message(text)],
        ShareFormat::Markdown,
        &[email_id],
        &context,
    );
    assert!(kept.masked_content.contains("alice@example.com"));
    assert!(!kept.masked_content.contains("hunter2secret"));
    assert!(!kept.masked_content.contains("13800138000"));
    assert!(!kept.masked_content.contains("/home/alice/work/notes.md"));
}

#[test]
fn findings_summary_reports_masked_lines_without_raw_values() {
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    manager
        .append_message(user_message("第一行\n联系 alice@example.com\n第三行", 1))
        .unwrap();
    manager
        .append_message(assistant_message("回答", 2))
        .unwrap();
    let preview = preview_share(
        &manager,
        &plain_request(ShareScope::Full, ShareFormat::Markdown),
        &context(),
    )
    .unwrap();
    assert_eq!(preview.findings_summary.len(), 1);
    let finding = &preview.findings_summary[0];
    assert_eq!(finding.occurrence_id, 1);
    assert_eq!(finding.kind, SensitiveKind::Email);
    assert_eq!(finding.line, 6);
    assert_eq!(finding.context, "联系 [已隐藏邮箱]");
    assert!(!finding.context.contains("alice@example.com"));
}

#[test]
fn html_share_is_self_contained_escaped_and_has_no_hidden_session_data() {
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    manager
        .append_message(user_message(
            "看 <script>alert(1)</script> 并联系 alice@example.com",
            1,
        ))
        .unwrap();
    manager
        .append_message(assistant_message("好的 <b>完成</b>", 2))
        .unwrap();

    let preview = preview_share(
        &manager,
        &plain_request(ShareScope::Full, ShareFormat::Html),
        &context(),
    )
    .unwrap();
    let html = &preview.output_preview;
    assert!(html.starts_with("<!doctype html>"));
    assert!(
        html.contains("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">")
    );
    assert!(html.contains("<h1>Kiana 分享</h1>"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script"));
    assert!(html.contains("[已隐藏邮箱]"));
    assert!(!html.contains("alice@example.com"));
    assert!(!html.contains("http://"));
    assert!(!html.contains("https://"));
    assert!(!html.contains("session-data"));
    assert!(!html.contains("application/json"));
    assert!(!html.contains("## Session data"));
    assert!(html.contains("<main>"));
    assert!(preview.masked_content.contains("[已隐藏邮箱]"));
    assert!(preview.masked_content.contains("<script>alert(1)</script>"));
    assert!(!preview.masked_content.contains("alice@example.com"));
    for line in preview.masked_content.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let visible = line
            .strip_prefix("## ")
            .or_else(|| line.strip_prefix("# "))
            .unwrap_or(line);
        assert!(
            html.contains(&escape_html(visible)),
            "html is missing masked line {visible:?}"
        );
    }
}

#[test]
fn confirm_share_requires_the_current_preview_token() {
    let context = context();
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    manager.append_message(user_message("问题", 1)).unwrap();
    manager
        .append_message(assistant_message("回答", 2))
        .unwrap();
    let request = plain_request(ShareScope::Final, ShareFormat::Markdown);
    let preview = preview_share(&manager, &request, &context).unwrap();

    let draft = confirm_share(&manager, &request, &preview.token, &context).unwrap();
    assert_eq!(draft.content, preview.output_preview);
    assert_eq!(draft.preview.token, preview.token);

    assert_eq!(
        confirm_share(&manager, &request, "0000000000000000", &context).unwrap_err(),
        ShareError::TokenMismatch
    );

    manager.append_message(user_message("新问题", 3)).unwrap();
    manager
        .append_message(assistant_message("新回答 alice@example.com", 4))
        .unwrap();
    assert_eq!(
        confirm_share(&manager, &request, &preview.token, &context).unwrap_err(),
        ShareError::TokenMismatch
    );

    let new_preview = preview_share(&manager, &request, &context).unwrap();
    assert_ne!(new_preview.token, preview.token);
    assert!(confirm_share(&manager, &request, &new_preview.token, &context).is_ok());

    let kept = ShareRequest {
        keep_ids: vec![1],
        ..request.clone()
    };
    let kept_preview = preview_share(&manager, &kept, &context).unwrap();
    assert_ne!(kept_preview.token, new_preview.token);
    assert_eq!(
        confirm_share(&manager, &kept, &new_preview.token, &context).unwrap_err(),
        ShareError::TokenMismatch
    );
}

#[test]
fn preview_share_rejects_unknown_keep_id() {
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    manager
        .append_message(user_message("联系 alice@example.com", 1))
        .unwrap();
    manager
        .append_message(assistant_message("回答", 2))
        .unwrap();
    let request = ShareRequest {
        scope: ShareScope::Full,
        format: ShareFormat::Markdown,
        keep_ids: vec![99],
    };
    assert_eq!(
        preview_share(&manager, &request, &context()).unwrap_err(),
        ShareError::UnknownKeepId(99)
    );
}

#[test]
fn old_export_contract_still_embeds_the_full_session_data() {
    let dir = tempfile::tempdir().unwrap();
    let mut manager = SessionManager::in_memory("/work/project", None, None).unwrap();
    manager
        .append_message(user_message("旧导出问题", 1))
        .unwrap();
    manager
        .append_message(assistant_message("旧导出回答", 2))
        .unwrap();
    let path = dir.path().join("old.md");
    let output = ExportOptions {
        output_path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    };
    kiana_session_core::export::export_to_markdown(&manager, None, Some(output)).unwrap();
    let markdown = fs::read_to_string(&path).unwrap();
    assert!(markdown.contains("旧导出问题"));
    let (_, data) = markdown.rsplit_once("## Session data\n\n").unwrap();
    let json_line = data.lines().nth(1).unwrap();
    let payload: serde_json::Value = serde_json::from_str(json_line).unwrap();
    assert_eq!(payload["entries"].as_array().unwrap().len(), 2);

    let share = preview_share(
        &manager,
        &plain_request(ShareScope::Final, ShareFormat::Markdown),
        &context(),
    )
    .unwrap();
    assert!(!share.masked_content.contains("## Session data"));
    assert!(!share.masked_content.contains("旧导出问题"));
}
