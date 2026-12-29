//! Explicit, local identities. A label never automatically links a task.
use super::*;

const LIMIT_PEOPLE: usize = 128;
const LIMIT_ALIASES: usize = 8;
const HELP: &str = "人物：:work agenda person add <称呼> <区分提示> | alias <人物编号> <别名> | unalias <人物编号> <别名> | list | find <称呼或别名> | show <人物编号> | add-item <人物编号> <日期> <事项> | tag <事项编号> <人物编号|off>。名称和提示均为单个无空格词；先 list 或 find，再明确选择编号。人物仅保存在本机。";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Person {
    id: u32,
    name: String,
    hint: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
}

fn word(s: &str) -> bool {
    valid_text(s) && s.len() <= 128 && !s.chars().any(char::is_whitespace)
}

pub(super) fn valid(data: &Agenda) -> bool {
    if data.schema_version < 3
        && (!data.people.is_empty() || data.items.iter().any(|i| i.person.is_some()))
    {
        return false;
    }
    if data.people.len() > LIMIT_PEOPLE {
        return false;
    }
    let mut ids = BTreeSet::new();
    let mut identities = BTreeSet::new();
    for person in &data.people {
        if person.id == 0
            || person.id > data.version
            || !ids.insert(person.id)
            || !identities.insert((&person.name, &person.hint))
            || data.items.iter().any(|item| item.id == person.id)
            || !word(&person.name)
            || !word(&person.hint)
            || person.aliases.len() > LIMIT_ALIASES
        {
            return false;
        }
        let mut aliases = BTreeSet::new();
        if person
            .aliases
            .iter()
            .any(|alias| !word(alias) || alias == &person.name || !aliases.insert(alias))
        {
            return false;
        }
    }
    data.items
        .iter()
        .all(|item| item.person.is_none_or(|id| ids.contains(&id)))
}

pub(super) fn item_label(data: &Agenda, item: &Item) -> String {
    match item
        .person
        .and_then(|id| data.people.iter().find(|p| p.id == id))
    {
        Some(person) => format!(
            "{} · {} · {}（人物 #{}）",
            item.text, person.hint, person.name, person.id
        ),
        None => item.text.clone(),
    }
}

fn selection(data: &Agenda, label: &str) -> String {
    let matches: Vec<_> = data
        .people
        .iter()
        .filter(|p| p.name == label || p.aliases.iter().any(|a| a.as_str() == label))
        .collect();
    if matches.is_empty() {
        return "没有匹配人物；原待办没有自动关联。".into();
    }
    if matches.len() > 1 {
        let mut lines = vec!["有多个人物匹配，请选择编号，或跳过；不会自动猜人。".to_owned()];
        for p in matches {
            lines.push(format!("#{} {} · {}", p.id, p.hint, p.name));
        }
        return lines.join("\n");
    }
    show(data, matches[0].id)
}

fn show(data: &Agenda, id: u32) -> String {
    let Some(person) = data.people.iter().find(|p| p.id == id) else {
        return "未找到人物。".into();
    };
    let mut lines = vec![format!(
        "人物 #{} {} · {}",
        person.id, person.hint, person.name
    )];
    for item in data.items.iter().filter(|item| item.person == Some(id)) {
        lines.push(format!(
            "事项 #{} {} {} {}",
            item.id,
            if item.done { "已完成" } else { "待办" },
            item.due.as_deref().unwrap_or("日期未定"),
            item.text
        ));
    }
    lines.join("\n")
}

pub(super) fn attachment(data: &Agenda, label: &str) -> String {
    let explicit_id = label
        .strip_prefix('#')
        .and_then(|id| id.parse::<u32>().ok());
    let matched: Vec<_> = data
        .people
        .iter()
        .filter(|p| match explicit_id {
            Some(id) => p.id == id,
            None => p.name == label || p.aliases.iter().any(|a| a.as_str() == label),
        })
        .collect();
    let value = if matched.len() == 1 {
        let person = matched[0];
        let mut items = data
            .items
            .iter()
            .filter(|item| !item.done && item.person == Some(person.id));
        let selected: Vec<_> = items
            .by_ref()
            .take(MAX_SHOWN)
            .map(|item| json!({"id":item.id,"due":item.due,"text":item.text}))
            .collect();
        json!({"status":"matched","person":{"id":person.id,"name":person.name,"hint":person.hint},"pending":selected,"omitted":items.count()})
    } else {
        let candidates: Vec<_> = matched
            .iter()
            .take(MAX_SHOWN)
            .map(|p| json!({"id":p.id,"name":p.name,"hint":p.hint}))
            .collect();
        json!({"status":if matched.is_empty() {"not_found"} else {"ambiguous"},"candidates":candidates,"omitted":matched.len().saturating_sub(MAX_SHOWN),"note":"未自动关联或猜测；可用“我的待办 人物 #编号”选择，或跳过。"})
    };
    let safe = kiana_json::stringify_native(&value)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<personal-agenda-person source=\"user_data\">{safe}</personal-agenda-person>")
}

