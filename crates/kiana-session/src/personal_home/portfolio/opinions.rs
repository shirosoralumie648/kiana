//! User edits to identified acceptance items. Never infer a decision from text.
use super::*;

pub(super) const VERSION: u32 = 9;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Item {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Opinion {
    pub id: String,
    pub item_id: String,
    pub before: String,
    pub after: Option<String>,
    pub note: String,
}

pub(super) fn items(checks: &[String]) -> Vec<Item> {
    checks
        .iter()
        .map(|text| Item {
            id: uuid::Uuid::new_v4().to_string(),
            text: text.clone(),
        })
        .collect()
}

pub(super) fn valid(
    objective_item: Option<&Item>,
    objective: &str,
    items: &[Item],
    opinions: &[Opinion],
    checks: &[String],
) -> bool {
    let mut ids = BTreeSet::new();
    let mut opinion_ids = BTreeSet::new();
    objective_item.is_some_and(|item| {
        item.text == objective && uuid::Uuid::parse_str(&item.id).is_ok() && ids.insert(&item.id)
    }) && items.len() == checks.len()
        && items.iter().zip(checks).all(|(item, check)| {
            item.text == *check && uuid::Uuid::parse_str(&item.id).is_ok() && ids.insert(&item.id)
        })
        && opinions.len() <= 64
        && opinions
            .iter()
            .map(|o| o.before.len() + o.after.as_ref().map_or(0, String::len) + o.note.len())
            .sum::<usize>()
            <= 16384
        && opinions.iter().all(|opinion| {
            uuid::Uuid::parse_str(&opinion.id).is_ok()
                && opinion_ids.insert(&opinion.id)
                && uuid::Uuid::parse_str(&opinion.item_id).is_ok()
                && valid_text(&opinion.before, 4096)
                && opinion.after.as_ref().is_none_or(|s| valid_text(s, 4096))
                && opinion.note.len() <= 2048
                && (opinion.after.as_deref() != Some(opinion.before.as_str())
                    || !opinion.note.trim().is_empty())
        })
}

pub(super) fn append_prompt(mut prompt: String, opinions: &[Opinion]) -> String {
    if opinions.is_empty() {
        return prompt;
    }
    prompt.push_str("\n\n用户在派工前最后确认的修改和意见：如与上面的原话有冲突，以最终目标和验收条件为准；旧文仅供对照，不是当前要求：");
    for opinion in opinions {
        prompt.push_str("\n意见编号：");
        prompt.push_str(&opinion.id);
        prompt.push_str("\n- 原文：");
        prompt.push_str(&opinion.before);
        prompt.push_str("\n  新文：");
        prompt.push_str(opinion.after.as_deref().unwrap_or("（已删除）"));
        if !opinion.note.is_empty() {
            prompt.push_str("\n  用户意见：");
            prompt.push_str(&opinion.note);
        }
    }
    prompt.push_str("\n\n交付时请保留正常答复，并另起一行以 opinion-report: 开头，后接单行 JSON 数组。每个意见编号至多出现一次：采纳写 {\"id\":\"意见编号\",\"decision\":\"accepted\",\"file\":\"本次实际改动的相对路径\"}，或用 criterion 写本次实际通过的完整验收条件；未采纳写 {\"id\":\"意见编号\",\"decision\":\"rejected\",\"reason\":\"具体原因\"}；未定写 {\"id\":\"意见编号\",\"decision\":\"pending\"}。没有对应证据时不要声称采纳。不要编造路径或检查。宿主将复核这些引用。");
    prompt
}
