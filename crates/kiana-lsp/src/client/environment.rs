//! Builds the language-server subprocess environment from permitted settings and inherited variables.

use std::ffi::{OsStr, OsString};

use indexmap::IndexMap;
use tokio::process::Command;

const INJECTION_KEYS: &[&str] = &[
    "NODE_OPTIONS",
    "NPM_CONFIG_NODE_OPTIONS",
    "BASH_ENV",
    "ENV",
    "PYTHONSTARTUP",
];

const PRIVATE_KEY_PATTERNS: &[&str] = &["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL", "AUTH"];

pub(super) fn configure(
    command: &mut Command,
    configured: &IndexMap<String, String>,
    removed_env: &[String],
) {
    apply(
        command,
        configured,
        std::env::vars_os().map(|(key, _)| key),
        removed_env,
    );
}

fn apply(
    command: &mut Command,
    configured: &IndexMap<String, String>,
    inherited: impl IntoIterator<Item = OsString>,
    removed_env: &[String],
) {
    for key in inherited {
        if blocked_inherited(&key) {
            command.env_remove(key);
        }
    }
    for key in removed_env {
        if !key.is_empty() && !key.contains(['=', '\0']) {
            command.env_remove(key);
        }
    }

    for (key, value) in configured {
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
            tracing::warn!("Ignoring an invalid language server environment entry");
        } else if blocked_injection(&key.to_ascii_uppercase()) {
            tracing::warn!(
                ?key,
                "Ignoring a language server environment entry that can inject code"
            );
        } else {
            command.env(key, value);
        }
    }
}

fn blocked_inherited(key: &OsStr) -> bool {
    let name = key.to_string_lossy().to_ascii_uppercase();
    blocked_injection(&name)
        || name == "RUSTC_WRAPPER"
        || PRIVATE_KEY_PATTERNS
            .iter()
            .any(|pattern| name.contains(pattern))
}

fn blocked_injection(uppercase_name: &str) -> bool {
    INJECTION_KEYS.contains(&uppercase_name)
        || ["LD_", "DYLD_", "__XPC_DYLD_"]
            .iter()
            .any(|prefix| uppercase_name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_inherited_injection_keys_and_refuses_explicit_overrides() {
        let injection_keys = INJECTION_KEYS.iter().copied().chain([
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "LD_AUDIT",
            "DYLD_INSERT_LIBRARIES",
            "DYLD_FALLBACK_LIBRARY_PATH",
            "__XPC_DYLD_INSERT_LIBRARIES",
        ]);
        let configured: IndexMap<_, _> = injection_keys
            .clone()
            .map(|key| (key.to_ascii_lowercase(), "blocked".to_owned()))
            .collect();
        let mut command = Command::new("server");
        apply(
            &mut command,
            &configured,
            injection_keys.clone().map(OsString::from),
            &[],
        );

        let env: std::collections::HashMap<_, _> = command.as_std().get_envs().collect();
        for key in injection_keys {
            assert_eq!(env.get(OsStr::new(key)), Some(&None), "{key}");
            #[cfg(not(windows))]
            assert!(!env.contains_key(OsStr::new(&key.to_ascii_lowercase())));
        }
    }

    #[test]
    fn explicitly_sets_user_values_and_keeps_filtering_inherited_credentials() {
        let configured_values = [
            ("MY_AUTH_MODE", "offline"),
            ("KIANA_TEST_API_TOKEN", "explicit=test"),
            ("RUSTC_WRAPPER", "sccache"),
            ("KIANA_TEST_SAFE_SETTING", ""),
        ];
        let configured = configured_values
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .into_iter()
            .collect();
        let mut command = Command::new("server");
        apply(
            &mut command,
            &configured,
            ["KIANA_TEST_API_TOKEN", "KIANA_TEST_SECRET", "RUSTC_WRAPPER"]
                .into_iter()
                .map(OsString::from),
            &[],
        );

        let env: std::collections::HashMap<_, _> = command.as_std().get_envs().collect();
        for (key, value) in configured_values {
            assert_eq!(env.get(OsStr::new(key)), Some(&Some(OsStr::new(value))));
        }
        assert_eq!(env.get(OsStr::new("KIANA_TEST_SECRET")), Some(&None));

        let mut command = Command::new("server");
        apply(
            &mut command,
            &IndexMap::new(),
            [OsString::from("RUSTC_WRAPPER")],
            &[],
        );
        let env: std::collections::HashMap<_, _> = command.as_std().get_envs().collect();
        assert_eq!(env.get(OsStr::new("RUSTC_WRAPPER")), Some(&None));
    }

    #[test]
    fn rejects_malformed_environment_entries() {
        let configured = [
            ("", "empty name"),
            ("NODE_OPTIONS=--require", "injection"),
            ("INVALID\0NAME", "invalid name"),
            ("INVALID_VALUE", "invalid\0value"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .into_iter()
        .collect();
        let mut command = Command::new("server");
        apply(&mut command, &configured, [], &[]);
        assert_eq!(command.as_std().get_envs().count(), 0);
    }
}
