//! The server is the resume cursor. A lost HTTP acknowledgement is resolved
//! by checking the committed prefix before another PUT, never by assuming a
//! timed-out write failed. Neither progress nor titles are stored in clear.
use super::{
    Result,
    keys::{self, Keys},
    snapshot::{self, Item},
    source::Policy,
};
use kiana_config::cloud::{DeviceSession, load_device_session};
use kiana_protocol::mesh_sync::backup::{
    HEADERS, Head, Listing, MAX_CHUNK, MAX_STREAM, OVERHEAD, Part, ZERO,
};
use reqwest::{Method, RequestBuilder, Response};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

const INVALID: &str = "备份服务返回了无效记录，未继续操作。";
const NETWORK: &str = "连接备份服务失败。重新联网后执行 kiana backup now 将从已保存的分片继续。";
const KEY: &str = "云端已有另一份备份密钥。请从原设备导出恢复文件，再用 kiana backup key import 导入。若密钥已丢失，可在网页备份页核对并清空旧备份后重新上传。";

pub(super) struct Remote {
    pub session: DeviceSession,
    pub heads: BTreeMap<String, Head>,
}

async fn send(request: RequestBuilder) -> Result<Response> {
    let response = request.send().await.map_err(|_| NETWORK)?;
    match response.status().as_u16() {
        200 | 201 => Ok(response),
        401 | 403 => Err("设备登录已失效，请重新登录。".into()),
        409 => {
            let error = bounded(response, 4096)
                .await
                .ok()
                .and_then(|body| serde_json::from_slice::<serde_json::Value>(&body).ok());
            match error.as_ref().and_then(|error| error["error"].as_str()) {
                Some("backup_capacity_reached") => {
                    Err("备份容量已满。请在网页备份页删除不再需要的备份，然后重试。".into())
                }
                Some("backup_vault_mismatch") => Err(KEY.into()),
                _ => Err("备份进度已变化或已达到容量上限。请检查 backup status 后重试。".into()),
            }
        }
        413 => Err("备份分片超出服务限制。".into()),
        _ => Err(NETWORK.into()),
    }
}

async fn bounded(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if data.len() + chunk.len() > limit {
            return Err(INVALID.into());
        }
        data.extend(chunk);
    }
    Ok(data)
}

impl Remote {
    pub async fn connect(session: DeviceSession) -> Result<Self> {
        let mut heads = BTreeMap::new();
        let mut last = String::new();
        loop {
            let url = format!("/api/backups?after={last}");
            let r = send(
                session
                    .request(Method::GET, &url)
                    .map_err(|e| e.to_string())?,
            )
            .await?;
            let data = bounded(r, 1024 * 1024).await?;
            let page: Listing = serde_json::from_slice(&data).map_err(|_| INVALID)?;
            if page.more && page.items.is_empty() {
                return Err(INVALID.into());
            }
            for item in page.items {
                if !item.valid() || item.stream <= last {
                    return Err(INVALID.into());
                }
                last.clone_from(&item.stream);
                heads.insert(last.clone(), item);
            }
            if !page.more {
                break;
            }
        }
        Ok(Self { session, heads })
    }
    pub fn vault(&self) -> Option<&str> {
        self.heads.values().next().map(|h| h.vault.as_str())
    }

    pub fn keys(&self, dir: &Path, create: bool) -> Result<Keys> {
        let id = keys::account(&self.session);
        let keys = Keys::load(dir, &id, create && self.heads.is_empty())?;
        if self.heads.values().any(|h| h.vault != keys.vault) {
            return Err(KEY.into());
        }
        Ok(keys)
    }

    fn still_enrolled(&self) -> Result<()> {
        if load_device_session()
            .map_err(|e| e.to_string())?
            .is_some_and(|s| {
                s.origin == self.session.origin
                    && s.account_id == self.session.account_id
                    && s.device_id == self.session.device_id
                    && s.access_token() == self.session.access_token()
            })
        {
            return Ok(());
        }
        Err("设备凭据已变更，已停止备份。".into())
    }

