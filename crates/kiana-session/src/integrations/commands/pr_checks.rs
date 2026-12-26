//! 判断 PR 必需检查、人工待办与合并状态，并决定何时发出“必需已通过”提醒。
//! 分类与提醒判定只依赖纯数据结构；GitHub CLI 读取封装在 `commands/pr.rs`，便于测试构造快照。

use std::collections::{BTreeMap, BTreeSet};

/// 检查或提交状态的来源。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CheckSource {
    GitHubActions,
    OtherApp(String),
}

impl CheckSource {
    fn label(&self) -> String {
        match self {
            Self::GitHubActions => "GitHub Actions".to_owned(),
            Self::OtherApp(name) => format!("其它应用（{name}）"),
        }
    }
}

/// 归一化后的检查状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CheckState {
    Pending,
    Passed,
    Failed,
    ActionRequired,
}

/// 一条针对某个提交的检查或提交状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObservedCheck {
    pub name: String,
    pub source: CheckSource,
    pub state: CheckState,
    pub head_sha: String,
}

/// 当前分支保护要求的必需检查清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RequiredChecks {
    /// 已取得清单；空列表表示已核实没有必需检查。
    Known(Vec<String>),
    /// 权限不足，取不到必需检查清单。
    PermissionDenied,
    /// 其它原因取不到必需检查清单。
    Unavailable(String),
}

impl RequiredChecks {
    /// 排序去重；只有明确拿到清单时才返回 `Some`。
    fn normalized_names(&self) -> Option<Vec<String>> {
        match self {
            Self::Known(names) => {
                let mut names: Vec<String> = names
                    .iter()
                    .filter(|n| !n.trim().is_empty())
                    .cloned()
                    .collect();
                names.sort();
                names.dedup();
                Some(names)
            }
            Self::PermissionDenied | Self::Unavailable(_) => None,
        }
    }
}

/// 当前提交检查列表的读取完整度。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CheckVisibility {
    Complete,
    /// 读取不完整；看不见的检查不能被当成通过。
    Incomplete(String),
}

/// GitHub 返回的合并状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GitHubMergeState {
    Clean,
    HasHooks,
    Blocked,
    Behind,
    Draft,
    Unstable,
    Conflicting,
    Unknown,
}

impl GitHubMergeState {
    pub(crate) fn from_gh(mergeable: &str, merge_state: &str) -> Self {
        let mergeable = mergeable.trim().to_ascii_uppercase();
        let merge_state = merge_state.trim().to_ascii_uppercase();
        if mergeable == "CONFLICTING" || merge_state == "DIRTY" {
            return Self::Conflicting;
        }
        match merge_state.as_str() {
            "CLEAN" => Self::Clean,
            "HAS_HOOKS" => Self::HasHooks,
            "BLOCKED" => Self::Blocked,
            "BEHIND" => Self::Behind,
            "DRAFT" => Self::Draft,
            "UNSTABLE" => Self::Unstable,
            _ => Self::Unknown,
        }
    }
}

/// 一次 PR 检查读取的快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrCheckSnapshot {
    pub repository: String,
    pub pull_request: u64,
    pub head_sha: String,
    pub required: RequiredChecks,
    pub checks: Vec<ObservedCheck>,
    pub visibility: CheckVisibility,
    pub merge_state: GitHubMergeState,
}

/// 必需检查不能认定通过的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RequiredGapReason {
    PermissionDenied,
    ListUnavailable(String),
    ChecksUnreadable(String),
}

impl RequiredGapReason {
    fn label(&self) -> String {
        match self {
            Self::PermissionDenied => "缺少必需检查清单（权限不足）".to_owned(),
            Self::ListUnavailable(reason) => format!("缺少必需检查清单（{reason}）"),
            Self::ChecksUnreadable(reason) => format!("检查列表读取不完整（{reason}）"),
        }
    }
}

/// 必需检查还没全部通过的明细。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequiredGap {
    pub reasons: Vec<RequiredGapReason>,
    pub missing: Vec<String>,
    pub pending: Vec<String>,
    pub failed: Vec<String>,
    pub action_required: Vec<String>,
}

