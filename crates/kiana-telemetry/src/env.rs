//! 按统一规则解析遥测布尔环境变量，区分显式关闭与未识别的输入。

/// Parses a boolean environment value. Callers choose the fallback for unrecognized values.
pub(crate) fn parse_env_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" | "" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_env_bool;

    #[test]
    fn boolean_environment_truth_table() {
        for value in ["1", "true", " TrUe ", "YES", "oN\t"] {
            assert_eq!(parse_env_bool(value), Some(true), "{value:?}");
        }
        for value in ["0", "false", " FaLsE ", "NO", "OfF\t", "", " \t"] {
            assert_eq!(parse_env_bool(value), Some(false), "{value:?}");
        }
        for value in ["maybe", "2", "true false"] {
            assert_eq!(parse_env_bool(value), None, "{value:?}");
        }
    }
}
