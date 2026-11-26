use kiana_permissions::path_glob::parse_glob;
use kiana_permissions::{ActionKind, RuleDecision, parse_rule_spec};

#[test]
fn raw_is_truncated() {
    let source = format!("!{}", "汉🙂".repeat(110));
    let spec = format!("Read({source})");
    let parsed = parse_rule_spec(&spec, RuleDecision::Deny);
    assert_eq!(parsed.diagnostics.len(), 1);
    let diagnostic = parse_glob(&source, vec![ActionKind::Read]).expect_err("invalid glob");
    for (raw, original) in [
        (&parsed.diagnostics[0].raw, spec),
        (&diagnostic.raw, source),
    ] {
        assert_eq!(raw.chars().count(), 200);
        assert_eq!(raw, &original.chars().take(200).collect::<String>());
    }
}
