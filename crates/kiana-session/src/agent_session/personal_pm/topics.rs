//! Explicit personal threads, agendas and device queries take precedence
//! over incidental project aliases in the user's text.
use super::*;
use crate::personal_home::memory;
use std::path::Path;

fn private_topic(text: &str) -> Option<String> {
    let rest = text.trim_start().strip_prefix("私事")?;
    if !boundary(rest) {
        return None;
    }
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || "：:".contains(c));
    let topic = rest
        .split(|c: char| c.is_whitespace() || "，。！？：；,.!?:;".contains(c))
        .next()
        .unwrap_or_default();
    Some(topic.to_lowercase())
}

impl AgentSession {
    pub fn requests_personal_topic(text: &str) -> bool {
        private_topic(text).is_some()
    }
}

fn agenda_topic(root: &Path, query: &str) -> Option<DeskTopic> {
    agenda::requested(query).then(|| DeskTopic::ReadOnly(agenda::attachment(root, query)))
}

pub(super) async fn select(
    core: &Core,
    root: &Path,
    query: &str,
) -> Option<(DeskTopic, Option<pm_sync::DeviceTarget>)> {
    if let Some(topic) = private_topic(query) {
        let selected = match memory::conversation(root, &topic) {
            Some((key, attachment)) => DeskTopic::Personal { key, attachment },
            None => DeskTopic::ReadOnly(
                "<personal-facts unavailable=\"true\" reason=\"check_saved_topic\"/>".into(),
            ),
        };
        return Some((selected, None));
    }
    if let Some(topic) = agenda_topic(root, query) {
        return Some((topic, None));
    }
    if let Some(status) = crate::personal_home::team::attachment(root, query) {
        return Some((DeskTopic::ReadOnly(status), None));
    }
    if let Some(target) = pm_sync::DeviceTarget::select(core, query) {
        return Some(match target {
            Ok(device) => (DeskTopic::Device(device.attachment()), Some(device)),
            Err(()) => (
                DeskTopic::ReadOnly(
                    concat!(
                        "<pm-portfolio omitted=\"device_unavailable\">No dispatch. ",
                        "Ask the user to check the device/project address and desk channel. ",
                        "Do not use a local project.</pm-portfolio>"
                    )
                    .to_owned(),
                ),
                None,
            ),
        });
    }
    pm_sync::DeviceTarget::progress(core, query)
        .await
        .map(|context| (DeskTopic::ReadOnly(context), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_capacity_question_selects_private_deterministic_report() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        crate::personal_home::prepare(root).unwrap();
        agenda::command(root, &["add", "2099-03-07", "报告"]).unwrap();
        agenda::command(
            root,
            &[
                "capacity",
                "estimate",
                "0",
                "1",
                "1",
                "180",
                "2099-03-07T18:00:00+08:00",
                "split",
            ],
        )
        .unwrap();
        let Some(DeskTopic::ReadOnly(text)) = agenda_topic(root, "这周还能接一件事吗？")
        else {
            panic!("capacity request not routed")
        };
        assert!(text.contains("personal-agenda-capacity"));
        assert!(text.contains("报告"));
        assert!(text.contains("180 分钟"));
        assert!(agenda_topic(root, "讨论这周还能接一件事吗").is_none());
    }

    #[test]
    fn a_private_topic_must_be_named_at_the_start_of_the_turn() {
        for (text, expected) in [
            ("私事 出行 需要提前多久出发", Some("出行")),
            (" 私事：Travel-2，继续", Some("travel-2")),
            ("私事：", Some("")),
            ("私事", Some("")),
            ("先聊私事 出行", None),
            ("私事务相关的项目", None),
        ] {
            assert_eq!(private_topic(text).as_deref(), expected);
        }
    }
}
