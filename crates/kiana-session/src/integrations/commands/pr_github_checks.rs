//! GitHub 检查与目标分支规则的只读查询。
use super::*;
use crate::integrations::commands::pr_checks::{
    CheckSource, CheckState, CheckVisibility, ObservedCheck, RequiredCheck, RequiredChecks,
};

pub(super) async fn fetch_required_checks(
    gh: &dyn GitRunner,
    cwd: &Path,
    repository: &str,
    base_ref: &str,
    cancel: &CancellationToken,
) -> Result<RequiredChecks, String> {
    let endpoint = format!(
        "repos/{repository}/branches/{}/protection/required_status_checks",
        encode_path_segment(base_ref)
    );
    let args = ["api", endpoint.as_str()];
    let output = match gh.run(cwd, &args, GH_REQUIRED_LIMIT, cancel).await {
        Ok(output) => output,
        Err(GitError::Cancelled) => return Err("gh api cancelled".to_owned()),
        Err(GitError::Spawn(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("GitHub CLI (gh) not found".to_owned());
        }
        Err(error) => {
            return Ok(RequiredChecks::Unavailable(format!(
                "gh api 调用失败：{error}"
            )));
        }
    };
    let protection = required_checks_from_api(
        output.success(),
        &output.stdout,
        &output.stderr,
        output.truncated,
    );
    let endpoint = format!(
        "repos/{repository}/rules/branches/{}?per_page=100",
        encode_path_segment(base_ref)
    );
    let rules = match gh
        .run(
            cwd,
            &["api", &endpoint, "--paginate", "--slurp"],
            GH_CHECKS_VIEW_LIMIT,
            cancel,
        )
        .await
    {
        Ok(output) if output.success() && !output.truncated => parse_rules(&output.stdout),
        Ok(output) if output.truncated => {
            RequiredChecks::Unavailable("生效规则集输出超过读取上限".into())
        }
        Ok(output) => {
            let detail = String::from_utf8_lossy(&output.stderr);
            if detail.to_ascii_lowercase().contains("403")
                || detail.to_ascii_lowercase().contains("forbidden")
            {
                RequiredChecks::PermissionDenied
            } else {
                RequiredChecks::Unavailable(format!("读取生效规则集失败：{}", detail.trim()))
            }
        }
        Err(GitError::Cancelled) => return Err("gh api cancelled".into()),
        Err(error) => RequiredChecks::Unavailable(format!("读取生效规则集失败：{error}")),
    };
    Ok(match (protection, rules) {
        (RequiredChecks::Known(mut a), RequiredChecks::Known(b)) => {
            a.extend(b);
            RequiredChecks::Known(a)
        }
        (RequiredChecks::PermissionDenied, _) | (_, RequiredChecks::PermissionDenied) => {
            RequiredChecks::PermissionDenied
        }
        (RequiredChecks::Unavailable(reason), _) | (_, RequiredChecks::Unavailable(reason)) => {
            RequiredChecks::Unavailable(reason)
        }
    })
}

fn required_checks_from_api(
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
    truncated: bool,
) -> RequiredChecks {
    if success {
        if truncated {
            return RequiredChecks::Unavailable("必需检查清单输出超过读取上限".to_owned());
        }
        return parse_required_checks(stdout);
    }
    let stdout_text = String::from_utf8_lossy(stdout);
    let stderr_text = String::from_utf8_lossy(stderr);
    let lower = format!("{stdout_text}\n{stderr_text}").to_ascii_lowercase();
    if lower.contains("branch not protected") {
        return RequiredChecks::Known(Vec::new());
    }
    if lower.contains("must have admin rights")
        || lower.contains("resource not accessible")
        || lower.contains("forbidden")
        || lower.contains("http 403")
    {
        return RequiredChecks::PermissionDenied;
    }
    let message = if stderr_text.trim().is_empty() {
        stdout_text.trim()
    } else {
        stderr_text.trim()
    };
    RequiredChecks::Unavailable(format!("读取必需检查清单失败：{message}"))
}

pub(super) fn parse_required_checks(bytes: &[u8]) -> RequiredChecks {
    #[derive(Deserialize)]
    struct Protection {
        contexts: Option<Vec<String>>,
        checks: Option<Vec<ProtectionCheck>>,
    }
    #[derive(Deserialize)]
    struct ProtectionCheck {
        context: String,
        app_id: serde_json::Value,
    }
    match serde_json::from_slice::<Protection>(bytes) {
        Ok(p) => {
            let checks = match (p.contexts, p.checks) {
                (contexts, Some(checks)) => {
                    let mut result = Vec::new();
                    for c in checks {
                        let app_id = if c.app_id.is_null() || c.app_id.as_i64() == Some(-1) {
                            None
                        } else if let Some(id) = c.app_id.as_u64().filter(|id| *id > 0) {
                            Some(id)
                        } else {
                            return RequiredChecks::Unavailable("分支保护应用身份无效".into());
                        };
                        result.push(RequiredCheck {
                            name: c.context,
                            app_id,
                        });
                    }
                    for name in contexts.unwrap_or_default() {
                        if !result.iter().any(|c| c.name == name) {
                            return RequiredChecks::Unavailable(format!(
                                "分支保护缺少检查 {name} 的应用身份"
                            ));
                        }
                    }
                    result
                }
                (Some(contexts), None) if contexts.is_empty() => Vec::new(),
                (Some(_), None) => {
                    return RequiredChecks::Unavailable("分支保护未返回检查应用身份".into());
                }
                (None, None) => {
                    return RequiredChecks::Unavailable("分支保护没有返回检查清单".into());
                }
            };
            if checks.iter().any(|c| c.name.trim().is_empty()) {
                return RequiredChecks::Unavailable("分支保护检查名称为空".into());
            }
            RequiredChecks::Known(checks)
        }
        Err(error) => RequiredChecks::Unavailable(format!("必需检查清单 JSON 无效：{error}")),
    }
}

pub(super) fn parse_rules(bytes: &[u8]) -> RequiredChecks {
    #[derive(Deserialize)]
    struct Rule {
        #[serde(rename = "type")]
        kind: String,
        parameters: Option<serde_json::Value>,
    }
    #[derive(Deserialize)]
    struct Parameters {
        required_status_checks: Vec<RuleCheck>,
    }
    #[derive(Deserialize)]
    struct RuleCheck {
        context: String,
        integration_id: Option<i64>,
    }
    let pages: Vec<Vec<Rule>> = match serde_json::from_slice(bytes) {
        Ok(pages) => pages,
        Err(error) => return RequiredChecks::Unavailable(format!("生效规则集 JSON 无效：{error}")),
    };
    if pages.is_empty() {
        return RequiredChecks::Unavailable("生效规则集没有返回页面".into());
    }
    let mut checks = Vec::new();
    for rule in pages
        .into_iter()
        .flatten()
        .filter(|rule| rule.kind == "required_status_checks")
    {
        let Some(parameters) = rule
            .parameters
            .and_then(|value| serde_json::from_value::<Parameters>(value).ok())
        else {
            return RequiredChecks::Unavailable("生效规则集缺少必需检查参数".into());
        };
        for check in parameters.required_status_checks {
            if check.context.trim().is_empty() {
                return RequiredChecks::Unavailable("规则集检查名称为空".into());
            }
            let app_id = match check.integration_id {
                None | Some(-1) => None,
                Some(id) if id > 0 => Some(id as u64),
                Some(_) => return RequiredChecks::Unavailable("规则集应用身份无效".into()),
            };
            checks.push(RequiredCheck {
                name: check.context,
                app_id,
            });
        }
    }
    RequiredChecks::Known(checks)
}

const ROLLUP_QUERY: &str = r#"query($owner: String!, $name: String!, $sha: GitObjectID!, $endCursor: String) {
 repository(owner: $owner, name: $name) { object(oid: $sha) { ... on Commit {
  statusCheckRollup { contexts(first: 100, after: $endCursor) {
   nodes { __typename ... on CheckRun { name status conclusion detailsUrl checkSuite { app { databaseId slug } } } ... on StatusContext { context state creator { login } } }
   pageInfo { hasNextPage endCursor }
  } }
 } } }
}"#;

