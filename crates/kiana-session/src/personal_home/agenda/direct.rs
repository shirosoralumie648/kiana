//! 只接收本机工作台首页用户刚刚提交的单句，不从会话或附件中提取操作。
use super::*;

#[derive(Debug, thiserror::Error)]
pub enum AgendaInputError {
    #[error("要在哪天做什么？请一次说一件，如“明天九点提醒我交房租”或“添加待办 明天 核对车次”。")]
    Clarify,
    #[error("未保存。{0}")]
    Storage(String),
}

pub enum AgendaSubmission {
    Saved(String),
    Confirm(AgendaPreview),
}

#[derive(Clone, PartialEq, Eq)]
pub struct AgendaPreview {
    owner: String,
    version: u32,
    input: String,
    at: Option<i64>,
    pub summary: String,
}

struct Request<'a> {
    input: &'a str,
    explicit: bool,
    day: &'a str,
    time: Option<String>,
    text: &'a str,
}

fn clock(raw: &str) -> Option<String> {
    if let Some(hour) = raw.strip_suffix('点') {
        let names = "零 一 二 三 四 五 六 七 八 九 十 十一 十二 十三 十四 十五 十六 十七 十八 十九 二十 二十一 二十二 二十三";
        let hour = names
            .split_whitespace()
            .position(|h| h == hour)
            .or_else(|| {
                hour.parse::<u8>()
                    .ok()
                    .filter(|n| *n < 24 && n.to_string() == hour)
                    .map(usize::from)
            })?;
        return Some(format!("{hour:02}:00"));
    }
    (raw.len() == 5 && raw.as_bytes()[2] == b':').then(|| raw.to_owned())
}

fn title(raw: &str) -> Result<(&str, bool), AgendaInputError> {
    let raw = raw.trim();
    let raw = raw.strip_suffix(['。', '！']).unwrap_or(raw);
    let marked = raw.strip_prefix('「').and_then(|s| s.strip_suffix('」'));
    let text = marked.unwrap_or(raw);
    if !valid_text(text) || !text.chars().all(|c| c.is_alphanumeric() || c == ' ') {
        return Err(AgendaInputError::Clarify);
    }
    // 未标明标题边界时，问题、重复、改期、转述和复合要求先请用户改写。
    if marked.is_none()
        && (text.chars().count() > 24
            || text.ends_with(['吗', '呢', '吧', '么'])
            || text.match_indices('点').any(|(i, _)| {
                text[..i].ends_with(|c: char| {
                    c.is_ascii_digit() || "零一二三四五六七八九十两".contains(c)
                })
            })
            || text
                .split_ascii_whitespace()
                .any(|w| matches!(w.to_ascii_lowercase().as_str(), "or" | "and"))
            || [
                "哪",
                "谁",
                "今天",
                "明天",
                "后天",
                "时间",
                "每天",
                "每周",
                "提醒我",
                "改到",
                "改成",
                "推迟",
                "提前",
                "行不行",
                "是不是",
                "可不可以",
                "好不好",
                "如何",
                "怎么",
                "什么",
                "英语",
                "翻译",
                "然后",
                "或者",
                "还是",
            ]
            .iter()
            .any(|&s| text.contains(s)))
    {
        return Err(AgendaInputError::Clarify);
    }
    Ok((text, marked.is_some()))
}

