//! Explicit eligibility for a user-confirmed preference.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreferenceScope {
    pub original: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreferenceUse {
    Entire,
    Segments(Vec<usize>),
    Skip,
}

impl PreferenceScope {
    pub fn validate(&self) -> bool {
        let labels = [
            self.scene.as_ref(),
            self.topic.as_ref(),
            self.audience.as_ref(),
            self.goal.as_ref(),
        ];
        !self.original.trim().is_empty()
            && self.original.len() <= 2048
            && labels.iter().flatten().next().is_some()
            && labels.iter().flatten().all(|label| {
                !label.is_empty()
                    && label.len() <= 64
                    && label
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
            })
    }

    /// Recognizes labels declared by the user for this request, one deliverable
    /// per line. Ordinary prose never becomes persistent scope metadata.
    pub fn evaluate(&self, query: &str) -> PreferenceUse {
        let required = [
            ("scene", &self.scene),
            ("topic", &self.topic),
            ("audience", &self.audience),
            ("goal", &self.goal),
        ];
        let mut segments = Vec::new();
        let mut count = 0;
        for line in query.lines() {
            let Some(labels) = line.trim().strip_prefix("@deliverable ") else {
                continue;
            };
            count += 1;
            let mut declared = std::collections::BTreeMap::new();
            let valid = labels.split_whitespace().all(|pair| {
                pair.split_once('=').is_some_and(|(key, value)| {
                    required.iter().any(|(field, _)| *field == key)
                        && !value.is_empty()
                        && declared.insert(key, value).is_none()
                })
            });
            if valid
                && required.iter().all(|(key, value)| {
                    value
                        .as_ref()
                        .is_none_or(|value| declared.get(key) == Some(&value.as_str()))
                })
            {
                segments.push(count);
            }
        }
        match segments.len() {
            0 => PreferenceUse::Skip,
            length if length == count && query.trim_start().starts_with("@deliverable ") => {
                PreferenceUse::Entire
            }
            _ => PreferenceUse::Segments(segments),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_fields_match_and_conflicting_or_unknown_delivery_does_not() {
        let rule = PreferenceScope {
            original: "调试时直接给结论".into(),
            scene: Some("debug".into()),
            topic: None,
            audience: Some("self".into()),
            goal: None,
        };
        assert!(rule.validate());
        assert_eq!(
            rule.evaluate("@deliverable scene=debug audience=self\n写三句话。"),
            PreferenceUse::Entire
        );
        assert_eq!(
            rule.evaluate("@deliverable scene=debug audience=advisor\n详细说明。"),
            PreferenceUse::Skip
        );
        assert_eq!(rule.evaluate("@deliverable scene=debug audience=self\n结论\n@deliverable scene=research audience=advisor\n写方法。"), PreferenceUse::Segments(vec![1]));
        assert_eq!(
            rule.evaluate("Write a complete explanation."),
            PreferenceUse::Skip
        );
        assert_eq!(
            rule.evaluate("@deliverable scene=debug audience=self audience=advisor"),
            PreferenceUse::Skip
        );
    }
}