pub(super) async fn fetch_check_rollup(
    gh: &dyn GitRunner,
    cwd: &Path,
    repository: &str,
    sha: &str,
    cancel: &CancellationToken,
) -> Result<(Vec<ObservedCheck>, CheckVisibility), String> {
    let Some((owner, name)) = repository.split_once('/') else {
        return Err("invalid repository".into());
    };
    let owner_arg = format!("owner={owner}");
    let name_arg = format!("name={name}");
    let sha_arg = format!("sha={sha}");
    let query_arg = format!("query={ROLLUP_QUERY}");
    let result = gh
        .run(
            cwd,
            &[
                "api",
                "graphql",
                "--paginate",
                "--slurp",
                "-f",
                &query_arg,
                "-f",
                &owner_arg,
                "-f",
                &name_arg,
                "-f",
                &sha_arg,
            ],
            GH_CHECKS_VIEW_LIMIT,
            cancel,
        )
        .await;
    let output = match result {
        Err(GitError::Cancelled) => return Err("gh api cancelled".into()),
        Err(error) => {
            return Ok((
                vec![],
                CheckVisibility::Incomplete(format!("检查列表读取失败：{error}")),
            ));
        }
        Ok(output) => output,
    };
    if !output.success() || output.truncated {
        return Ok((
            vec![],
            CheckVisibility::Incomplete("检查列表读取失败或超过读取上限".into()),
        ));
    }
    Ok(parse_rollup(&output.stdout, sha))
}