impl RequiredGap {
    fn new(reasons: Vec<RequiredGapReason>) -> Self {
        Self {
            reasons,
            missing: Vec::new(),
            pending: Vec::new(),
            failed: Vec::new(),
            action_required: Vec::new(),
        }
    }

    fn has_definite_block(&self) -> bool {
        !self.missing.is_empty()
            || !self.pending.is_empty()
            || !self.failed.is_empty()
            || !self.action_required.is_empty()
    }
}

/// 必需检查的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RequiredOutcome {
    Passed { checks: Vec<String> },
    NotRequired,
    Incomplete(RequiredGap),
}

/// 一条需要人工处理的检查。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ActionItem {
    pub name: String,
    pub source: CheckSource,
    /// `None` 表示必需检查清单本身不可用，无法区分必需与可选。
    pub required: Option<bool>,
}

/// 合并受阻的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeBlocker {
    Conflicting,
    BehindBase,
    Draft,
    BranchProtection,
    RequiredChecksNotPassed,
    Unstable,
}

impl MergeBlocker {
    fn label(&self) -> &'static str {
        match self {
            Self::Conflicting => "与目标分支冲突",
            Self::BehindBase => "目标分支有更新，需要先同步",
            Self::Draft => "还是草稿 PR",
            Self::BranchProtection => "分支保护规则还没满足",
            Self::RequiredChecksNotPassed => "必需检查还没全部通过",
            Self::Unstable => "还有检查在运行或失败",
        }
    }
}

/// 能否合并的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeReadiness {
    Ready,
    Blocked(Vec<MergeBlocker>),
    Unknown(String),
}

/// “必需检查已通过”提醒；只携带数据，不包含批准、合并或评论动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequiredPassedNotice {
    pub repository: String,
    pub pull_request: u64,
    pub head_sha: String,
    pub passed_required: Vec<String>,
    /// 仍在等待人工处理的可选检查。
    pub waiting_optional: Vec<ActionItem>,
}

/// 一次分类结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrCheckReport {
    pub required: RequiredOutcome,
    pub needs_action: Vec<ActionItem>,
    pub merge: MergeReadiness,
    pub notification: Option<RequiredPassedNotice>,
}

/// 持续关注时保存的每个 PR 的状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CheckWatchState {
    prs: BTreeMap<(String, u64), WatchedPr>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct WatchedPr {
    head_sha: String,
    /// 已经被新提交取代的提交，迟到的旧快照不能把当前提交改回去。
    superseded: BTreeSet<String>,
    /// 当前提交上见过未通过状态的必需检查集合。
    observed_not_passed: BTreeSet<Vec<String>>,
    /// 当前提交上已经提醒过通过的必需检查集合。
    notified_passed: BTreeSet<Vec<String>>,
}

/// 持续关注的一次判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WatchEvaluation {
    pub report: PrCheckReport,
    /// 快照属于已经被新提交取代的旧提交；调用方应忽略这次结果。
    pub stale: bool,
}

/// 对一次快照做分类，不修改关注状态。
pub(crate) fn classify(snapshot: &PrCheckSnapshot) -> PrCheckReport {
    let current: Vec<&ObservedCheck> = snapshot
        .checks
        .iter()
        .filter(|check| check.head_sha == snapshot.head_sha)
        .collect();
    let required_names = snapshot.required.normalized_names();
    let required_set: Option<BTreeSet<String>> = required_names
        .as_ref()
        .map(|names| names.iter().cloned().collect());
    let needs_action = action_items(&current, required_set.as_ref());
    let required = required_outcome(snapshot, &current, required_names.as_deref());
    let merge = merge_readiness(&snapshot.merge_state, &required);
    PrCheckReport {
        required,
        needs_action,
        merge,
        notification: None,
    }
}

