#![cfg(unix)]

use super::*;
use crate::agent_definition::AgentStageBudget;

fn stage(name: &str, consumes: &[StageArtifact], produces: &[StageArtifact]) -> AgentStage {
    AgentStage {
        name: name.to_string(),
        owner: None,
        consumes: consumes.to_vec(),
        produces: produces.to_vec(),
        exit_criteria: Vec::new(),
        budget: AgentStageBudget::default(),
    }
}

/// 回归（round-17 finding #7）：目标 `review.json` 是符号链接时不能跟随写到
/// 链接目标，链接目标保持原样，也不留下临时文件。
#[cfg(unix)]
#[test]
fn persist_review_does_not_follow_a_symlink_target() {
    let temp = tempfile::tempdir().expect("tempdir");
    let outside = temp.path().join("outside.json");
    std::fs::write(&outside, "untouched").expect("outside");
    let review_stage = stage("verify", &[], &[StageArtifact::ReviewFindings]);
    let path = review_path(
        temp.path(),
        "session",
        WorkId(1),
        &RunId::new("run-1"),
        &review_stage.name,
    );
    std::fs::create_dir_all(path.parent().expect("parent")).expect("reviews dir");
    std::os::unix::fs::symlink(&outside, &path).expect("symlink");
    assert!(
        persist_review(
            temp.path(),
            "session",
            WorkId(1),
            &RunId::new("run-1"),
            &review_stage,
            &serde_json::json!([]),
            100,
            200,
        )
        .is_err(),
        "a symlinked review.json must not be replaced or written through"
    );
    assert_eq!(
        std::fs::read_to_string(&outside).expect("outside"),
        "untouched",
        "the symlink target must not be written through"
    );
    let leftovers: Vec<_> = std::fs::read_dir(path.parent().expect("parent"))
        .expect("read_dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".tmp."))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
}
