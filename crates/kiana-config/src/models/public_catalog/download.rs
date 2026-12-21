//! Unauthenticated public metadata only. Never reuse an account client,
//! inference headers, discovery credentials or a provider-supplied URL.
use super::cache::{Header, Record};
use super::wire::Envelope;
use super::{BAD_FORMAT, CatalogResult, Endpoint, MAX_MANIFEST};
use reqwest::{Client, Response, StatusCode, header};
use std::time::Duration;

const OFFLINE: &str = "云端目录连接失败";
const STATUS: &str = "云端目录服务返回错误";

async fn limited(mut response: Response, max: usize) -> CatalogResult<Vec<u8>> {
    if response.status() != StatusCode::OK {
        return Err(STATUS);
    }
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Err(BAD_FORMAT);
    }
    let mut body = Vec::new();
    while let Some(block) = response.chunk().await.map_err(|_| OFFLINE)? {
        if block.len() > max.saturating_sub(body.len()) {
            return Err(BAD_FORMAT);
        }
        body.extend_from_slice(&block);
    }
    Ok(body)
}

fn validator(tag: &str) -> bool {
    tag.len() <= 256
        && tag.len() >= 2
        && tag.starts_with('"')
        && tag.ends_with('"')
        && tag.bytes().all(|c| c.is_ascii_graphic())
}

pub(super) async fn fetch(
    ep: &Endpoint,
    previous: Option<Record>,
    now: i64,
) -> CatalogResult<Option<Record>> {
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(4))
        .build()
        .map_err(|_| OFFLINE)?;
    let base = format!("{}/api/models/catalog", ep.origin);
    let mut req = client.get(format!("{base}/manifest.json"));
    let etag = previous
        .as_ref()
        .and_then(|r| r.header.etag.as_deref())
        .filter(|s| validator(s));
    if let Some(tag) = etag {
        req = req.header(header::IF_NONE_MATCH, tag);
    }
    let res = req.send().await.map_err(|_| OFFLINE)?;
    if res.status() == StatusCode::NOT_MODIFIED {
        if etag.is_none() {
            return Err("目录没有可复用的缓存");
        }
        return Ok(previous.map(|mut record| {
            record.header.checked_at = now;
            record
        }));
    }
    let etag = res
        .headers()
        .get(header::ETAG)
        .and_then(|h| h.to_str().ok())
        .filter(|s| validator(s))
        .map(str::to_owned);
    let signed: Envelope =
        serde_json::from_slice(&limited(res, MAX_MANIFEST).await?).map_err(|_| BAD_FORMAT)?;
    let stamp = signed.verify(&ep.key)?;
    let floor = previous.as_ref().map_or(ep.builtin, |r| r.snapshot.version);
    if stamp.version < floor {
        return Err("拒绝旧版云端目录");
    }
    if stamp.version == floor && (previous.is_some() || !stamp.matches_builtin(ep.builtin)) {
        let Some(mut record) = previous else {
            return Err("拒绝与内置目录同版本但不同内容的云端目录");
        };
        if signed.payload != record.header.signed.payload {
            return Err("拒绝同版本不同内容的云端目录");
        }
        record.header.etag = etag;
        record.header.checked_at = now;
        return Ok(Some(record));
    }
    let response = client
        .get(format!("{base}/{}.json", stamp.sha256))
        .send()
        .await
        .map_err(|_| OFFLINE)?;
    let body = limited(response, stamp.bytes).await?;
    Record::new(
        Header {
            signed,
            checked_at: now,
            etag,
        },
        &stamp,
        body,
    )
    .map(Some)
}
