//! Configuration for age- and count-based session retention.

use serde_json::Value;

/// Age and per-project count limits for retaining persisted session history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRetentionSettings {
    pub cleanup_period_days: u32,
    pub max_sessions_per_project: u32,
    pub dry_run: bool,
    pub trash_first: bool,
    pub keep_named: Vec<String>,
}

impl Default for SessionRetentionSettings {
    fn default() -> Self {
        Self {
            cleanup_period_days: 30,
            max_sessions_per_project: 500,
            dry_run: true,
            trash_first: true,
            keep_named: Vec::new(),
        }
    }
}

/// Invalid retention settings or policy values.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SessionRetentionError {
    #[error("sessionRetention must be an object")]
    ExpectedObject,
    #[error("unknown sessionRetention field: {0}")]
    UnknownField(String),
    #[error("sessionRetention.{field} must be {expected}")]
    InvalidField {
        field: &'static str,
        expected: &'static str,
    },
}

/// Parse an explicitly supplied settings object. When the key is absent, use
/// [`SessionRetentionSettings::default`].
pub fn parse_session_retention(
    value: &Value,
) -> Result<SessionRetentionSettings, SessionRetentionError> {
    use SessionRetentionError::{ExpectedObject, InvalidField, UnknownField};
    let mut settings = SessionRetentionSettings::default();

    for (field, value) in value.as_object().ok_or(ExpectedObject)? {
        let integer = |field, min, expected| {
            value
                .as_u64()
                .and_then(|number| u32::try_from(number).ok())
                .filter(|&number| number >= min)
                .ok_or(InvalidField { field, expected })
        };
        let boolean = |field| {
            value.as_bool().ok_or(InvalidField {
                field,
                expected: "a boolean",
            })
        };
        match field.as_str() {
            "cleanupPeriodDays" => {
                settings.cleanup_period_days =
                    integer("cleanupPeriodDays", 0, "an unsigned 32-bit integer")?;
            }
            "maxSessionsPerProject" => {
                settings.max_sessions_per_project = integer(
                    "maxSessionsPerProject",
                    1,
                    "a positive 32-bit unsigned integer",
                )?;
            }
            "dryRun" => settings.dry_run = boolean("dryRun")?,
            "trashFirst" => settings.trash_first = boolean("trashFirst")?,
            "keepNamed" => {
                settings.keep_named = value
                    .as_array()
                    .and_then(|items| {
                        items
                            .iter()
                            .map(|item| item.as_str().map(str::to_owned))
                            .collect::<Option<Vec<_>>>()
                    })
                    .ok_or(InvalidField {
                        field: "keepNamed",
                        expected: "an array of strings",
                    })?;
            }
            _ => return Err(UnknownField(field.clone())),
        }
    }
    Ok(settings)
}
