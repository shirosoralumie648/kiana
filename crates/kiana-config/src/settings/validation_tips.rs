//! Help for diagnostics that can point to a specific settings format or guide.

use super::strict::StrictDiagnosticKind::{
    self, DeprecatedKey, InvalidType, InvalidValue, ParseError, UnknownField,
};

const SETTINGS_DOC: &str = "docs/wiki/user/settings.md";
const PERMISSIONS_DOC: &str = "docs/wiki/user/permissions.md";
const HOOKS_DOC: &str = "docs/wiki/user/hooks.md";

pub(super) struct ValidationTip {
    pub(super) suggestion: Option<&'static str>,
    pub(super) doc_link: Option<&'static str>,
}

pub(super) fn for_diagnostic(key_path: &str, kind: StrictDiagnosticKind) -> ValidationTip {
    let suggestion = match (key_path, kind) {
        ("", ParseError) => {
            Some("Check for missing commas, unmatched brackets, or trailing commas.")
        }
        ("theme", InvalidType) => Some(r#"Use a theme name as a JSON string, such as "dark"."#),
        ("permissions.allow" | "permissions.deny" | "permissions.ask", InvalidType) => {
            Some(r#"Use an array of rules, such as ["command:npm run build", "path:docs"]."#)
        }
        (
            "permissions.addDirs"
            | "permissions.workspaceRoots"
            | "permissions.additionalDirectories",
            InvalidType,
        ) => Some(r#"Use an array of directory paths, such as ["./src", "/tmp/workspace"]."#),
        ("hooks", InvalidType) => Some("Use an object whose keys are hook event names."),
        ("env", InvalidType) => Some("Use an object whose keys are environment variable names."),
        ("profiles", InvalidType) => Some("Use an object whose keys are profile names."),
        (path, InvalidType) if path.starts_with("env.") => {
            Some("Use a string, number, or boolean for the variable value.")
        }
        (path, InvalidValue) if path.starts_with("env.") => {
            Some(r#"Use a non-empty environment variable name without "=" or NUL."#)
        }
        (path, InvalidType) if path.starts_with("profiles.") => {
            Some("Use a JSON object for the profile definition.")
        }
        _ => None,
    };

    let doc_link = match kind {
        DeprecatedKey | InvalidType | InvalidValue | UnknownField => {
            let section = key_path.split('.').next().unwrap_or_default();
            Some(match section {
                "permissions" => PERMISSIONS_DOC,
                "hooks" => HOOKS_DOC,
                _ => SETTINGS_DOC,
            })
        }
        _ => None,
    };

    ValidationTip {
        suggestion,
        doc_link,
    }
}
