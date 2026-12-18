//! A user can ask the desk to summarize cross-device progress. Construct
//! this view from validated status fields only, separately from the outbox
//! that a person opens to inspect their original proposals.
use super::*;
use crate::agent_session::Core;
use serde_json::json;

const MAX_ROWS: usize = 6;
const CLARIFY: &str = r#"<remote-progress omitted="confirm_device">Read only. Ask the user to name a device/project using 设备进展 device/project. Do not substitute a local project.</remote-progress>"#;
const UNAVAILABLE: &str = r#"<remote-progress unavailable="true">Read only. The desk channel could not be read. No local information applies.</remote-progress>"#;

enum Selection<'a> {
    All,
    Targets(Vec<(&'a str, &'a str)>),
    Ambiguous,
}

fn separator(c: char) -> bool {
    !c.is_ascii_alphanumeric() && !"._-/".contains(c)
}

fn parse_target(word: &str) -> Option<(&str, &str)> {
    let (device, project) = word.split_once('/')?;
    (transport::device_id(device) && portfolio::valid_alias(project)).then_some((device, project))
}

fn selection(input: &str) -> Option<Selection<'_>> {
    let text = input.trim();
    if let Some(rest) = text.strip_prefix("设备进展") {
        if rest.trim().trim_matches(['?', '？', '。']).is_empty() {
            return Some(Selection::All);
        }
        let mut targets = Vec::new();
        for word in rest.split(separator).filter(|s| !s.is_empty()) {
            let Some(pair) = parse_target(word) else {
                return Some(Selection::Ambiguous);
            };
            if !targets.contains(&pair) {
                targets.push(pair);
            }
            if targets.len() > MAX_ROWS {
                return Some(Selection::Ambiguous);
            }
        }
        return Some(if targets.is_empty() {
            Selection::Ambiguous
        } else {
            Selection::Targets(targets)
        });
    }
    if !text.contains('/') {
        return None;
    }
    // Dispatch addresses must lead the user's message. A later mention
    // can't implicitly authorize queuing the same alias on this machine.
    if ["派给", "交给", "委托", "delegate "].iter().any(|cue| {
        text.split(cue).skip(1).any(|tail| {
            tail.trim_start()
                .split(separator)
                .next()
                .is_some_and(|word| word.contains('/'))
        })
    }) {
        return Some(Selection::Ambiguous);
    }
    // A path later in a local task (e.g. "gallery 维护 docs/wiki") must
    // never trigger an account read. Allow a leading address and a short
    // set of introductory words for the single-target shorthand.
    let raw = text.strip_prefix('请').unwrap_or(text).trim_start();
    let lead = [
        "查看",
        "查询",
        "看看",
        "问一下",
        "查一下",
        "问",
        "status ",
        "progress ",
    ]
    .iter()
    .find_map(|p| raw.strip_prefix(p))
    .unwrap_or(raw)
    .trim_start();
    let first = lead.split(separator).find(|word| !word.is_empty())?;
    let (device, project) = first.split_once('/')?;
    if !transport::device_id(device) || project.contains('.') {
        return None;
    }
    if !lead.starts_with(first) {
        return Some(Selection::Ambiguous);
    }
    let asks_status = [
        "进展",
        "进度",
        "状态",
        "怎么样",
        "如何",
        "到哪",
        "完成了吗",
        "有结果",
    ]
    .iter()
    .any(|cue| text.contains(cue))
        || text.split_whitespace().any(|word| {
            word.eq_ignore_ascii_case("status") || word.eq_ignore_ascii_case("progress")
        });
    if !asks_status || !portfolio::valid_alias(project) || lead[first.len()..].contains('/') {
        return Some(Selection::Ambiguous);
    }
    Some(Selection::Targets(vec![(device, project)]))
}