fn parse(input: &str) -> Result<Option<Request<'_>>, AgendaInputError> {
    use AgendaInputError::Clarify;
    let (day, time, text) = if let Some(rest) = input.strip_prefix("添加待办") {
        let rest = rest.trim();
        let (day, text) = rest.split_once(' ').unwrap_or((rest, ""));
        match day {
            "今天" | "明天" => (day, None, text),
            "" | "后天" | "周一" | "周二" | "周三" | "周四" | "周五" | "周六" | "周日" =>
            {
                return Err(Clarify);
            }
            _ => return Ok(None),
        }
    } else {
        let Some((when, text)) = input.split_once("提醒我") else {
            return Ok(None);
        };
        if when.is_empty() {
            let topic = text.trim_start().trim_start_matches("一下").trim_start();
            if [
                "刚才",
                "刚刚",
                "上次",
                "之前",
                "前面",
                "上一轮",
                "我们聊",
                "我们说",
            ]
            .iter()
            .any(|&prefix| topic.starts_with(prefix))
            {
                return Ok(None);
            }
            if title(text).is_ok() {
                return Err(Clarify);
            }
        }
        let Some(day) = ["今天", "明天"].into_iter().find(|&s| when.starts_with(s)) else {
            return Ok(None);
        };
        let raw = when[day.len()..].trim();
        // “今天是谁提醒我开会的”这类普通对话仍交给管家。
        if !raw.chars().all(|c| {
            c.is_ascii_digit()
                || " 零一二三四五六七八九十两点时分半刻早晚上中下午凌晨或还是者到改从推迟:："
                    .contains(c)
        }) {
            return Ok(None);
        }
        (day, Some(clock(raw).ok_or(Clarify)?), text)
    };
    if input.chars().any(char::is_control) {
        return Err(Clarify);
    }
    let (text, explicit) = title(text)?;
    Ok(Some(Request {
        input,
        explicit,
        day,
        time,
        text,
    }))
}

pub(crate) fn submit(
    root: impl FnOnce() -> Result<std::path::PathBuf, String>,
    owner: &str,
    input: &str,
    confirmed: Option<&AgendaPreview>,
) -> Result<Option<AgendaSubmission>, AgendaInputError> {
    let Some(request) = parse(input)? else {
        return Ok(None);
    };
    let root = root().map_err(AgendaInputError::Storage)?;
    insert(&root, owner, request, confirmed, Local::now)
        .map(Some)
        .map_err(AgendaInputError::Storage)
}

fn insert<Tz: TimeZone>(
    root: &Path,
    owner: &str,
    request: Request<'_>,
    confirmed: Option<&AgendaPreview>,
    now: impl Fn() -> DateTime<Tz>,
) -> Result<AgendaSubmission, String> {
    let today = now().date_naive();
    let saving = request.explicit || confirmed.is_some();
    let _lock = saving.then(|| write_lock(root)).transpose()?;
    let mut data = Agenda::read(root)?;
    let now = now();
    if data.profile != owner || today != now.date_naive() {
        return Err("档案或日期已变，请重新核对。".into());
    }
    let version = data.version;
    let due = date(Some(request.day.into()), today)?.ok_or(USAGE)?;
    let id = data.apply(
        AgendaEdit::Add {
            due: Some(due.clone()),
            text: request.text.into(),
        },
        now.clone(),
        false,
    )?;
    // 两步都通过才写一次，避免留下没有提醒的待办。
    let (detail, summary) = if let Some(time) = request.time {
        let local_time = format!("{due} {time}");
        data.apply(
            AgendaEdit::SetReminder {
                id,
                local_time: local_time.clone(),
            },
            now,
            false,
        )?;
        (
            format!("本机 {local_time} 提醒，需保持工作台运行"),
            format!("本机 {local_time} · {}", request.text),
        )
    } else {
        (
            format!("{due} 待办"),
            format!("{due} 待办 · {}", request.text),
        )
    };
    let preview = AgendaPreview {
        owner: owner.into(),
        version,
        input: request.input.into(),
        at: data.item_mut(id)?.reminder.as_ref().map(|r| r.at),
        summary,
    };
    if !saving {
        return Ok(AgendaSubmission::Confirm(preview));
    }
    if confirmed.is_some_and(|seen| *seen != preview) {
        return Err("安排或本机时间已变化，请重新核对。".into());
    }
    save(root, &data)?;
    Ok(AgendaSubmission::Saved(format!(
        "已添加 #{id} · {}\n{detail}。\n撤销用 :work agenda remove {id}",
        request.text
    )))
}

#[cfg(test)]
mod tests;