/// 按仓库、PR、当前提交和适用必需集合判断是否发出提醒。
pub(crate) fn evaluate_watch(
    state: &mut CheckWatchState,
    snapshot: &PrCheckSnapshot,
) -> WatchEvaluation {
    let mut report = classify(snapshot);
    let entry = state
        .prs
        .entry((snapshot.repository.clone(), snapshot.pull_request))
        .or_default();
    if snapshot.head_sha.is_empty() {
        return WatchEvaluation {
            report,
            stale: false,
        };
    }
    if entry.head_sha != snapshot.head_sha {
        if entry.superseded.contains(&snapshot.head_sha) {
            return WatchEvaluation {
                report,
                stale: true,
            };
        }
        if !entry.head_sha.is_empty() {
            entry.superseded.insert(std::mem::take(&mut entry.head_sha));
        }
        entry.head_sha = snapshot.head_sha.clone();
        entry.observed_not_passed.clear();
        entry.notified_passed.clear();
    }
    let Some(required_names) = snapshot.required.normalized_names() else {
        return WatchEvaluation {
            report,
            stale: false,
        };
    };
    if required_names.is_empty() {
        return WatchEvaluation {
            report,
            stale: false,
        };
    }
    if matches!(&report.required, RequiredOutcome::Passed { .. }) {
        let was_not_passed = entry.observed_not_passed.remove(&required_names);
        let first_notice = entry.notified_passed.insert(required_names.clone());
        if was_not_passed && first_notice {
            let waiting_optional = report
                .needs_action
                .iter()
                .filter(|item| item.required == Some(false))
                .cloned()
                .collect();
            report.notification = Some(RequiredPassedNotice {
                repository: snapshot.repository.clone(),
                pull_request: snapshot.pull_request,
                head_sha: snapshot.head_sha.clone(),
                passed_required: required_names,
                waiting_optional,
            });
        }
    } else if let RequiredOutcome::Incomplete(gap) = &report.required {
        let running_or_failed =
            !gap.pending.is_empty() || !gap.failed.is_empty() || !gap.action_required.is_empty();
        if running_or_failed {
            entry.notified_passed.remove(&required_names);
        }
        if gap.has_definite_block() {
            entry.observed_not_passed.insert(required_names);
        }
    }
    WatchEvaluation {
        report,
        stale: false,
    }
}

fn action_items(
    current: &[&ObservedCheck],
    required: Option<&BTreeSet<String>>,
) -> Vec<ActionItem> {
    let mut items: Vec<ActionItem> = current
        .iter()
        .filter(|check| check.state == CheckState::ActionRequired)
        .map(|check| ActionItem {
            name: check.name.clone(),
            source: check.source.clone(),
            required: required.map(|names| names.contains(check.name.as_str())),
        })
        .collect();
    items.sort();
    items.dedup();
    items
}

fn required_outcome(
    snapshot: &PrCheckSnapshot,
    current: &[&ObservedCheck],
    required_names: Option<&[String]>,
) -> RequiredOutcome {
    let mut reasons = Vec::new();
    match &snapshot.required {
        RequiredChecks::Known(_) => {}
        RequiredChecks::PermissionDenied => reasons.push(RequiredGapReason::PermissionDenied),
        RequiredChecks::Unavailable(reason) => {
            reasons.push(RequiredGapReason::ListUnavailable(reason.clone()));
        }
    }
    if let CheckVisibility::Incomplete(reason) = &snapshot.visibility {
        reasons.push(RequiredGapReason::ChecksUnreadable(reason.clone()));
    }
    let Some(names) = required_names else {
        return RequiredOutcome::Incomplete(RequiredGap::new(reasons));
    };
    if names.is_empty() {
        return RequiredOutcome::NotRequired;
    }
    let mut gap = RequiredGap::new(reasons);
    for name in names {
        let matching: Vec<&ObservedCheck> = current
            .iter()
            .copied()
            .filter(|check| check.name == *name)
            .collect();
        if matching.is_empty() {
            gap.missing.push(name.clone());
        } else if matching.iter().any(|c| c.state == CheckState::Failed) {
            gap.failed.push(name.clone());
        } else if matching
            .iter()
            .any(|c| c.state == CheckState::ActionRequired)
        {
            gap.action_required.push(name.clone());
        } else if matching.iter().any(|c| c.state == CheckState::Pending) {
            gap.pending.push(name.clone());
        }
    }
    if gap.reasons.is_empty() && !gap.has_definite_block() {
        RequiredOutcome::Passed {
            checks: names.to_vec(),
        }
    } else {
        RequiredOutcome::Incomplete(gap)
    }
}

