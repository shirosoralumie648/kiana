use super::*;
use std::fs::File;
use std::io::Read;

const SOURCE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceSnapshot {
    kind: Option<String>,
    schema_version: u32,
    account: String,
    thread_id: Option<String>,
    subject: Option<String>,
    synced_until: Option<String>,
    #[serde(default)]
    complete: bool,
    error: Option<String>,
    #[serde(default)]
    messages: Vec<SourceMessage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceMessage {
    kind: Option<String>,
    id: String,
    account: Option<String>,
    thread_id: Option<String>,
    from: String,
    #[serde(default)]
    to: Vec<String>,
    subject: Option<String>,
    snippet: Option<String>,
    sent_at: String,
    #[serde(default)]
    reply_kind: ReplyKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReplyKind {
    Automatic,
    Human,
    #[default]
    Unknown,
}

pub(super) struct ParsedMessage {
    pub(super) id: String,
    pub(super) account: Option<String>,
    pub(super) thread_id: Option<String>,
    pub(super) from: String,
    pub(super) to: Vec<String>,
    pub(super) subject: Option<String>,
    pub(super) snippet: Option<String>,
    pub(super) sent_at: String,
    pub(super) sent_at_unix: i64,
    pub(super) reply_kind: ReplyKind,
}

#[derive(Default)]
pub(super) struct SourceView {
    pub(super) parsed: bool,
    pub(super) account: String,
    pub(super) thread_id: Option<String>,
    pub(super) subject: Option<String>,
    pub(super) synced_until: Option<i64>,
    pub(super) complete: bool,
    pub(super) error: Option<String>,
    pub(super) messages: Vec<ParsedMessage>,
    pub(super) reason: Option<String>,
}

fn parse_message(msg: SourceMessage) -> Option<ParsedMessage> {
    if msg.kind.as_deref().is_some_and(|kind| kind != "message") {
        return None;
    }
    if msg.sent_at.len() > 64 {
        return None;
    }
    let sent_at_unix = parse_rfc3339(&msg.sent_at)?;
    let id = sanitize(&msg.id, 200)?;
    let from = sanitize(&msg.from, 320)?;
    if !valid_address(&from) {
        return None;
    }
    let account = match msg.account {
        Some(value) => {
            let value = sanitize(&value, 320)?;
            if !valid_address(&value) {
                return None;
            }
            Some(value)
        }
        None => None,
    };
    let thread_id = match msg.thread_id {
        Some(value) => {
            let value = sanitize(&value, 256)?;
            if !valid_thread(&value) {
                return None;
            }
            Some(value)
        }
        None => None,
    };
    if !msg.to.iter().all(|value| valid_address(value)) {
        return None;
    }
    Some(ParsedMessage {
        id,
        account,
        thread_id,
        from,
        to: msg.to.iter().map(|value| value.trim().to_owned()).collect(),
        subject: msg.subject.and_then(|s| sanitize(&s, 200)),
        snippet: msg.snippet.and_then(|s| sanitize(&s, 300)),
        sent_at: msg.sent_at.trim().to_owned(),
        sent_at_unix,
        reply_kind: msg.reply_kind,
    })
}

impl SourceView {
    fn failed(reason: impl Into<String>) -> Self {
        Self {
            reason: Some(reason.into()),
            ..Self::default()
        }
    }

    fn from_sync(sync: SourceSnapshot, raw_messages: Vec<SourceMessage>) -> Self {
        if sync.schema_version != 1 {
            return Self::failed("来源 schema_version 不支持");
        }
        let Some(account) = sanitize(&sync.account, 320).filter(|value| valid_address(value))
        else {
            return Self::failed("来源账号格式有误");
        };
        let thread_id = match sync.thread_id {
            Some(value) => match sanitize(&value, 256).filter(|value| valid_thread(value)) {
                Some(value) => Some(value),
                None => return Self::failed("来源线程格式有误"),
            },
            None => None,
        };
        let synced_until = match sync.synced_until {
            Some(value) => match parse_rfc3339(&value) {
                Some(at) => Some(at),
                None => return Self::failed("来源 synced_until 不是 RFC3339 时间"),
            },
            None => None,
        };
        let mut messages = Vec::with_capacity(raw_messages.len());
        for message in raw_messages {
            let Some(parsed) = parse_message(message) else {
                return Self::failed("来源消息格式有误");
            };
            messages.push(parsed);
        }
        Self {
            parsed: true,
            account,
            thread_id,
            subject: sync.subject.and_then(|s| sanitize(&s, 200)),
            synced_until,
            complete: sync.complete,
            error: sync.error.and_then(|e| sanitize(&e, 200)),
            messages,
            reason: None,
        }
    }

    pub(super) fn targets_wait(&self, wait: &ReplyWait) -> bool {
        self.parsed
            && same_address(&self.account, &wait.account)
            && self
                .thread_id
                .as_deref()
                .is_none_or(|thread| thread == wait.thread_id)
    }

    pub(super) fn matching_reply(&self, wait: &ReplyWait) -> Option<&ParsedMessage> {
        let kind = if wait.mode == ReplyMode::Human {
            Some(ReplyKind::Human)
        } else {
            None
        };
        let reply = self.matching_kind(wait, kind)?;
        if wait.mode == ReplyMode::Human
            && self.conflicting_human_id(wait, Some(&reply.id)).is_some()
        {
            return None;
        }
        Some(reply)
    }

    pub(super) fn conflicting_human_id(
        &self,
        wait: &ReplyWait,
        id: Option<&str>,
    ) -> Option<&ParsedMessage> {
        if !self.targets_wait(wait) {
            return None;
        }
        let mut kinds =
            std::collections::HashMap::<&str, (Option<(usize, &ParsedMessage)>, bool)>::new();
        for (index, msg) in self.messages.iter().enumerate() {
            if id.is_some_and(|id| msg.id != id) || !self.message_matches(wait, msg) {
                continue;
            }
            let entry = kinds.entry(&msg.id).or_default();
            if msg.reply_kind == ReplyKind::Human {
                if entry
                    .0
                    .is_none_or(|(_, old)| precise_time(&msg.sent_at) < precise_time(&old.sent_at))
                {
                    entry.0 = Some((index, msg));
                }
            } else {
                entry.1 = true;
            }
        }
        kinds
            .into_values()
            .filter_map(|(human, other)| other.then_some(human).flatten())
            .min_by_key(|(index, msg)| (precise_time(&msg.sent_at), *index))
            .map(|(_, msg)| msg)
    }

    pub(super) fn matching_kind(
        &self,
        wait: &ReplyWait,
        kind: Option<ReplyKind>,
    ) -> Option<&ParsedMessage> {
        self.matching_kind_id(wait, kind, None)
    }

    pub(super) fn matching_kind_id(
        &self,
        wait: &ReplyWait,
        kind: Option<ReplyKind>,
        id: Option<&str>,
    ) -> Option<&ParsedMessage> {
        if !self.targets_wait(wait) {
            return None;
        }
        let mut best: Option<&ParsedMessage> = None;
        for msg in &self.messages {
            if kind.is_some_and(|kind| msg.reply_kind != kind) || id.is_some_and(|id| msg.id != id)
            {
                continue;
            }
            if !self.message_matches(wait, msg) {
                continue;
            }
            if best
                .is_none_or(|current| precise_time(&msg.sent_at) < precise_time(&current.sent_at))
            {
                best = Some(msg);
            }
        }
        best
    }

    fn message_matches(&self, wait: &ReplyWait, msg: &ParsedMessage) -> bool {
        let account = msg.account.as_deref().unwrap_or(self.account.as_str());
        let thread = msg.thread_id.as_deref().or(self.thread_id.as_deref());
        same_address(account, &wait.account)
            && thread == Some(wait.thread_id.as_str())
            && same_address(&msg.from, &wait.from)
            && !same_address(&msg.from, &wait.account)
            && (msg.to.is_empty() || msg.to.iter().any(|to| same_address(to, &wait.account)))
            && msg.sent_at_unix >= wait.since
    }

    pub(super) fn coverage(&self, wait: &ReplyWait, zone: FixedOffset) -> Result<(), String> {
        if !self.parsed {
            return Err(self.reason.clone().unwrap_or_else(|| "无法读取来源".into()));
        }
        if !same_address(&self.account, &wait.account) {
            return Err("来源账号与等待账号不一致".into());
        }
        if let Some(thread) = &self.thread_id
            && thread != &wait.thread_id
        {
            return Err("来源线程与等待线程不一致".into());
        }
        if let Some(error) = &self.error {
            return Err(describe_error(error));
        }
        if !self.complete {
            return Err("来源未完整同步，可能分页未读完".into());
        }
        let Some(synced) = self.synced_until else {
            return Err("来源未提供同步截止时间".into());
        };
        if synced < wait.deadline_at {
            return Err(format!(
                "来源只同步到 {}，未覆盖截止时间 {}",
                format_at(synced, zone),
                wait.deadline_local
            ));
        }
        Ok(())
    }

    pub(super) fn thread_context(
        &self,
        wait: &ReplyWait,
        zone: FixedOffset,
    ) -> (Option<String>, Option<String>) {
        if !self.targets_wait(wait) {
            return (None, None);
        }
        let mut latest: Option<&ParsedMessage> = None;
        for msg in &self.messages {
            let account = msg.account.as_deref().unwrap_or(self.account.as_str());
            if !same_address(account, &wait.account) {
                continue;
            }
            let thread = msg.thread_id.as_deref().or(self.thread_id.as_deref());
            if thread != Some(wait.thread_id.as_str()) {
                continue;
            }
            if latest.is_none_or(|current| msg.sent_at_unix > current.sent_at_unix) {
                latest = Some(msg);
            }
        }
        let subject = self
            .subject
            .clone()
            .or_else(|| latest.and_then(|msg| msg.subject.clone()));
        let last = latest.and_then(|msg| {
            let text = match &msg.snippet {
                Some(snippet) => format!(
                    "{} {}（{}）「{}」",
                    format_at(msg.sent_at_unix, zone),
                    msg.from,
                    msg.id,
                    snippet
                ),
                None => format!(
                    "{} {}（{}）",
                    format_at(msg.sent_at_unix, zone),
                    msg.from,
                    msg.id
                ),
            };
            sanitize(&text, 400)
        });
        (subject, last)
    }
}

fn describe_error(raw: &str) -> String {
    let value = raw.trim();
    match value.to_ascii_lowercase().as_str() {
        "auth_expired"
        | "unauthorized"
        | "authorization_expired"
        | "token_expired"
        | "授权失效" => "授权失效，无法确认".into(),
        "offline" | "network" | "network_error" | "disconnected" | "断网" => {
            "网络不可用，无法确认".into()
        }
        "pagination_incomplete" | "incomplete_pages" | "page_incomplete" | "分页未读完" => {
            "分页未读完，无法确认".into()
        }
        _ => format!(
            "来源报告错误：{}",
            sanitize(value, 120).unwrap_or_else(|| "未知".into())
        ),
    }
}

pub(super) fn read_source(path: &str) -> SourceView {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(_) => return SourceView::failed("无法读取来源文件（不存在或不可读）"),
    };
    if !meta.file_type().is_file() {
        return SourceView::failed("来源不是普通文件");
    }
    if meta.len() > SOURCE_BYTES {
        return SourceView::failed("来源文件超过 2 MiB 上限");
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return SourceView::failed("无法读取来源文件（不存在或不可读）"),
    };
    let mut bytes = Vec::new();
    if file.take(SOURCE_BYTES + 1).read_to_end(&mut bytes).is_err() {
        return SourceView::failed("无法读取来源文件（不存在或不可读）");
    }
    if bytes.len() as u64 > SOURCE_BYTES {
        return SourceView::failed("来源文件超过 2 MiB 上限");
    }
    parse_source_bytes(&bytes)
}

pub(super) fn parse_source_bytes(bytes: &[u8]) -> SourceView {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return SourceView::failed("来源不是有效的 UTF-8 文本");
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return SourceView::failed("来源格式无法识别");
    }
    if let Ok(mut snapshot) = serde_json::from_str::<SourceSnapshot>(trimmed)
        && snapshot.kind.is_none()
    {
        let messages = std::mem::take(&mut snapshot.messages);
        return SourceView::from_sync(snapshot, messages);
    }
    let mut sync: Option<SourceSnapshot> = None;
    let mut messages = Vec::new();
    for line in trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return SourceView::failed("来源格式无法识别");
        };
        let Some(kind) = value.get("kind").and_then(Value::as_str).map(str::to_owned) else {
            return SourceView::failed("来源格式无法识别");
        };
        match kind.as_str() {
            "sync" => {
                let Ok(parsed) = serde_json::from_value::<SourceSnapshot>(value) else {
                    return SourceView::failed("来源格式无法识别");
                };
                if parsed.kind.as_deref() != Some("sync") || !parsed.messages.is_empty() {
                    return SourceView::failed("来源格式无法识别");
                }
                sync = Some(parsed);
            }
            "message" => {
                let Ok(parsed) = serde_json::from_value::<SourceMessage>(value) else {
                    return SourceView::failed("来源格式无法识别");
                };
                if parsed.kind.as_deref() != Some("message") {
                    return SourceView::failed("来源格式无法识别");
                }
                messages.push(parsed);
            }
            _ => return SourceView::failed("来源格式无法识别"),
        }
    }
    let Some(sync) = sync else {
        return SourceView::failed("来源缺少同步记录");
    };
    SourceView::from_sync(sync, messages)
}