fn projection(entries: &[(String, PmTimelineEntry)], selection: Selection<'_>) -> String {
    let mut rows = outgoing(entries);
    if let Selection::Targets(targets) = selection {
        rows.retain(|row| {
            targets.contains(&(row.offer.target.as_str(), row.offer.project.as_str()))
        });
    }
    // Old records for one device must not consume all slots before a second
    // device gets its most recent proposal.
    let mut seen = std::collections::HashSet::new();
    let (mut latest, older): (Vec<_>, Vec<_>) = rows
        .iter()
        .partition(|row| seen.insert((&row.offer.target, &row.offer.project)));
    latest.extend(older);
    let omitted = latest.len().saturating_sub(MAX_ROWS);
    let summaries: Vec<_> = latest.into_iter().take(MAX_ROWS).map(|row| {
        let update = row.update.as_ref().map(|(at, s)| json!({
            "atMs": at, "state": s.state, "outdated": s.outdated, "phase": s.phase,
            "revision": s.revision, "checks": s.checks, "evidence": s.evidence,
        }));
        json!({"device":row.offer.target, "project":row.offer.project, "handoff":row.id, "reported":update})
    }).collect();
    let data = crate::work_context::escape_xml(&kiana_json::stringify_native(&json!(summaries)));
    format!(
        r#"<remote-progress source="device_self_reports" omitted="{omitted}">Read only. These are recent proposals from this desk and unverified target reports. Attribute each result to the device. Missing or null means unknown. Outdated results are stale. No local acceptance or execution is implied. {data}</remote-progress>"#
    )
}

impl DeviceTarget {
    pub(in crate::agent_session) async fn progress(core: &Core, query: &str) -> Option<String> {
        let selected = selection(query)?;
        if matches!(selected, Selection::Ambiguous) {
            return Some(CLARIFY.to_owned());
        }
        let session = core.session_id();
        let Some(account) = Account::load(core).ok().filter(|account| account.desk) else {
            return Some(UNAVAILABLE.to_owned());
        };
        let Ok(entries) = account.read_sources().await else {
            return Some(UNAVAILABLE.to_owned());
        };
        if !account.still_authorized(core)
            || core.session_id() != session
            || !core.at_personal_desk()
        {
            return Some(UNAVAILABLE.to_owned());
        }
        Some(projection(&entries, selected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_busy_destination_cannot_hide_another_or_send_free_text_to_the_model() {
        let mut entries = vec![];
        for i in 0..10 {
            let target = if i == 0 { "build" } else { "studio" };
            let text = Offer::parse(target, "gallery", &["PRIVATE", "--accept", "secret"])
                .unwrap()
                .wire()
                .unwrap();
            entries.push((
                "laptop".into(),
                PmTimelineEntry {
                    seq: i,
                    at_ms: 200 + i,
                    text,
                    device: "PRIVATE_LABEL".into(),
                    local: true,
                },
            ));
        }
        let first_id = selector(&entries[0].1.text);
        let last_id = selector(&entries[9].1.text);
        let all = projection(&entries, Selection::All);
        assert!(all.contains(&first_id) && all.contains(&last_id));
        assert!(all.contains("omitted=\"4\""));
        assert_eq!(all.matches("handoff").count(), MAX_ROWS);
        assert!(!all.contains("PRIVATE") && !all.contains("secret"));
        let one = projection(&entries, selection("设备进展 build/gallery").unwrap());
        assert!(one.contains(&first_id) && !one.contains(&last_id));
    }

    #[test]
    fn only_explicit_device_progress_can_select_remote_reports() {
        assert!(matches!(selection("设备进展"), Some(Selection::All)));
        for text in [
            "设备进展 studio/gallery",
            "查看 studio/gallery 的进度",
            "studio/gallery 进展如何",
        ] {
            assert!(
                matches!(selection(text), Some(Selection::Targets(v)) if v == [("studio", "gallery")])
            );
        }
        for text in [
            "设备进展 unknown",
            "设备进展 studio/gallery unknown",
            "studio/gallery 和 build/billing 进展如何",
            "studio/gallery",
            "帮我派给 studio/gallery 写说明",
            "我想知道 studio/gallery 的状态",
            "studio//gallery 进展如何",
        ] {
            assert!(matches!(selection(text), Some(Selection::Ambiguous)));
        }
        for text in [
            "gallery 进展",
            "请查 gallery 的 src/lib.rs",
            "https://example.org/gallery 状态",
            "gallery 检查 /tmp/foo",
            "委托 gallery 维护 docs/wiki",
            "查看 gallery 的 docs/wiki 进展如何",
            "查看 src/lib.rs 的状态",
        ] {
            assert!(selection(text).is_none(), "{text}");
        }
    }
}
