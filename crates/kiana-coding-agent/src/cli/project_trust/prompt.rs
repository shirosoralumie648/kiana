//! Localized presentation for the built-in trust prompt. The trust resolver
//! still receives the exact opaque option it supplied, including both updates
//! for a parent decision. Extension-defined selectors pass through unchanged.
use super::{ProjectTrustOptions, StartupSelectorOption, show_startup_selector};
use kiana_config::trust::manager::{ProjectTrustOption, get_project_trust_options};
use kiana_config::trust::project_trust::format_project_trust_prompt;

pub(crate) enum Choice {
    Decision(ProjectTrustOption),
    Toggle,
}

fn display_path(path: &str) -> String {
    path.chars()
        .map(|ch| if ch.is_control() { '�' } else { ch })
        .collect()
}

pub(crate) fn title(cwd: &str) -> String {
    format!(
        "信任这个项目吗？\n{}\n\n信任后可加载项目指令、设置和 MCP，安装缺失的项目包并执行项目扩展。",
        display_path(cwd)
    )
}

pub(crate) fn choices(cwd: &str, advanced: bool) -> Vec<StartupSelectorOption<Choice>> {
    let mut rows = Vec::new();
    for option in get_project_trust_options(cwd, true) {
        let label = match (advanced, option.trusted, option.updates.len()) {
            (false, true, 1) => "信任这个文件夹".into(),
            (false, true, 0) => "仅本次信任".into(),
            (false, false, 1) => "不信任".into(),
            (true, false, 0) => "仅本次不信任".into(),
            (true, true, 2) => {
                let Some(parent) = &option.saved_path else {
                    continue;
                };
                format!("信任父文件夹（{}）", display_path(parent))
            }
            _ => continue,
        };
        rows.push(StartupSelectorOption {
            label,
            value: Choice::Decision(option),
        });
    }
    rows.push(StartupSelectorOption {
        label: if advanced { "返回" } else { "更多…" }.into(),
        value: Choice::Toggle,
    });
    rows
}

pub(super) async fn select(
    options: &ProjectTrustOptions,
    prompt: String,
    labels: Vec<String>,
) -> Option<String> {
    let settings = &options.settings_manager;
    let cwd = &options.cwd;
    if prompt != format_project_trust_prompt(cwd)
        || !get_project_trust_options(cwd, true)
            .iter()
            .map(|option| &option.label)
            .eq(labels.iter())
    {
        let entries = labels
            .into_iter()
            .map(|label| StartupSelectorOption {
                label: label.clone(),
                value: label,
            })
            .collect();
        return show_startup_selector(settings, &prompt, entries).await;
    }

    let mut advanced = false;
    loop {
        match show_startup_selector(settings, &title(cwd), choices(cwd, advanced)).await? {
            Choice::Decision(option) => return Some(option.label),
            Choice::Toggle => advanced = !advanced,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_and_more_menus_roundtrip_all_resolution_updates() {
        let path = std::env::temp_dir().join("test-project");
        let cwd = path.to_string_lossy();
        let first = choices(&cwd, false);
        assert_eq!(
            first
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            ["信任这个文件夹", "仅本次信任", "不信任", "更多…"]
        );
        let mapped = first
            .into_iter()
            .chain(choices(&cwd, true))
            .filter_map(|row| match row.value {
                Choice::Decision(choice) => Some(choice),
                Choice::Toggle => None,
            })
            .collect::<Vec<_>>();
        let expected = get_project_trust_options(&cwd, true);
        assert_eq!(mapped.len(), expected.len());
        for option in expected {
            assert!(mapped.contains(&option), "missing {option:?}");
        }
        assert!(!title("/tmp/\u{1b}[35mrepo").contains('\u{1b}'));
    }
}
