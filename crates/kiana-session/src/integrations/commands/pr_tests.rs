use super::github_checks::{encode_path_segment, parse_required_checks, parse_rollup, parse_rules};
use super::*;
use crate::integrations::commands::pr_checks::{CheckVisibility, RequiredCheck, RequiredChecks};
use crate::integrations::commands::pr_checks::{MergeReadiness, RequiredOutcome};
use crate::integrations::git::GitOutput;
use async_trait::async_trait;
use std::sync::Mutex;

struct FakeGh {
    protection: Result<String, String>,
    rules: Result<String, String>,
    rollup: Result<String, String>,
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl GitRunner for FakeGh {
    async fn run(
        &self,
        _cwd: &Path,
        args: &[&str],
        _max_bytes: usize,
        _cancel: &CancellationToken,
    ) -> Result<GitOutput, GitError> {
        self.calls.lock().unwrap().push(args.join(" "));
        let view = Ok(r#"{"number":7,"headRefOid":"aabbcc","mergeable":"MERGEABLE","mergeStateStatus":"BLOCKED","baseRefName":"main","url":"https://github.com/demo/sample/pull/7"}"#.to_owned());
        let response = if args.first() == Some(&"pr") {
            &view
        } else if args.get(1) == Some(&"graphql") {
            &self.rollup
        } else if args
            .get(1)
            .is_some_and(|arg| arg.contains("/rules/branches/"))
        {
            &self.rules
        } else {
            &self.protection
        };
        match response {
            Ok(body) => Ok(GitOutput {
                exit_code: Some(0),
                stdout: body.as_bytes().to_vec(),
                ..Default::default()
            }),
            Err(error) => Ok(GitOutput {
                exit_code: Some(1),
                stderr: error.as_bytes().to_vec(),
                ..Default::default()
            }),
        }
    }
}

fn fake(app_id: Option<u64>, conclusion: &str) -> FakeGh {
    let app = app_id
        .map(|id| format!(r#"{{"databaseId":{id},"slug":"example"}}"#))
        .unwrap_or_else(|| "null".into());
    FakeGh {
        protection: Ok(
            r#"{"contexts":["build"],"checks":[{"context":"build","app_id":101}]}"#.into(),
        ),
        rules: Ok("[[]]".into()),
        rollup: Ok(format!(
            r#"[{{"data":{{"repository":{{"object":{{"statusCheckRollup":{{"contexts":{{"nodes":[{{"__typename":"CheckRun","name":"build","status":"COMPLETED","conclusion":"{conclusion}","checkSuite":{{"app":{app}}}}},{{"__typename":"CheckRun","name":"deploy","status":"COMPLETED","conclusion":"ACTION_REQUIRED"}}],"pageInfo":{{"hasNextPage":false}}}}}}}}}}}}}}]"#
        )),
        calls: Mutex::new(Vec::new()),
    }
}

async fn report(
    gh: &FakeGh,
    state: &mut CheckWatchState,
) -> (PrCheckSnapshot, super::super::pr_checks::PrCheckReport) {
    let snapshot = fetch_pr_checks(gh, Path::new("."), &CancellationToken::new())
        .await
        .expect("snapshot");
    let result = evaluate_watch(state, &snapshot).report;
    (snapshot, result)
}

#[tokio::test]
async fn app_identity_and_optional_action_flow_through_report() {
    let mut state = CheckWatchState::default();
    let (snapshot, ok) = report(&fake(Some(101), "SUCCESS"), &mut state).await;
    assert!(matches!(ok.required, RequiredOutcome::Passed { .. }));
    let text = format_report(&snapshot, &ok);
    assert!(text.contains("必需检查：已通过"));
    assert!(text.contains("deploy（其它应用（check run），可选）"));
    assert!(matches!(ok.merge, MergeReadiness::Blocked(_)));
    for app in [Some(202), None] {
        let (snapshot, result) = report(&fake(app, "SUCCESS"), &mut state).await;
        assert!(matches!(result.required, RequiredOutcome::Incomplete(_)));
        assert!(result.notification.is_none());
        assert!(format_report(&snapshot, &result).contains("应用 101"));
    }
    let (_, failed) = report(&fake(Some(101), "FAILURE"), &mut state).await;
    assert!(matches!(failed.required, RequiredOutcome::Incomplete(_)));
    let (_, passed) = report(&fake(Some(101), "SUCCESS"), &mut state).await;
    assert!(passed.notification.is_some());
}

#[tokio::test]
async fn protection_and_active_rules_are_combined_and_unavailable_is_unknown() {
    let mut gh = fake(Some(101), "SUCCESS");
    gh.rules = Ok(r#"[[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"audit"}]}}]]"#.into());
    let mut state = CheckWatchState::default();
    let (snapshot, result) = report(&gh, &mut state).await;
    assert!(format_report(&snapshot, &result).contains("audit"));
    let calls = gh.calls.lock().unwrap();
    assert!(
        calls
            .iter()
            .any(|call| call.contains("rules/branches/main") && call.contains("--paginate"))
    );
    assert!(
        calls
            .iter()
            .any(|call| call.contains("graphql") && call.contains("--paginate"))
    );
    drop(calls);
    gh.protection = Err("Branch not protected".into());
    let (snapshot, result) = report(&gh, &mut state).await;
    assert!(format_report(&snapshot, &result).contains("audit"));
    gh.rules = Ok("[[]]".into());
    let (_, result) = report(&gh, &mut state).await;
    assert!(matches!(result.required, RequiredOutcome::NotRequired));
    gh.rules = Err("HTTP 403 Forbidden".into());
    let (_, result) = report(&gh, &mut state).await;
    assert!(matches!(result.required, RequiredOutcome::Incomplete(_)));
    gh.rules = Err("Branch not protected".into());
    let (_, result) = report(&gh, &mut state).await;
    assert!(matches!(result.required, RequiredOutcome::Incomplete(_)));
}

#[test]
fn payloads_fail_closed_and_preserve_bound_identity() {
    assert_eq!(
        parse_required_checks(
            br#"{"contexts":["build"],"checks":[{"context":"build","app_id":101}]}"#
        ),
        RequiredChecks::Known(vec![RequiredCheck {
            name: "build".into(),
            app_id: Some(101)
        }])
    );
    assert!(matches!(
        parse_required_checks(br#"{}"#),
        RequiredChecks::Unavailable(_)
    ));
    assert!(matches!(
        parse_required_checks(br#"{"checks":[{"context":"build"}]}"#),
        RequiredChecks::Unavailable(_)
    ));
    assert!(matches!(
        parse_rules(br#"[[{"type":"required_status_checks"}]]"#),
        RequiredChecks::Unavailable(_)
    ));
    let (_, visibility) = parse_rollup(br#"[{"data":{"repository":{"object":{"statusCheckRollup":{"contexts":{"nodes":[],"pageInfo":{"hasNextPage":true}}}}}}}]"#, "abc");
    assert!(matches!(visibility, CheckVisibility::Incomplete(_)));
    assert_eq!(encode_path_segment("release/1.0"), "release%2F1.0");
}

#[test]
fn watched_view_requires_exact_identity_head_and_base() {
    assert!(valid_watched_head(&"a".repeat(40)));
    assert!(!valid_watched_head("../bad"));
    assert!(!valid_watched_head("abcd"));
    let mut view = RawPr {
        number: 7,
        head_ref_oid: "current".into(),
        base_ref_name: "main".into(),
        url: "https://github.com/Owner/Repo/pull/7".into(),
        ..RawPr::default()
    };
    assert!(watched_view_is_current(
        &view,
        "owner/repo",
        7,
        "current",
        "main"
    ));
    assert!(!watched_view_is_current(
        &view,
        "owner/repo",
        7,
        "old",
        "main"
    ));
    assert!(!watched_view_is_current(
        &view,
        "owner/repo",
        7,
        "current",
        "other"
    ));
    assert!(!watched_view_is_current(
        &view,
        "owner/repo",
        8,
        "current",
        "main"
    ));
    view.url = "https://elsewhere.example/owner/repo/pull/7".into();
    assert!(!watched_view_is_current(
        &view,
        "owner/repo",
        7,
        "current",
        "main"
    ));
}
