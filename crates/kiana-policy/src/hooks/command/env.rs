//! Environment allowlist and overrides for command hooks.

use std::collections::{BTreeSet, HashMap};

/// 传给 command hook 的默认环境变量，仅包含启动 shell 和工具所需的非敏感变量。
/// [`crate::hooks::HookRunnerConfig::env_allowlist`] 可扩展列表，需避免暴露密钥。
pub const DEFAULT_HOOK_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "PWD",
    "SystemRoot",
    "SYSTEMROOT",
    "COMSPEC",
    "PATHEXT",
    "WINDIR",
];

/// 构造白名单过滤后的环境变量。
///
/// 纯函数：`source` 是父进程环境（生产路径传 `std::env::vars()`，测试可传任意
/// 集合），`overrides` 覆盖同名变量（本 crate 注入的 `KIANA_*`）。
pub(crate) fn build_hook_environment(
    source: impl IntoIterator<Item = (String, String)>,
    allowlist: &[String],
    overrides: &[(String, String)],
) -> Vec<(String, String)> {
    let allowed: BTreeSet<_> = allowlist
        .iter()
        .map(|name| environment_name(name))
        .collect();
    let mut environment: Vec<(String, String)> = source
        .into_iter()
        .filter(|(name, _)| allowed.contains(&environment_name(name)))
        .collect();

    let mut index: HashMap<_, usize> = environment
        .iter()
        .enumerate()
        .map(|(position, (name, _))| (environment_name(name).into_owned(), position))
        .collect();
    for (name, value) in overrides {
        let key = environment_name(name);
        if let Some(position) = index.get(key.as_ref()).copied() {
            environment[position].1 = value.clone();
        } else {
            index.insert(key.into_owned(), environment.len());
            environment.push((name.clone(), value.clone()));
        }
    }
    environment
}

fn environment_name(name: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(windows) {
        name.to_ascii_uppercase().into()
    } else {
        name.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_is_filtered_to_the_allowlist_and_overrides_win() {
        let source = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("HOME".to_string(), "/home/u".to_string()),
            ("KIANA_SECRET".to_string(), "s3cret".to_string()),
        ];
        let allowlist = vec!["PATH".to_string(), "HOME".to_string()];
        let overrides = vec![
            ("HOME".to_string(), "/project".to_string()),
            ("KIANA_PROJECT_DIR".to_string(), "/project".to_string()),
        ];
        let environment = build_hook_environment(source, &allowlist, &overrides);
        let map: HashMap<_, _> = environment.into_iter().collect();
        assert_eq!(map.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(map.get("HOME").map(String::as_str), Some("/project"));
        assert_eq!(
            map.get("KIANA_PROJECT_DIR").map(String::as_str),
            Some("/project")
        );
        assert!(!map.contains_key("KIANA_SECRET"));
    }

    #[test]
    fn environment_names_follow_platform_case_rules() {
        let environment = build_hook_environment(
            [("Path".to_owned(), "original".to_owned())],
            &["PATH".to_owned()],
            &[("path".to_owned(), "override".to_owned())],
        );
        let expected_name = if cfg!(windows) { "Path" } else { "path" };
        assert_eq!(
            environment,
            [(expected_name.to_owned(), "override".to_owned())]
        );
    }
}
