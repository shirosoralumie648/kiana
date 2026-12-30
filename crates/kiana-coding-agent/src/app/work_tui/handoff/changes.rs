//! Preserve an isolated Run's net file list. In a shared directory only
//! claim the file operations that have a signed result for this Run.
use super::*;

pub(super) fn merge(extra: &mut Extra, changes: Vec<portfolio::HandoffChange>) {
    let isolated = extra.files_known;
    let mut totals = BTreeMap::new();
    for change in changes {
        if let Some(patch) = change.patch {
            extra.patches.push(patch);
        }
        let (lines, kind) = totals
            .entry(change.path)
            .or_insert((Some((0_u32, 0_u32)), change.kind));
        *lines = lines
            .zip(change.lines)
            .map(|((a, d), (plus, minus))| (a.saturating_add(plus), d.saturating_add(minus)));
        if *kind != change.kind {
            *kind = FileChangeKind::Modify;
        }
    }
    if totals.is_empty() {
        return;
    }
    extra.partial_files = !isolated;
    extra.files_known = true;
    for (path, (lines, kind)) in totals {
        let (added, removed) = lines.unwrap_or_default();
        if isolated {
            if let Some(file) = extra.files.iter_mut().find(|f| f.path == path) {
                file.added = added;
                file.removed = removed;
                file.counted = lines.is_some();
            }
        } else {
            extra.files.push(ChangedFile {
                path,
                old_path: None,
                added,
                removed,
                counted: lines.is_some(),
                kind: FileKind::from_kind(kind),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn changes_are_counted_per_tool_and_diff_is_only_in_details_and_records() {
        let mut extra = Extra::default();
        let change = |lines| portfolio::HandoffChange {
            path: "inventory.py".to_owned(),
            kind: FileChangeKind::Modify,
            lines,
            patch: Some("--- inventory.py\n+++ inventory.py\n@@ -1 +1 @@\n-old\n+new".to_owned()),
        };
        merge(&mut extra, vec![change(Some((1, 1))), change(Some((2, 1)))]);
        let row = json!({"state":"needs_review"});
        let card_text = card(&row, Some(&extra), false);
        assert!(card_text.contains("inventory.py  +3 −2"));
        assert!(card_text.contains("没有保存自动检查结果"));
        assert!(!card_text.contains("自动检查也通过了"));
        assert!(!card_text.contains("基本做成"));
        assert!(!card_text.contains("-old\n+new"));
        assert!(card(&row, Some(&extra), true).contains("-old\n+new"));
        assert!(record(&row, Some(&extra), "{}").contains("-old\n+new"));
    }
}
