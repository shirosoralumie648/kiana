//! Read-only reports share the CLI's collectors and formatting.
use super::Ui;
use crate::cli::setup::Output;
use tokio_util::sync::CancellationToken;

const CHANGELOG: &str = include_str!("../../../../CHANGELOG.md");

fn arguments(name: &str, args: &str) -> Result<Vec<String>, String> {
    let words: Vec<String> = args.split_whitespace().map(str::to_owned).collect();
    match name {
        "/doctor" => {
            if words
                .iter()
                .any(|word| word == "--bundle" || word.starts_with("--bundle="))
            {
                return Err("请在终端运行 kiana doctor --bundle 导出诊断包。".into());
            }
        }
        "/stats" => {}
        "/worktree" => {
            if !matches!(
                words
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .as_slice(),
                [] | ["list"] | ["list", "--json"]
            ) {
                return Err("用法：/worktree [list [--json]]".into());
            }
        }
        "/release-notes" | "/changelog" if words.is_empty() => {}
        "/release-notes" | "/changelog" => return Err(format!("用法：{name}")),
        _ => return Err("未知报告命令。".into()),
    }
    Ok(words)
}

fn release_notes(changelog: &str) -> Result<&str, String> {
    let start = changelog
        .match_indices("\n## ")
        .map(|(i, _)| i + 1)
        .find(|&i| {
            !changelog[i..]
                .lines()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("unreleased")
        })
        .ok_or("没有已发布的更新记录。")?;
    let rest = &changelog[start..];
    let end = rest.find("\n## ").unwrap_or(rest.len());
    Ok(rest[..end].trim())
}

fn captured(output: &Output, code: i32) -> Result<String, String> {
    let stdout = output.captured_stdout();
    let stderr = output.captured_stderr();
    if code != 0 {
        let text = format!("{stdout}{stderr}");
        return Err(if text.trim().is_empty() {
            format!("命令失败（{code}）")
        } else {
            text
        });
    }
    Ok(format!("{stdout}{stderr}"))
}

pub(super) async fn report(ui: &Ui, name: &str, args: &str) -> Result<String, String> {
    let mut words = arguments(name, args)?;
    let settings = ui.session.settings_manager();
    let policy = settings.load_policy();
    let agent_dir = settings.agent_dir();
    let cwd = std::path::PathBuf::from(&ui.cwd);
    match name {
        "/doctor" => {
            let (text, _code) =
                crate::doctor::render_doctor_at(&words, false, policy, &agent_dir, &cwd).await?;
            Ok(text)
        }
        "/stats" => {
            // Do not mutate the cache from an in-session read-only command.
            if !words.iter().any(|word| word == "--no-cache") {
                words.push("--no-cache".into());
            }
            tokio::task::spawn_blocking(move || {
                let output = Output::capture();
                let code = match crate::stats_cli::run_at(
                    &words,
                    &agent_dir,
                    &cwd,
                    policy,
                    &output,
                    &CancellationToken::new(),
                ) {
                    Ok(code) => code,
                    Err(exit) => exit.code,
                };
                captured(&output, code)
            })
            .await
            .map_err(|_| "统计任务失败。".to_string())?
        }
        "/worktree" => {
            if words.is_empty() {
                words.push("list".into());
            }
            let output = Output::capture();
            let code = crate::worktree_cli::run_at(
                &words,
                policy.skip_user_project_local,
                &output,
                &cwd,
                &agent_dir,
            )
            .await;
            captured(&output, code)
        }
        "/release-notes" => Ok(release_notes(CHANGELOG)?.to_owned()),
        "/changelog" => Ok(CHANGELOG.to_owned()),
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_read_only_commands() {
        assert!(arguments("/worktree", "").is_ok());
        assert!(arguments("/worktree", "list --json").is_ok());
        assert!(arguments("/worktree", "remove x").is_err());
        assert!(arguments("/doctor", "--bundle /tmp/x").is_err());
        assert!(arguments("/changelog", "extra").is_err());
    }

    #[test]
    fn release_ignores_unreleased_heading() {
        assert_eq!(
            release_notes("# History\n## [Unreleased]\nx\n## [1.0.0]\ny\n## [0.9.0]\nz").unwrap(),
            "## [1.0.0]\ny"
        );
    }
}
