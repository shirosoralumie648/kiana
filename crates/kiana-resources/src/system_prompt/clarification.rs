//! This experimental policy only changes the role's decision instructions.
//! It never registers tools, answers a question, or changes an approval.
use super::templates::*;
use std::sync::LazyLock;

const ORDERED: &str = include_str!("clarification.txt");

static VARIANTS: LazyLock<[(&str, String); 5]> = LazyLock::new(|| {
    [
        AGENT_PRECISION,
        WORK_MASTER_PM,
        WORK_SUB_PM,
        PERSONAL_DESK,
        PERSONAL_FOCUS,
    ]
    .map(|base| {
        let body = if base == AGENT_PRECISION {
            base.lines()
                .filter(|line| !line.starts_with("- Ask at most one concise clarifying question"))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            base.to_string()
        };
        (base, format!("{body}\n{}", ORDERED.trim()))
    })
});

pub(super) fn select(role: &'static str) -> &'static str {
    choose(
        role,
        std::env::var("KIANA_CLARIFICATION_POLICY").ok().as_deref(),
    )
}

fn choose(role: &'static str, policy: Option<&str>) -> &'static str {
    if policy != Some("ordered") {
        return role;
    }
    VARIANTS
        .iter()
        .find(|(base, _)| *base == role)
        .map_or(role, |(_, s)| s.as_str())
}

#[test]
fn ordered_policy_only_affects_matching_roles_and_never_the_verifier() {
    for &(role, _) in VARIANTS.iter() {
        assert_eq!(choose(role, None).as_bytes(), role.as_bytes());
        assert_eq!(choose(role, Some("unknown")), role);
        let candidate = choose(role, Some("ordered"));
        assert!(candidate.ends_with(ORDERED.trim()));
        assert!(!candidate.contains("Otherwise proceed directly."));
    }
    assert_eq!(
        choose(INDEPENDENT_VERIFIER, Some("ordered")),
        INDEPENDENT_VERIFIER
    );
}
