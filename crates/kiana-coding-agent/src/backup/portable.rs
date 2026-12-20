//! Redact before encryption. Mapping old tool text never reads files or
//! creates executable commands on the new device.
use kiana_core::{artifact_store::redact_secrets, redact};
use regex::Regex;
use serde_json::Value;
use std::{path::Path, sync::LazyLock};

pub(super) const MAX_OUTPUT: usize = 64 * 1024;
const OMITTED: &str = "[私密内容已略去]";
const TRUNCATED: &str = "\n[工具输出已截断，最多保留 64 KiB]";
const TAG: &str = "\u{e000}<project>";

/// Keep selected deliverables byte-exact. Skip a text file with a recognized
/// credential rather than saving an edited copy of the original.
pub(super) fn credential(text: &str) -> bool {
    if text.contains("KIANA-RECOVERY-V1")
        || text.contains("PRIVATE KEY-----")
        || text.contains("kds1.")
        || redact_secrets(text).1
    {
        return true;
    }
    let (_, summary) = redact::redact_with_summary(text, &[]);
    summary.total() > summary.home_paths
}

pub(super) fn scrub(text: &str) -> String {
    static BACKUP_TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)(?:kds1\.[a-z0-9._-]+|bearer\s+[a-z0-9._+/=-]{8,}|sk-[a-z0-9_-]{12,}|(?:ghp_|github_pat_)[a-z0-9_]{12,})"
    ).expect("valid credential pattern")
    });
    if text.contains("KIANA-RECOVERY-V1") || text.contains("PRIVATE KEY-----") {
        return OMITTED.into();
    }
    let text = redact_secrets(text).0;
    let text = redact::redact_with_summary(&text, &[]).0;
    BACKUP_TOKENS
        .replace_all(&text, "[凭据已略去]")
        .into_owned()
}

pub(super) fn clean(text: &str, project: &str, agent: &Path) -> String {
    let mut text = text.to_owned();
    for (source, label) in [
        (project, "<project>"),
        (agent.to_str().unwrap_or_default(), "<agent>"),
    ] {
        if source.len() > 2 {
            text = text.replace(source, label);
        }
    }
    scrub(&text)
}

pub(super) fn bounded(mut text: String) -> String {
    if text.len() > MAX_OUTPUT {
        text.truncate(text.floor_char_boundary(MAX_OUTPUT - TRUNCATED.len()));
        text.push_str(TRUNCATED);
    }
    text
}

/// Escape literal markers before inserting our project-relative prefixes.
/// The text-only format and literal "<project>" mentions stay unchanged.
pub(super) struct Mapper<'a> {
    pub project: &'a str,
    pub agent: &'a Path,
}
impl Mapper<'_> {
    pub fn export(&self, raw: &str) -> String {
        let mut text = raw.replace('\u{e000}', "�");
        let native = self.project.trim_end_matches(['/', '\\']);
        if native.len() > 1 {
            text = replace_root(&text, native);
            if native.contains('\\') {
                text = replace_root(&text, &native.replace('\\', "/"));
            }
        }
        clean(&text, "", self.agent)
    }
}

fn sensitive(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    redact::is_sensitive_key(name)
        || ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD", "_CREDENTIAL"]
            .iter()
            .any(|s| upper.ends_with(s))
}

pub(super) fn arguments(value: &mut Value, map: &impl Fn(&str) -> String) {
    match value {
        Value::String(text) => *text = map(text),
        Value::Array(items) => items.iter_mut().for_each(|item| arguments(item, map)),
        Value::Object(fields) => {
            for (name, mut item) in std::mem::take(fields) {
                if sensitive(&name) {
                    item = Value::String(OMITTED.into())
                } else {
                    arguments(&mut item, map)
                }
                fields.insert(map(&name), item);
            }
        }
        _ => {}
    }
}

fn replace_root(raw: &str, root: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last = 0;
    for (idx, _) in raw.match_indices(root) {
        let end = idx + root.len();
        let prefix = &raw[..idx];
        let suffix = &raw[end..];
        // Never map a similarly named sibling to the destination project.
        let left =
            prefix.chars().next_back().is_none_or(|ch| {
                !ch.is_alphanumeric() && !matches!(ch, '_' | '.' | '-' | '/' | '\\')
            }) || prefix.ends_with("file://");
        let right = suffix
            .chars()
            .next()
            .is_none_or(|ch| ch.is_whitespace() || "/\\:,;\"'\x60)]}".contains(ch));
        out.push_str(&raw[last..idx]);
        out.push_str(if left && right { TAG } else { "<other-path>" });
        last = end;
    }
    out.push_str(&raw[last..]);
    out
}

pub(super) fn restore(text: &str, cwd: &Path) -> String {
    let Some((first, tail)) = text.split_once(TAG) else {
        return text.to_string();
    };
    let mut output = first.to_owned();
    let base = cwd.to_string_lossy();
    for part in tail.split(TAG) {
        let end = part
            .find(|ch: char| ch.is_whitespace() || "\"'\x60|;&)<>".contains(ch))
            .unwrap_or(part.len());
        let path = &part[..end];
        if path.split(['/', '\\']).any(|c| c == "..")
            || path.starts_with("//")
            || path.starts_with(r"\\")
        {
            output.push_str("<other-path>");
        } else {
            output.push_str(if base.len() == 1 {
                &base
            } else {
                base.trim_end_matches(['/', '\\'])
            });
            for c in path.chars() {
                output.push(if c == '/' || c == '\\' {
                    std::path::MAIN_SEPARATOR
                } else {
                    c
                })
            }
        }
        output.push_str(&part[end..]);
        // A forged marker must not amplify a short line without bound.
        if output.len() > 16 * 1024 * 1024 {
            return OMITTED.into();
        }
    }
    output
}