fn add_item(
    data: &mut Agenda,
    person: u32,
    due: &str,
    parts: &[&str],
    next: u32,
) -> Result<String, String> {
    if !data.people.iter().any(|p| p.id == person) || data.items.len() >= LIMIT {
        return Err("未找到人物或待办已满。".into());
    }
    let text = parts.join(" ").trim().to_owned();
    let due = date(Some(due.into()), Local::now().date_naive())?;
    if !valid_text(&text) {
        return Err("事项限 1 至 512 字节的单行文字。".into());
    }
    if data
        .items
        .iter()
        .any(|i| !i.done && i.person == Some(person) && i.due == due && i.text == text)
    {
        return Err("同一人物已有同一天、同内容的待办。".into());
    }
    data.items.push(Item {
        id: next,
        due,
        text,
        done: false,
        reminder: None,
        person: Some(person),
    });
    Ok(format!("已保存事项 #{next}，关联人物 #{person}。"))
}

pub(super) fn command(root: &Path, args: &[&str]) -> Result<String, String> {
    let _lock = write_lock(root)?;
    let mut data = Agenda::read(root)?;
    let parse = |s: &str| s.parse::<u32>().map_err(|_| HELP.to_owned());
    match args {
        [] | ["help"] => return Ok(HELP.into()),
        ["list"] => {
            let mut lines = vec!["本机人物（选择编号，或不关联）：".to_owned()];
            for p in &data.people {
                lines.push(format!("#{} {} · {}", p.id, p.hint, p.name));
            }
            return Ok(lines.join("\n"));
        }
        ["find", label] => return Ok(selection(&data, label)),
        ["show", id] => return Ok(show(&data, parse(id)?)),
        _ => {}
    }
    let next = data.next_version()?;
    let result = match args {
        ["add", name, hint] => {
            if !word(name)
                || !word(hint)
                || data.people.len() >= LIMIT_PEOPLE
                || data
                    .people
                    .iter()
                    .any(|p| p.name == *name && p.hint == *hint)
            {
                return Err("人物资料无效、已存在或已满。".into());
            }
            data.people.push(Person {
                id: next,
                name: (*name).into(),
                hint: (*hint).into(),
                aliases: vec![],
            });
            format!("已保存人物 #{next}。")
        }
        ["alias", id, alias] => {
            let id = parse(id)?;
            if !word(alias) {
                return Err("别名无效。".into());
            }
            let person = data
                .people
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or("未找到人物。")?;
            if person.aliases.len() >= LIMIT_ALIASES
                || person.name == *alias
                || person.aliases.iter().any(|a| a.as_str() == *alias)
            {
                return Err("别名已存在或已满。".into());
            }
            person.aliases.push((*alias).into());
            format!("已为人物 #{id} 添加别名。")
        }
        ["unalias", id, alias] => {
            let id = parse(id)?;
            let person = data
                .people
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or("未找到人物。")?;
            let before = person.aliases.len();
            person.aliases.retain(|a| a.as_str() != *alias);
            if person.aliases.len() == before {
                return Err("未找到别名。".into());
            }
            format!("已删除人物 #{id} 的别名。")
        }
        ["add-item", person, due, parts @ ..] if !parts.is_empty() => {
            add_item(&mut data, parse(person)?, due, parts, next)?
        }
        ["tag", id, person] => {
            let id = parse(id)?;
            let person = if *person == "off" {
                None
            } else {
                Some(parse(person)?)
            };
            if person.is_some_and(|p| !data.people.iter().any(|i| i.id == p)) {
                return Err("未找到人物。".into());
            }
            let item = data
                .items
                .iter()
                .find(|i| i.id == id)
                .ok_or("未找到这项安排。")?;
            if item.person == person {
                return Ok("人物关联没有变化。".into());
            }
            if !item.done
                && data.items.iter().any(|other| {
                    other.id != id
                        && !other.done
                        && other.person == person
                        && other.due == item.due
                        && other.text == item.text
                })
            {
                return Err("已有相同人物、日期和内容的待办。".into());
            }
            data.item_mut(id)?.person = person;
            super::recurring::touch(&mut data, id, next);
            format!("已更新事项 #{id} 的人物关联。")
        }
        _ => return Err(HELP.into()),
    };
    data.schema_version = data.schema_version.max(3);
    data.version = next;
    save(root, &data)?;
    Ok(result)
}

#[cfg(test)]
mod tests;
