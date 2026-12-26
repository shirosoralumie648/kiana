//! Optional lookup of entries dropped solely by the skill-index budget.
//! The host must supply its current path/permission check on both calls.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::definition::{SkillDefinition, skill_visible_for_model_in};
use super::prompt::{MAX_SKILL_DESCRIPTION_CHARS, SkillReader, render_definitions_with_missing};

const MAX_MATCHES: usize = 3;
const MAX_QUERY_CHARS: usize = 512;
const MAX_TERMS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    name: String,
    location: String,
}

/// Original prompt and identities of entries omitted only for budget.
/// The index contains no skill body or cached descriptions.
#[derive(Clone, Debug, Default)]
pub struct OmittedSkillIndex {
    pub prompt: String,
    omitted: Vec<Key>,
}

/// A bounded, untrusted description. Escape for the output format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillMatch {
    pub name: String,
    pub description: String,
    pub location: String,
}

fn eligible(definition: &SkillDefinition, touched: &[PathBuf], cwd: Option<&Path>) -> bool {
    !definition.skill.disable_model_invocation
        && skill_visible_for_model_in(definition, touched, cwd)
}

/// Format the ordinary prefix and record only budget omissions. `can_read` must
/// apply the host's current path and permissions policy; this function does no IO.
pub fn build_skill_index(
    definitions: &[SkillDefinition],
    reader: SkillReader,
    budget_chars: usize,
    touched: &[PathBuf],
    cwd: Option<&Path>,
    can_read: impl Fn(&SkillDefinition) -> bool,
) -> OmittedSkillIndex {
    build_skill_index_with_missing(
        definitions,
        reader,
        budget_chars,
        touched,
        cwd,
        can_read,
        |_| Vec::new(),
    )
}

/// [`build_skill_index`] 的依赖标注版本：`missing_for` 返回非空时，该技能仍出现在
/// 索引里但带 `<missing>` 标注，让模型知道缺什么。
pub fn build_skill_index_with_missing(
    definitions: &[SkillDefinition],
    reader: SkillReader,
    budget_chars: usize,
    touched: &[PathBuf],
    cwd: Option<&Path>,
    can_read: impl Fn(&SkillDefinition) -> bool,
    missing_for: impl Fn(&SkillDefinition) -> Vec<String>,
) -> OmittedSkillIndex {
    let visible: Vec<_> = definitions
        .iter()
        .filter(|d| eligible(d, touched, cwd) && can_read(d))
        .collect();
    let (prompt, omitted) =
        render_definitions_with_missing(&visible, reader, budget_chars, missing_for);
    let omitted = omitted
        .into_iter()
        .map(|i| Key {
            name: visible[i].skill.name.clone(),
            location: visible[i].skill.file_path.clone(),
        })
        .collect();
    OmittedSkillIndex { prompt, omitted }
}

impl OmittedSkillIndex {
    /// Number omitted at construction, before any later permission change.
    pub fn omitted_count(&self) -> usize {
        self.omitted.len()
    }

    /// Recheck current identity, visibility and host read permission. No file is
    /// opened and no skill body is loaded. Results are deterministic and at most 3.
    pub fn search(
        &self,
        definitions: &[SkillDefinition],
        query: &str,
        touched: &[PathBuf],
        cwd: Option<&Path>,
        can_read: impl Fn(&SkillDefinition) -> bool,
    ) -> Vec<SkillMatch> {
        let terms = query_terms(query);
        if terms.is_empty() {
            return Vec::new();
        }
        let mut current = BTreeMap::new();
        for definition in definitions {
            let key = (
                definition.skill.name.as_str(),
                definition.skill.file_path.as_str(),
            );
            current
                .entry(key)
                .and_modify(|entry: &mut Option<&SkillDefinition>| *entry = None)
                .or_insert(Some(definition));
        }
        let mut ranked = Vec::new();
        for key in &self.omitted {
            // Reject ambiguous identities and overlong metadata.
            if key.name.len() > 256 || key.location.len() > 4096 {
                continue;
            }
            let Some(Some(d)) = current.get(&(key.name.as_str(), key.location.as_str())) else {
                continue;
            };
            if !eligible(d, touched, cwd) || !can_read(d) {
                continue;
            }
            let name = d.skill.name.to_lowercase();
            let description: String = d
                .skill
                .description
                .chars()
                .take(MAX_SKILL_DESCRIPTION_CHARS)
                .collect();
            let desc = description.to_lowercase();
            let score: usize = terms
                .iter()
                .map(|word| {
                    usize::from(desc.contains(word.as_str()))
                        + 2 * usize::from(name.contains(word.as_str()))
                })
                .sum();
            if score == 0 {
                continue;
            }
            ranked.push((
                score,
                SkillMatch {
                    name: key.name.clone(),
                    description,
                    location: key.location.clone(),
                },
            ));
            ranked.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| a.1.name.cmp(&b.1.name))
                    .then_with(|| a.1.location.cmp(&b.1.location))
            });
            ranked.truncate(MAX_MATCHES);
        }
        ranked.into_iter().map(|(_, item)| item).collect()
    }
}

fn cjk(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{3040}'..='\u{30ff}' | '\u{ac00}'..='\u{d7af}')
}

fn query_terms(query: &str) -> Vec<String> {
    let lower: String = query
        .chars()
        .take(MAX_QUERY_CHARS)
        .collect::<String>()
        .to_lowercase();
    let mut terms = Vec::new();
    for word in lower.split(|c: char| !c.is_alphanumeric()) {
        let chars: Vec<char> = word.chars().collect();
        if chars.iter().any(|c| cjk(*c)) {
            for pair in chars.windows(2) {
                if cjk(pair[0]) && cjk(pair[1]) {
                    terms.push(pair.iter().collect());
                }
            }
        } else if chars.len() >= 3
            && !matches!(
                word,
                "the" | "and" | "for" | "with" | "from" | "this" | "that" | "please"
            )
        {
            terms.push(word.to_owned());
        }
        if terms.len() >= MAX_TERMS {
            break;
        }
    }
    terms.truncate(MAX_TERMS);
    terms.sort();
    terms.dedup();
    terms
}
