const GUIDE: &str = include_str!("../../../docs/wiki/user/memory.md");

#[test]
fn memory_guide_matches_contract() {
    for required in [
        "memory.enabled",
        "autoApproveSources",
        "/memory status",
        "kiana memory list",
        "--memory",
        "fail-closed",
        "memory_summary.md",
        "lockTimeoutMs",
        "<agentDir>/settings.json",
    ] {
        assert!(
            GUIDE.contains(required),
            "memory guide is missing {required:?}"
        );
    }

    assert!(
        GUIDE.lines().any(|line| {
            line.trim_start()
                .split_once(' ')
                .is_some_and(|(marks, heading)| {
                    (1..=6).contains(&marks.len())
                        && marks.bytes().all(|byte| byte == b'#')
                        && heading.contains("迁移")
                })
        }),
        "memory guide is missing its migration section"
    );

    for outdated in ["没有 /memory", "不支持配置", "~/.kiana/settings.json"] {
        assert!(
            !GUIDE.contains(outdated),
            "memory guide contains {outdated:?}"
        );
    }
}