fn merge_readiness(state: &GitHubMergeState, required: &RequiredOutcome) -> MergeReadiness {
    if matches!(state, GitHubMergeState::Unknown) {
        return MergeReadiness::Unknown("GitHub 还在计算合并状态".to_owned());
    }
    let mut blockers = Vec::new();
    match state {
        GitHubMergeState::Conflicting => blockers.push(MergeBlocker::Conflicting),
        GitHubMergeState::Behind => blockers.push(MergeBlocker::BehindBase),
        GitHubMergeState::Draft => blockers.push(MergeBlocker::Draft),
        GitHubMergeState::Blocked => blockers.push(MergeBlocker::BranchProtection),
        GitHubMergeState::Unstable => blockers.push(MergeBlocker::Unstable),
        GitHubMergeState::Clean | GitHubMergeState::HasHooks | GitHubMergeState::Unknown => {}
    }
    match required {
        RequiredOutcome::Passed { .. } | RequiredOutcome::NotRequired => {}
        RequiredOutcome::Incomplete(gap) if gap.has_definite_block() => {
            blockers.push(MergeBlocker::RequiredChecksNotPassed);
        }
        RequiredOutcome::Incomplete(_) if blockers.is_empty() => {
            return MergeReadiness::Unknown("无法确认必需检查是否通过".to_owned());
        }
        RequiredOutcome::Incomplete(_) => {}
    }
    if blockers.is_empty() {
        MergeReadiness::Ready
    } else {
        MergeReadiness::Blocked(blockers)
    }
}

/// 把分类结果排成给人看的中文文本。
pub(crate) fn format_report(snapshot: &PrCheckSnapshot, report: &PrCheckReport) -> String {
    let mut lines = vec![
        format!(
            "PR {}#{}（提交 {}）",
            snapshot.repository, snapshot.pull_request, snapshot.head_sha
        ),
        format!("必需检查：{}", format_required(&report.required)),
    ];
    if report.needs_action.is_empty() {
        lines.push("需要人工处理：无".to_owned());
    } else {
        lines.push("需要人工处理：".to_owned());
        lines.extend(
            report
                .needs_action
                .iter()
                .map(|item| format!("- {}", format_action_item(item))),
        );
    }
    lines.push(format!("能否合并：{}", format_merge(&report.merge)));
    if let Some(notice) = &report.notification {
        lines.push(format!(
            "关注提醒：{}#{}（提交 {}）必需检查已通过（{}）",
            notice.repository,
            notice.pull_request,
            notice.head_sha,
            notice.passed_required.join("、")
        ));
        if notice.waiting_optional.is_empty() {
            lines.push("仍待处理的可选检查：无".to_owned());
        } else {
            lines.push("仍待处理的可选检查：".to_owned());
            lines.extend(
                notice
                    .waiting_optional
                    .iter()
                    .map(|item| format!("- {}", format_action_item(item))),
            );
        }
    }
    lines.join("\n")
}

fn format_required(outcome: &RequiredOutcome) -> String {
    match outcome {
        RequiredOutcome::Passed { checks } => format!("已通过（{}）", checks.join("、")),
        RequiredOutcome::NotRequired => "无需必需检查（已核实分支保护没有必需检查）".to_owned(),
        RequiredOutcome::Incomplete(gap) => {
            let mut parts: Vec<String> = gap.reasons.iter().map(RequiredGapReason::label).collect();
            if !gap.missing.is_empty() {
                parts.push(format!("预期检查还没出现：{}", gap.missing.join("、")));
            }
            if !gap.pending.is_empty() {
                parts.push(format!("仍在运行：{}", gap.pending.join("、")));
            }
            if !gap.failed.is_empty() {
                parts.push(format!("失败：{}", gap.failed.join("、")));
            }
            if !gap.action_required.is_empty() {
                parts.push(format!("需要人工处理：{}", gap.action_required.join("、")));
            }
            format!("无法确认（{}）", parts.join("；"))
        }
    }
}