    pub async fn upload(
        &mut self,
        keys: &Keys,
        policy: &Policy,
        dir: &Path,
        item: Item,
        data: &[u8],
    ) -> Result<usize> {
        let project = keys.name(&format!("project/{}", item.project()));
        let family = keys.name(&item.identity());
        let mut stream = family.clone();
        // A revision's stable content commitment lets current clients locate
        // an identical retained snapshot even after an older stream is removed.
        let mut revision = keys.prefix(&family);
        revision.update(data);
        let revised_stream = keys.name(&format!(
            "revision-content/{family}/{}",
            keys::tag(&revision)
        ));
        if self.heads.contains_key(&revised_stream) {
            stream.clone_from(&revised_stream);
        }
        let (mut index, mut previous, offset, mut prefix) = loop {
            let mut ctx = keys.prefix(&stream);
            let Some(head) = self.heads.get(&stream) else {
                break (0, ZERO.to_owned(), 0, ctx);
            };
            if head.project == project
                && let Some(existing) = data.get(..head.length as usize)
            {
                ctx.update(existing);
                if keys::tag(&ctx) == head.tag {
                    if existing.len() == data.len() && head.committed == head.parts {
                        return Ok(0);
                    }
                    if existing.len() < data.len() {
                        break (head.parts, head.tag.clone(), existing.len(), ctx);
                    }
                }
            }
            // An edit, shortening, or independent change on another machine
            // starts a new stream. The earlier version stays recoverable.
            if stream == revised_stream {
                // Existing coverage at a content-derived ID must match its content.
                return Err(INVALID.into());
            }
            stream.clone_from(&revised_stream);
        };
        let chunks = data[offset..].chunks(MAX_CHUNK);
        let count = chunks.len();
        for (n, plain) in chunks.enumerate() {
            prefix.update(plain);
            let tag = keys::tag(&prefix);
            let complete = n + 1 == count;
            let part = Part {
                vault: keys.vault.clone(),
                project: project.clone(),
                stream: stream.clone(),
                index,
                previous,
                tag: tag.clone(),
                complete,
            };
            let bytes = keys.seal(&part, plain)?;
            policy.require(dir)?;
            self.still_enrolled()?;
            let mut request = self
                .session
                .request(Method::PUT, &part.path())
                .map_err(|e| e.to_string())?
                .header("content-type", "application/octet-stream")
                .header("x-kiana-backup-family", &family)
                .body(bytes);
            for (header, value) in HEADERS.into_iter().zip(part.values()) {
                request = request.header(header, value);
            }
            send(request).await?;
            previous = tag;
            index += 1;
        }
        self.heads.insert(
            stream.clone(),
            Head {
                stream,
                vault: keys.vault.clone(),
                project,
                tag: previous,
                parts: index,
                committed: index,
                length: data.len() as u64,
                updated_at: kiana_config::cloud::now_ms(),
            },
        );
        Ok(data.len() - offset)
    }

    pub async fn read_part(
        &self,
        head: &Head,
        index: u32,
        key: &Keys,
        prior: &str,
    ) -> Result<(Part, Vec<u8>)> {
        self.still_enrolled()?;
        let path = format!("/api/backups/{}/{index}", head.stream);
        let res = send(
            self.session
                .request(Method::GET, &path)
                .map_err(|e| e.to_string())?,
        )
        .await?;
        let part = Part::from_headers(&head.stream, index, |h| {
            res.headers().get(h)?.to_str().ok().map(str::to_string)
        })
        .ok_or(INVALID)?;
        if part.vault != key.vault || part.project != head.project || part.previous != prior {
            return Err(INVALID.into());
        }
        let mut bytes = bounded(res, MAX_CHUNK + OVERHEAD).await?;
        let data = key.open(&part, &mut bytes)?;
        Ok((part, data))
    }

    pub async fn restore(
        &self,
        head: &Head,
        key: &Keys,
        first: (Part, Vec<u8>),
    ) -> Result<Vec<u8>> {
        let mut prefix = key.prefix(&head.stream);
        let mut out = Vec::new();
        let mut tag = ZERO.to_owned();
        let mut saved = Some(first);
        for index in 0..head.committed {
            let (part, bytes) = match saved.take() {
                Some(pair) => pair,
                None => self.read_part(head, index, key, &tag).await?,
            };
            if out.len() + bytes.len() > MAX_STREAM as usize {
                return Err(INVALID.into());
            }
            prefix.update(&bytes);
            tag = keys::tag(&prefix);
            if tag != part.tag || (index + 1 == head.committed && !part.complete) {
                return Err(INVALID.into());
            }
            out.extend(bytes);
        }
        if head.committed == head.parts && (tag != head.tag || out.len() as u64 != head.length) {
            return Err(INVALID.into());
        }
        Ok(out)
    }
}

/// 试还原只需要读云端分片并交给本地校验；抽成接口便于测试注入损坏和计数。
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub(super) trait Reader: Send + Sync {
    fn heads(&self) -> Vec<Head>;
    async fn first(&self, head: &Head, keys: &Keys) -> Result<(Part, Vec<u8>)>;
    async fn rest(&self, head: &Head, keys: &Keys, first: (Part, Vec<u8>)) -> Result<Vec<u8>>;
}

#[async_trait::async_trait]
impl Reader for Remote {
    fn heads(&self) -> Vec<Head> {
        self.heads
            .values()
            .filter(|head| head.committed > 0)
            .cloned()
            .collect()
    }

    async fn first(&self, head: &Head, keys: &Keys) -> Result<(Part, Vec<u8>)> {
        self.read_part(head, 0, keys, ZERO).await
    }

    async fn rest(&self, head: &Head, keys: &Keys, first: (Part, Vec<u8>)) -> Result<Vec<u8>> {
        self.restore(head, keys, first).await
    }
}

