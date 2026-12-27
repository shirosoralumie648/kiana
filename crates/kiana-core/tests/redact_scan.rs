use kiana_core::redact::{ScanContext, SensitiveKind, scan_sensitive};

fn context() -> ScanContext {
    ScanContext {
        home_dir: Some("/opt/kiana".to_owned()),
        cwd: Some("/data/kiana-fast/wt-269".to_owned()),
    }
}

fn placeholder(kind: SensitiveKind) -> &'static str {
    match kind {
        SensitiveKind::Secret => "[已隐藏密钥]",
        SensitiveKind::EnvContent => "[已隐藏 .env 内容]",
        SensitiveKind::Email => "[已隐藏邮箱]",
        SensitiveKind::Phone => "[已隐藏电话]",
        SensitiveKind::LocalPath => "[已隐藏本地路径]",
    }
}

fn mask(text: &str, context: &ScanContext) -> String {
    let findings = scan_sensitive(text, context);
    let mut masked = String::new();
    let mut cursor = 0;
    for finding in &findings {
        masked.push_str(&text[cursor..finding.start]);
        masked.push_str(placeholder(finding.kind));
        cursor = finding.end;
    }
    masked.push_str(&text[cursor..]);
    masked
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
fn synthetic_corpus_recall_is_at_least_95_percent_without_leaks() {
    let context = context();
    let mut recalled = 0usize;
    for (text, kind) in CORPUS {
        let findings = scan_sensitive(text, &context);
        if findings.iter().any(|finding| finding.kind == kind) {
            recalled += 1;
        } else {
            eprintln!("missing {kind:?}: {text}");
        }
        let masked = mask(text, &context);
        for finding in &findings {
            let raw = &text[finding.start..finding.end];
            assert!(!masked.contains(raw), "leaked {raw:?} in {masked:?}");
        }
    }
    assert!(
        recalled * 100 >= CORPUS.len() * 95,
        "recall {recalled}/{}",
        CORPUS.len()
    );
}

#[test]
fn env_content_masks_only_the_value() {
    let text = "APP_ENV=production\nLOG_LEVEL=debug";
    let findings = scan_sensitive(text, &context());
    assert_eq!(findings.len(), 2);
    assert_eq!(&text[findings[0].start..findings[0].end], "production");
    assert_eq!(&text[findings[1].start..findings[1].end], "debug");
}

#[test]
fn overlapping_candidates_follow_priority_order() {
    let context = context();
    let text = "DB_PASSWORD=supersecretvalue";
    let findings = scan_sensitive(text, &context);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].kind, SensitiveKind::Secret);

    let text = "MAIL_TO=alice@example.com";
    let findings = scan_sensitive(text, &context);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].kind, SensitiveKind::EnvContent);
    assert_eq!(
        &text[findings[0].start..findings[0].end],
        "alice@example.com"
    );

    let text = "HOME_DIR=/home/alice/work";
    let findings = scan_sensitive(text, &context);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].kind, SensitiveKind::EnvContent);
}

#[test]
fn dates_addresses_and_decimals_are_not_phone_numbers() {
    let context = context();
    for text in [
        "发布于 2026-12-28",
        "服务器 192.168.0.1",
        "版本 3.14",
        "数量 1234567",
    ] {
        let findings = scan_sensitive(text, &context);
        assert!(
            findings
                .iter()
                .all(|finding| finding.kind != SensitiveKind::Phone),
            "{text}: {findings:?}"
        );
    }
}

#[test]
fn findings_are_ordered_numbered_and_non_overlapping() {
    let text = "先看 /home/alice/notes.md，再联系 alice@example.com 或 138-0013-8000，最后 password: hunter2secret";
    let findings = scan_sensitive(text, &context());
    assert!(findings.len() >= 4);
    for (index, finding) in findings.iter().enumerate() {
        assert_eq!(finding.occurrence_id, index + 1);
        assert!(finding.start < finding.end);
        if index > 0 {
            assert!(findings[index - 1].end <= finding.start);
        }
    }
    let kinds: Vec<SensitiveKind> = findings.iter().map(|finding| finding.kind).collect();
    assert!(kinds.contains(&SensitiveKind::LocalPath));
    assert!(kinds.contains(&SensitiveKind::Email));
    assert!(kinds.contains(&SensitiveKind::Phone));
    assert!(kinds.contains(&SensitiveKind::Secret));
}

#[test]
fn clean_text_has_no_findings() {
    assert!(scan_sensitive("普通文本，没有敏感内容。", &context()).is_empty());
}