fn format_merge(readiness: &MergeReadiness) -> String {
    match readiness {
        MergeReadiness::Ready => "可以合并".to_owned(),
        MergeReadiness::Blocked(blockers) => {
            let labels: Vec<&str> = blockers.iter().map(MergeBlocker::label).collect();
            format!("暂不可合并（{}）", labels.join("；"))
        }
        MergeReadiness::Unknown(reason) => format!("无法判断（{reason}）"),
    }
}

fn format_action_item(item: &ActionItem) -> String {
    let required = match item.required {
        Some(true) => "必需",
        Some(false) => "可选",
        None => "必需性未知",
    };
    format!("{}（{}，{required}）", item.name, item.source.label())
}

#[cfg(test)]
mod tests {
    use super::*;
    use CheckState::{ActionRequired, Failed, Passed, Pending};
    fn check(n: &str, source: CheckSource, s: CheckState, sha: &str) -> ObservedCheck {
        let (name, head_sha) = (n.into(), sha.into());
        ObservedCheck {
            name,
            source,
            state: s,
            head_sha,
        }
    }
    fn gh(n: &str, s: CheckState, sha: &str) -> ObservedCheck {
        check(n, CheckSource::GitHubActions, s, sha)
    }
    fn app(n: &str, app: &str, s: CheckState, sha: &str) -> ObservedCheck {
        check(n, CheckSource::OtherApp(app.into()), s, sha)
    }
    fn snap(required: RequiredChecks, checks: Vec<ObservedCheck>) -> PrCheckSnapshot {
        PrCheckSnapshot {
            repository: "o/r".into(),
            pull_request: 7,
            head_sha: "head1".into(),
            required,
            checks,
            visibility: CheckVisibility::Complete,
            merge_state: GitHubMergeState::Clean,
        }
    }
    fn req(names: &[&str]) -> RequiredChecks {
        RequiredChecks::Known(names.iter().map(|n| n.to_string()).collect())
    }
    fn gap(report: &PrCheckReport) -> &RequiredGap {
        match &report.required {
            RequiredOutcome::Incomplete(gap) => gap,
            other => panic!("expected incomplete, got {other:?}"),
        }
    }
    fn notified(state: &mut CheckWatchState, snap: &PrCheckSnapshot) -> bool {
        evaluate_watch(state, snap).report.notification.is_some()
    }
    #[test]
    fn sources_and_optional_action_are_separate_from_required() {
        let mut s = snap(req(&["ci"]), vec![gh("ci", Passed, "head1")]);
        s.checks
            .push(app("deploy", "sentry", ActionRequired, "head1"));
        let report = classify(&s);
        assert!(matches!(&report.required, RequiredOutcome::Passed { .. }));
        assert_eq!(report.needs_action.len(), 1);
        let item = &report.needs_action[0];
        assert_eq!(item.source, CheckSource::OtherApp("sentry".into()));
        assert_eq!(item.required, Some(false));
        assert_eq!(report.merge, MergeReadiness::Ready);
        let text = format_report(&s, &report);
        assert!(text.contains("必需检查：已通过（ci）"));
        assert!(text.contains("deploy（其它应用（sentry），可选）"));
    }
    #[test]
    fn required_running_to_passed_notifies_once_with_optional_action_items() {
        let mut pending = snap(req(&["ci"]), vec![gh("ci", Pending, "head1")]);
        pending
            .checks
            .push(app("deploy", "sentry", ActionRequired, "head1"));
        pending.checks.push(gh("approve", ActionRequired, "head1"));
        pending.merge_state = GitHubMergeState::Blocked;
        let mut state = CheckWatchState::default();
        let first = evaluate_watch(&mut state, &pending);
        assert!(first.report.notification.is_none());
        assert_eq!(gap(&first.report).pending, vec!["ci".to_owned()]);
        let mut passed = pending.clone();
        passed.checks[0].state = Passed;
        let second = evaluate_watch(&mut state, &passed);
        let notice = second.report.notification.as_ref().expect("notice");
        assert_eq!(notice.passed_required, vec!["ci".to_owned()]);
        assert_eq!(notice.waiting_optional[0].name, "approve");
        assert_eq!(notice.waiting_optional[1].name, "deploy");
        assert!(matches!(&second.report.merge, MergeReadiness::Blocked(_)));
        let mut restarted = state.clone();
        assert!(!notified(&mut state, &passed) && !notified(&mut restarted, &passed));
    }
    #[test]
    fn late_success_on_old_head_does_not_unlock_new_head() {
        let mut state = CheckWatchState::default();
        let mut old = snap(req(&["ci"]), vec![gh("ci", Pending, "head1")]);
        old.merge_state = GitHubMergeState::Blocked;
        assert!(!notified(&mut state, &old));
        let mut new = old.clone();
        new.head_sha = "head2".into();
        new.checks = vec![gh("ci", Pending, "head2")];
        assert!(!notified(&mut state, &new));
        let mut late = old.clone();
        late.checks = vec![gh("ci", Passed, "head1")];
        let stale = evaluate_watch(&mut state, &late);
        assert!(stale.stale);
        assert!(stale.report.notification.is_none());
        let mut mixed = snap(req(&["ci"]), vec![gh("ci", Passed, "head1")]);
        mixed.checks.push(gh("ci", Pending, "head2"));
        mixed.head_sha = "head2".into();
        let current = evaluate_watch(&mut state, &mixed);
        assert_eq!(gap(&current.report).pending, vec!["ci".to_owned()]);
        assert!(current.report.notification.is_none());
    }
    #[test]
    fn gaps_failures_and_verified_empty_list() {
        let passed = gh("ci", Passed, "head1");
        let denied = snap(RequiredChecks::PermissionDenied, vec![passed.clone()]);
        let report = classify(&denied);
        assert!(matches!(
            gap(&report).reasons.as_slice(),
            [RequiredGapReason::PermissionDenied]
        ));
        assert!(format_required(&report.required).contains("权限不足"));
        assert!(matches!(&report.merge, MergeReadiness::Unknown(_)));
        let unavailable = snap(
            RequiredChecks::Unavailable("rate limited".into()),
            vec![passed.clone()],
        );
        let report = classify(&unavailable);
        assert!(matches!(
            gap(&report).reasons.as_slice(),
            [RequiredGapReason::ListUnavailable(_)]
        ));
        let missing = snap(req(&["ci", "lint"]), vec![passed.clone()]);
        let report = classify(&missing);
        assert_eq!(gap(&report).missing, vec!["lint".to_owned()]);
        assert!(format_required(&report.required).contains("预期检查还没出现：lint"));
        assert!(matches!(&report.merge, MergeReadiness::Blocked(_)));
        let mut unreadable = snap(req(&["ci"]), vec![passed]);
        unreadable.visibility = CheckVisibility::Incomplete("timeout".into());
        let report = classify(&unreadable);
        assert!(matches!(
            gap(&report).reasons.as_slice(),
            [RequiredGapReason::ChecksUnreadable(_)]
        ));
        assert!(matches!(&report.merge, MergeReadiness::Unknown(_)));
        assert!(format_required(&report.required).contains("检查列表读取不完整（timeout）"));
        let failed = snap(req(&["ci"]), vec![gh("ci", Failed, "head1")]);
        let report = classify(&failed);
        assert_eq!(gap(&report).failed, vec!["ci".to_owned()]);
        assert!(matches!(&report.merge, MergeReadiness::Blocked(_)));
        assert!(format_required(&report.required).contains("失败：ci"));
        let none = snap(req(&[]), vec![gh("ci", Failed, "head1")]);
        let mut state = CheckWatchState::default();
        let evaluation = evaluate_watch(&mut state, &none);
        assert_eq!(evaluation.report.required, RequiredOutcome::NotRequired);
        assert!(evaluation.report.notification.is_none());
        assert!(format_required(&evaluation.report.required).contains("已核实"));
    }
}
