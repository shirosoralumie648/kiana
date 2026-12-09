//! Flat JSON Schema subset used by the MCP elicitation form.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Form schemas have an object at the root and primitive fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ElicitationSchema {
    #[serde(rename = "type")]
    pub kind: ElicitationSchemaKind,
    pub properties: BTreeMap<String, ElicitationProperty>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
    #[serde(rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema_uri: Option<String>,
}

/// Root type for an elicitation schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ElicitationSchemaKind {
    #[default]
    Object,
}

/// Supported string formats in a form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ElicitationStringFormat {
    Email,
    Uri,
    Date,
    DateTime,
}

/// A named alternative in a single- or multi-select field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationEnumOption {
    #[serde(rename = "const")]
    pub value: String,
    pub title: String,
}

/// A form property. Array properties are restricted to multi-select string enums.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum ElicitationProperty {
    String {
        #[serde(flatten)]
        text: ElicitationPropertyText,
        #[serde(skip_serializing_if = "Option::is_none")]
        min_length: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_length: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        format: Option<ElicitationStringFormat>,
        #[serde(rename = "enum", skip_serializing_if = "Option::is_none")]
        choices: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        one_of: Option<Vec<ElicitationEnumOption>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    Number(ElicitationNumberProperty),
    Integer(ElicitationNumberProperty),
    Boolean {
        #[serde(flatten)]
        text: ElicitationPropertyText,
        #[serde(skip_serializing_if = "Option::is_none")]
        default: Option<bool>,
    },
    Array {
        #[serde(flatten)]
        text: ElicitationPropertyText,
        items: ElicitationMultiSelectItems,
        #[serde(skip_serializing_if = "Option::is_none")]
        min_items: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_items: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        default: Option<Vec<String>>,
    },
}

/// Display fields shared by the primitive properties.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ElicitationPropertyText {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Bounds and display fields for a number or an integer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ElicitationNumberProperty {
    #[serde(flatten)]
    pub text: ElicitationPropertyText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximum: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<f64>,
}

/// Wire shape of the choices for an elicitation multi-select.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ElicitationMultiSelectItems {
    Plain {
        #[serde(rename = "type")]
        kind: ElicitationItemKind,
        #[serde(rename = "enum")]
        choices: Vec<String>,
    },
    Titled {
        #[serde(rename = "anyOf")]
        choices: Vec<ElicitationEnumOption>,
    },
}

/// Multi-select enum values are strings in both wire representations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ElicitationItemKind {
    #[default]
    String,
}

impl ElicitationSchema {
    /// Reject invalid constraints before handing an incoming form to the application.
    pub fn validate(&self) -> Result<(), String> {
        for name in &self.required {
            if !self.properties.contains_key(name) {
                return Err(format!("Required form field {name:?} is not defined"));
            }
        }
        for (name, property) in &self.properties {
            property
                .validate()
                .map_err(|error| format!("Invalid schema for form field {name:?}: {error}"))?;
        }
        Ok(())
    }

    /// Check submitted fields and prevent data outside the requested schema from being sent.
    pub fn validate_content(&self, content: &Map<String, Value>) -> Result<(), String> {
        for name in &self.required {
            if !content.contains_key(name) {
                return Err(format!("Missing required form field {name:?}"));
            }
        }
        for (name, value) in content {
            let property = self
                .properties
                .get(name)
                .ok_or_else(|| format!("Unexpected form field {name:?}"))?;
            if !property.matches(value) {
                return Err(format!(
                    "Value does not match schema for form field {name:?}"
                ));
            }
        }
        Ok(())
    }
}