pub(super) fn parse_rollup(bytes: &[u8], sha: &str) -> (Vec<ObservedCheck>, CheckVisibility) {
    #[derive(Deserialize)]
    struct Page {
        data: Option<Data>,
        errors: Option<Vec<serde_json::Value>>,
    }
    #[derive(Deserialize)]
    struct Data {
        repository: Option<Repository>,
    }
    #[derive(Deserialize)]
    struct Repository {
        object: Option<Commit>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Commit {
        status_check_rollup: Option<Rollup>,
    }
    #[derive(Deserialize)]
    struct Rollup {
        contexts: Contexts,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Contexts {
        nodes: Vec<RawCheck>,
        page_info: PageInfo,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PageInfo {
        has_next_page: bool,
    }
    let pages: Vec<Page> = match serde_json::from_slice(bytes) {
        Ok(pages) => pages,
        Err(_) => {
            return (
                vec![],
                CheckVisibility::Incomplete("检查列表 JSON 无效".into()),
            );
        }
    };
    if pages.is_empty() {
        return (
            vec![],
            CheckVisibility::Incomplete("检查列表没有返回页面".into()),
        );
    }
    let count = pages.len();
    let mut checks = Vec::new();
    for (index, page) in pages.into_iter().enumerate() {
        if page.errors.is_some_and(|e| !e.is_empty()) {
            return (
                checks,
                CheckVisibility::Incomplete("GitHub 返回部分检查错误".into()),
            );
        }
        let Some(contexts) = page
            .data
            .and_then(|d| d.repository)
            .and_then(|r| r.object)
            .and_then(|c| c.status_check_rollup)
            .map(|r| r.contexts)
        else {
            return (
                checks,
                CheckVisibility::Incomplete("GitHub 没有返回检查列表".into()),
            );
        };
        if contexts.page_info.has_next_page != (index + 1 < count) {
            return (
                checks,
                CheckVisibility::Incomplete("检查列表分页不完整".into()),
            );
        }
        for raw in contexts.nodes {
            match observed_check(raw, sha) {
                Some(check) => checks.push(check),
                None => {
                    return (
                        checks,
                        CheckVisibility::Incomplete("检查记录缺少名称".into()),
                    );
                }
            }
        }
    }
    (checks, CheckVisibility::Complete)
}

fn observed_check(raw: RawCheck, head_sha: &str) -> Option<ObservedCheck> {
    if !matches!(raw.typename.as_str(), "CheckRun" | "StatusContext") {
        return None;
    }
    let is_status = raw.typename == "StatusContext"
        || (raw.typename.is_empty() && raw.context.is_some() && raw.name.is_none());
    let primary = if is_status {
        raw.context.as_deref()
    } else {
        raw.name.as_deref()
    };
    let name = primary
        .or(raw.name.as_deref())
        .or(raw.context.as_deref())?
        .to_owned();
    if name.trim().is_empty() {
        return None;
    }
    Some(ObservedCheck {
        name,
        source: check_source(&raw, is_status),
        app_id: raw
            .check_suite
            .as_ref()
            .and_then(|suite| suite.app.as_ref())
            .and_then(|app| app.database_id),
        state: check_state(&raw, is_status),
        head_sha: head_sha.to_owned(),
    })
}

fn check_source(raw: &RawCheck, is_status: bool) -> CheckSource {
    if is_status {
        let login = raw
            .creator
            .as_ref()
            .and_then(|creator| creator.login.as_deref())
            .filter(|login| !login.trim().is_empty())
            .unwrap_or("commit status");
        return CheckSource::OtherApp(login.to_owned());
    }
    let app = raw
        .check_suite
        .as_ref()
        .and_then(|suite| suite.app.as_ref())
        .and_then(|app| app.slug.as_deref())
        .filter(|slug| !slug.trim().is_empty());
    if let Some(app) = app {
        return if app == "github-actions" {
            CheckSource::GitHubActions
        } else {
            CheckSource::OtherApp(app.to_owned())
        };
    }
    if raw
        .workflow_name
        .as_deref()
        .is_some_and(|name| !name.trim().is_empty())
        || raw
            .details_url
            .as_deref()
            .is_some_and(|url| url.contains("/actions/runs/"))
    {
        return CheckSource::GitHubActions;
    }
    CheckSource::OtherApp("check run".to_owned())
}

fn check_state(raw: &RawCheck, is_status: bool) -> CheckState {
    if is_status {
        let state = raw
            .state
            .as_deref()
            .unwrap_or_default()
            .to_ascii_uppercase();
        return match state.as_str() {
            "SUCCESS" => CheckState::Passed,
            "FAILURE" | "ERROR" => CheckState::Failed,
            _ => CheckState::Pending,
        };
    }
    let status = raw
        .status
        .as_deref()
        .unwrap_or_default()
        .to_ascii_uppercase();
    if status != "COMPLETED" {
        return CheckState::Pending;
    }
    let conclusion = raw
        .conclusion
        .as_deref()
        .unwrap_or_default()
        .to_ascii_uppercase();
    match conclusion.as_str() {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => CheckState::Passed,
        "ACTION_REQUIRED" => CheckState::ActionRequired,
        _ => CheckState::Failed,
    }
}

pub(super) fn encode_path_segment(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    encoded
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawCheck {
    #[serde(rename = "__typename")]
    typename: String,
    name: Option<String>,
    context: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    state: Option<String>,
    workflow_name: Option<String>,
    details_url: Option<String>,
    check_suite: Option<RawCheckSuite>,
    creator: Option<RawCreator>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawCheckSuite {
    app: Option<RawApp>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
struct RawApp {
    slug: Option<String>,
    database_id: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawCreator {
    login: Option<String>,
}