#[derive(Clone)]
pub(super) struct Candidate {
    pub(super) stream: String,
    pub(super) label: Option<String>,
    pub(super) kind: Option<&'static str>,
    pub(super) project: Option<String>,
    pub(super) data: Option<Vec<u8>>,
    pub(super) error: Option<String>,
    pub(super) newer: bool,
}

impl Candidate {
    fn from_item(head: &Head, item: &Item, data: Option<Vec<u8>>, error: Option<String>) -> Self {
        let (kind, label, project) = match item {
            Item::Session { project, id, .. } => ("session", id.clone(), project.clone()),
            Item::Artifact { project, name } => ("artifact", name.clone(), project.clone()),
        };
        Self {
            stream: head.stream.clone(),
            label: Some(label),
            kind: Some(kind),
            project: Some(project),
            data,
            error,
            newer: false,
        }
    }

    fn broken(head: &Head, error: String, newer: bool) -> Self {
        Self {
            stream: head.stream.clone(),
            label: None,
            kind: None,
            project: None,
            data: None,
            error: Some(error),
            newer,
        }
    }
}

/// Read only authenticated first parts while planning. Full payloads are read
/// one at a time after the user has selected destinations.
pub(super) async fn select_metadata(
    reader: &dyn Reader,
    keys: &Keys,
    selector: Option<&str>,
) -> Result<Vec<(Head, Candidate)>> {
    let mut heads = reader.heads();
    heads.sort_by_key(|head| std::cmp::Reverse(head.updated_at));
    let exact_stream = selector.is_some_and(|name| heads.iter().any(|head| head.stream == name));
    if exact_stream {
        heads.retain(|head| selector == Some(head.stream.as_str()));
    }
    let mut selected = Vec::new();
    for head in heads {
        let unknown = |error: String| {
            if exact_stream {
                error
            } else {
                format!(
                    "无法识别备份 {} 的来源，不能确认它是否属于所选范围；未写入。请用备份 ID 单独恢复。原因：{error}",
                    head.stream
                )
            }
        };
        let first = reader.first(&head, keys).await.map_err(&unknown)?;
        let (item, _) = Item::decode(&first.1).map_err(&unknown)?;
        if keys.name(&format!("project/{}", item.project())) != head.project {
            return Err(unknown("备份项目标识不一致。".into()));
        }
        if let Some(name) = selector
            && name != head.stream
            && name != item.label()
            && name != item.project()
        {
            continue;
        }
        let candidate = Candidate::from_item(&head, &item, None, None);
        selected.push((head, candidate));
    }
    if selected.is_empty() {
        return Err("没有匹配的完整备份。请用 kiana backup status 查看可恢复的记录。".into());
    }
    Ok(selected)
}

pub(super) async fn select(
    reader: &dyn Reader,
    keys: &Keys,
    selector: Option<&str>,
) -> Result<Vec<Candidate>> {
    let mut heads = reader.heads();
    heads.sort_by_key(|head| std::cmp::Reverse(head.updated_at));
    let mut items = Vec::new();
    let mut unknown = Vec::new();
    for head in heads {
        let by_name = selector.is_none() || selector == Some(head.stream.as_str());
        let first = match reader.first(&head, keys).await {
            Ok(value) => value,
            Err(error) => {
                let candidate = Candidate::broken(&head, error, false);
                if by_name {
                    items.push(candidate);
                } else {
                    unknown.push(candidate);
                }
                continue;
            }
        };
        let item = match Item::decode(&first.1) {
            Ok((item, _)) => item,
            Err(error) => {
                let newer = snapshot::newer_item(&first.1);
                let mut candidate = Candidate::broken(&head, error, newer);
                if let Some(split) = first.1.iter().take(4096).position(|&c| c == b'\n')
                    && let Ok(Value::Object(map)) =
                        serde_json::from_slice::<Value>(&first.1[..split])
                {
                    candidate.project = map
                        .get("project")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    candidate.label = map
                        .get("id")
                        .or_else(|| map.get("name"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    candidate.kind = match map.get("kind").and_then(Value::as_str) {
                        Some("session") => Some("session"),
                        Some("artifact") => Some("artifact"),
                        _ => None,
                    };
                }
                if by_name {
                    items.push(candidate);
                } else {
                    unknown.push(candidate);
                }
                continue;
            }
        };
        if keys.name(&format!("project/{}", item.project())) != head.project {
            items.push(Candidate::from_item(
                &head,
                &item,
                None,
                Some("备份项目标识不一致。".into()),
            ));
            continue;
        }
        if let Some(name) = selector
            && name != head.stream
            && name != item.label()
            && name != item.project()
        {
            continue;
        }
        let candidate = match reader.rest(&head, keys, first).await {
            Ok(data) => Candidate::from_item(&head, &item, Some(data), None),
            Err(error) => Candidate::from_item(&head, &item, None, Some(error)),
        };
        items.push(candidate);
    }
    if items.is_empty() && !unknown.is_empty() {
        items.extend(unknown);
    }
    if items.is_empty() {
        return Err("没有匹配的完整备份。请用 kiana backup status 查看可恢复的记录。".into());
    }
    Ok(items)
}