impl ElicitationProperty {
    fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::String {
                min_length,
                max_length,
                pattern,
                choices,
                one_of,
                ..
            } => {
                validate_bounds(*min_length, *max_length)?;
                if let Some(pattern) = pattern {
                    Regex::new(pattern).map_err(|_| "invalid or unsupported string pattern")?;
                }
                if choices.as_ref().is_some_and(Vec::is_empty)
                    || one_of.as_ref().is_some_and(Vec::is_empty)
                    || (choices.is_some() && one_of.is_some())
                {
                    return Err("invalid string choices");
                }
                Ok(())
            }
            Self::Number(bounds) | Self::Integer(bounds) => {
                validate_bounds(bounds.minimum, bounds.maximum)
            }
            Self::Boolean { .. } => Ok(()),
            Self::Array {
                items,
                min_items,
                max_items,
                ..
            } => {
                validate_bounds(*min_items, *max_items)?;
                let empty = match items {
                    ElicitationMultiSelectItems::Plain { choices, .. } => choices.is_empty(),
                    ElicitationMultiSelectItems::Titled { choices } => choices.is_empty(),
                };
                if empty {
                    return Err("no multi-select choices");
                }
                Ok(())
            }
        }
    }

    /// Check a form field against its type and constraints.
    pub fn matches(&self, value: &Value) -> bool {
        match self {
            Self::String {
                min_length,
                max_length,
                pattern,
                format,
                choices,
                one_of,
                ..
            } => value.as_str().is_some_and(|text| {
                in_bounds(text.chars().count(), *min_length, *max_length)
                    && choices
                        .as_ref()
                        .is_none_or(|choices| choices.iter().any(|choice| choice == text))
                    && one_of
                        .as_ref()
                        .is_none_or(|choices| choices.iter().any(|choice| choice.value == text))
                    && format.is_none_or(|format| format.matches(text))
                    && pattern
                        .as_ref()
                        .is_none_or(|pattern| Regex::new(pattern).is_ok_and(|re| re.is_match(text)))
            }),
            Self::Number(bounds) | Self::Integer(bounds) => value.as_f64().is_some_and(|number| {
                (!matches!(self, Self::Integer(_)) || number.fract() == 0.0)
                    && in_bounds(number, bounds.minimum, bounds.maximum)
            }),
            Self::Boolean { .. } => value.is_boolean(),
            Self::Array {
                items,
                min_items,
                max_items,
                ..
            } => value.as_array().is_some_and(|values| {
                in_bounds(values.len(), *min_items, *max_items)
                    && values
                        .iter()
                        .all(|value| value.as_str().is_some_and(|value| items.contains(value)))
            }),
        }
    }
}

impl ElicitationMultiSelectItems {
    fn contains(&self, value: &str) -> bool {
        match self {
            Self::Plain { choices, .. } => choices.iter().any(|choice| choice == value),
            Self::Titled { choices } => choices.iter().any(|choice| choice.value == value),
        }
    }
}

fn validate_bounds<T: PartialOrd>(min: Option<T>, max: Option<T>) -> Result<(), &'static str> {
    if min.zip(max).is_some_and(|(min, max)| min > max) {
        return Err("minimum exceeds maximum");
    }
    Ok(())
}

fn in_bounds<T: PartialOrd>(value: T, min: Option<T>, max: Option<T>) -> bool {
    min.is_none_or(|min| value >= min) && max.is_none_or(|max| value <= max)
}

impl ElicitationStringFormat {
    fn matches(self, text: &str) -> bool {
        static DATE_TIME: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(\d{4}-\d{2}-\d{2})[Tt](?:[01][0-9]|2[0-3]):[0-5][0-9]:(?:[0-5][0-9]|60)(?:\.[0-9]+)?(?:[Zz]|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])$")
                .expect("valid date-time pattern")
        });
        match self {
            Self::Email => text.rsplit_once('@').is_some_and(|(local, domain)| {
                !local.is_empty() && !domain.is_empty() && !text.chars().any(char::is_whitespace)
            }),
            Self::Uri => url::Url::parse(text).is_ok(),
            Self::Date => valid_date(text),
            Self::DateTime => DATE_TIME
                .captures(text)
                .and_then(|parts| parts.get(1))
                .is_some_and(|date| valid_date(date.as_str())),
        }
    }
}

fn valid_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if !matches!(bytes, [_, _, _, _, b'-', _, _, b'-', _, _])
        || bytes
            .iter()
            .enumerate()
            .any(|(index, byte)| index != 4 && index != 7 && !byte.is_ascii_digit())
    {
        return false;
    }
    let parse = |range: std::ops::Range<usize>| text[range].parse::<u16>().unwrap_or_default();
    let year = parse(0..4);
    let month = parse(5..7);
    let day = parse(8..10);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}
