//! 将多处 HTTP Hook 地址限制合并为策略。重叠限制取交集，格式错误的列表不能放宽范围。

use kiana_config::settings::schema::http_hook_allowlist;
use kiana_policy::hooks::HttpHookPolicy;
use serde_json::Value;

pub(super) fn http_hook_policy_from_settings(settings: &Value) -> HttpHookPolicy {
    let allowed_url_patterns = match http_hook_allowlist(settings, "allowedHttpHookUrls") {
        None => Vec::new(),
        // The runner treats an empty vector as unrestricted. An empty glob
        // matches no URL and represents an explicit deny-all allowlist.
        Some(patterns) if patterns.is_empty() => vec![String::new()],
        Some(patterns) => patterns,
    };
    HttpHookPolicy {
        allowed_url_patterns,
        allowed_env_vars: http_hook_allowlist(settings, "httpHookAllowedEnvVars"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn http_hook_policy_intersects_aliases_and_closes_malformed_lists() {
        let from = |settings| http_hook_policy_from_settings(&settings);
        let absent = from(json!({}));
        assert!(absent.allowed_url_patterns.is_empty());
        assert_eq!(absent.allowed_env_vars, None);

        let both = from(json!({
            "allowedHttpHookUrls": ["keep", "top"],
            "httpHookAllowedEnvVars": ["KEEP", "TOP"],
            "security": {
                "allowedHttpHookUrls": ["keep", "nested"],
                "httpHookAllowedEnvVars": ["KEEP", "NESTED"],
            },
        }));
        assert_eq!(both.allowed_url_patterns, ["keep"]);
        assert_eq!(both.allowed_env_vars, Some(vec!["KEEP".into()]));

        let malformed_field = from(json!({
            "allowedHttpHookUrls": ["*", true],
            "httpHookAllowedEnvVars": ["KEEP"],
            "security": {"allowedHttpHookUrls": ["*"]},
        }));
        assert_eq!(malformed_field.allowed_url_patterns, [""]);
        assert_eq!(malformed_field.allowed_env_vars, Some(vec!["KEEP".into()]));

        let malformed_namespace = from(json!({
            "allowedHttpHookUrls": ["*"],
            "httpHookAllowedEnvVars": ["KEEP"],
            "security": null,
        }));
        assert_eq!(malformed_namespace.allowed_url_patterns, [""]);
        assert_eq!(malformed_namespace.allowed_env_vars, Some(Vec::new()));
    }
}
