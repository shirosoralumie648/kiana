//! Split large documents across independently bounded native keyring items.

use async_trait::async_trait;
use futures::{StreamExt, TryStreamExt, stream};
use sha2::{Digest, Sha256};

use super::{KeyringError, KeyringKey};

const MANIFEST_PREFIX: &str = "kiana-chunks-v1:";
const RECORD_PREFIX: &str = "kiana-chunk-v1:";
const COUNT_PREFIX: &str = "kiana-chunk-count-v1:";
const MAX_CHUNKS: usize = 4096;
const CONCURRENT_ENTRIES: usize = 4;

#[allow(
    clippy::double_must_use,
    reason = "async_trait adds must_use to methods that already return must-use futures"
)]
#[async_trait]
pub(super) trait EntryStore: Sync {
    const ENTRY_LIMIT: usize;

    async fn read_entry(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError>;
    async fn write_entry(&self, key: &KeyringKey, value: &str) -> Result<(), KeyringError>;
    async fn delete_entry(&self, key: &KeyringKey) -> Result<(), KeyringError>;
}

#[derive(Clone, Copy)]
struct Manifest<'a> {
    slot: usize,
    count: usize,
    digest: &'a str,
}

impl<'a> Manifest<'a> {
    fn parse(value: &'a str) -> Result<Option<Self>, KeyringError> {
        let Some(body) = value.strip_prefix(MANIFEST_PREFIX) else {
            return Ok(None);
        };
        let (slot, rest) = body.split_once(':').ok_or_else(invalid_chunks)?;
        let (count, digest) = rest.split_once(':').ok_or_else(invalid_chunks)?;
        let slot = slot.parse::<usize>().map_err(|_| invalid_chunks())?;
        if slot > 1 || digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid_chunks());
        }
        Ok(Some(Self {
            slot,
            count: parse_count(count)?,
            digest,
        }))
    }
}

fn invalid_chunks() -> KeyringError {
    KeyringError::BackendError("Invalid or incomplete keyring chunk data".into())
}

fn parse_count(value: &str) -> Result<usize, KeyringError> {
    value
        .parse::<usize>()
        .ok()
        .filter(|count| (1..=MAX_CHUNKS).contains(count))
        .ok_or_else(invalid_chunks)
}

fn slot_key(key: &KeyringKey, slot: usize, record: impl std::fmt::Display) -> KeyringKey {
    KeyringKey::new(
        format!("{}-v1-{slot}-{record}", key.service()),
        key.account(),
    )
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn is_encoded_entry(value: &str) -> bool {
    [MANIFEST_PREFIX, RECORD_PREFIX, COUNT_PREFIX]
        .iter()
        .any(|prefix| value.starts_with(prefix))
}

pub(super) fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(char::from(DIGITS[usize::from(byte >> 4)]));
        result.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    result
}

pub(super) async fn read_payload(
    store: &impl EntryStore,
    key: &KeyringKey,
) -> Result<Option<String>, KeyringError> {
    let mut root = store.read_entry(key).await?;
    for _ in 0..3 {
        let Some(value) = root else { return Ok(None) };
        let Some(manifest) = Manifest::parse(&value)? else {
            return Ok(Some(value));
        };
        if let Some(payload) = read_chunks(store, key, manifest).await? {
            return Ok(Some(payload));
        }
        // A reader can overlap a writer's cleanup. Retry only if the committed root changed.
        root = store.read_entry(key).await?;
        if root.as_ref() == Some(&value) {
            break;
        }
    }
    Err(invalid_chunks())
}

async fn read_chunks(
    store: &impl EntryStore,
    key: &KeyringKey,
    manifest: Manifest<'_>,
) -> Result<Option<String>, KeyringError> {
    let chunks: Vec<Option<String>> = stream::iter(0..manifest.count)
        .map(|index| async move { store.read_entry(&slot_key(key, manifest.slot, index)).await })
        .buffered(CONCURRENT_ENTRIES)
        .try_collect()
        .await?;
    let mut payload = String::new();
    for chunk in &chunks {
        let Some(bytes) = chunk
            .as_deref()
            .and_then(|value| value.strip_prefix(RECORD_PREFIX)?.strip_suffix('.'))
        else {
            return Ok(None);
        };
        payload.push_str(bytes);
    }
    let digest = encode_hex(&Sha256::digest(payload.as_bytes()));
    Ok((digest == manifest.digest).then_some(payload))
}

pub(super) async fn write_payload<T: EntryStore>(
    store: &T,
    key: &KeyringKey,
    payload: &str,
) -> Result<(), KeyringError> {
    // The caller serializes writers across processes. Readers only follow the committed root.
    if payload.len() <= T::ENTRY_LIMIT {
        store.write_entry(key, payload).await?;
        let _ = tokio::join!(cleanup_slot(store, key, 0), cleanup_slot(store, key, 1));
        return Ok(());
    }

    let previous = store.read_entry(key).await?;
    let active = previous
        .as_deref()
        .map(Manifest::parse)
        .transpose()?
        .flatten()
        .map(|manifest| manifest.slot);
    let slot = active.map_or(0, |active| 1 - active);
    let chunks = encode_chunks(payload, T::ENTRY_LIMIT - RECORD_PREFIX.len() - 1)?;
    let count = chunks.len();
    let journal = slot_key(key, slot, "count");
    let old_count = read_count(store, &journal).await?;
    // Publish the number of potentially occupied indices before any chunk write. This keeps a
    // failed or interrupted update discoverable for cleanup even if the root is still legacy.
    store
        .write_entry(&journal, &format!("{COUNT_PREFIX}{}", old_count.max(count)))
        .await?;
    stream::iter(chunks.into_iter().enumerate())
        .map(|(index, record)| async move {
            store
                .write_entry(&slot_key(key, slot, index), &record)
                .await
        })
        .buffer_unordered(CONCURRENT_ENTRIES)
        .try_for_each(|()| async { Ok(()) })
        .await?;
    remove_chunks(store, key, slot, count..old_count).await?;
    if count < old_count {
        store
            .write_entry(&journal, &format!("{COUNT_PREFIX}{count}"))
            .await?;
    }
    let digest = encode_hex(&Sha256::digest(payload.as_bytes()));
    let manifest = format!("{MANIFEST_PREFIX}{slot}:{count}:{digest}");
    store.write_entry(key, &manifest).await?;
    if let Some(active) = active {
        let _ = cleanup_slot(store, key, active).await;
    }
    Ok(())
}

fn encode_chunks(mut payload: &str, limit: usize) -> Result<Vec<String>, KeyringError> {
    let mut result = Vec::new();
    while !payload.is_empty() && result.len() < MAX_CHUNKS {
        let (chunk, rest) = payload.split_at(payload.floor_char_boundary(limit));
        result.push(format!("{RECORD_PREFIX}{chunk}."));
        payload = rest;
    }
    if payload.is_empty() {
        Ok(result)
    } else {
        Err(KeyringError::BackendError(
            "Keyring payload is too large".into(),
        ))
    }
}

async fn read_count(store: &impl EntryStore, journal: &KeyringKey) -> Result<usize, KeyringError> {
    let Some(value) = store.read_entry(journal).await? else {
        return Ok(0);
    };
    parse_count(
        value
            .strip_prefix(COUNT_PREFIX)
            .ok_or_else(invalid_chunks)?,
    )
}

pub(super) async fn delete_payload(
    store: &impl EntryStore,
    key: &KeyringKey,
) -> Result<(), KeyringError> {
    store.delete_entry(key).await?;
    tokio::try_join!(cleanup_slot(store, key, 0), cleanup_slot(store, key, 1))?;
    Ok(())
}

async fn cleanup_slot(
    store: &impl EntryStore,
    key: &KeyringKey,
    slot: usize,
) -> Result<(), KeyringError> {
    let journal = slot_key(key, slot, "count");
    let count = read_count(store, &journal).await?;
    if count > 0 {
        remove_chunks(store, key, slot, 0..count).await?;
        store.delete_entry(&journal).await?;
    }
    Ok(())
}

async fn remove_chunks(
    store: &impl EntryStore,
    key: &KeyringKey,
    slot: usize,
    range: std::ops::Range<usize>,
) -> Result<(), KeyringError> {
    stream::iter(range)
        .map(|index| async move { store.delete_entry(&slot_key(key, slot, index)).await })
        .buffer_unordered(CONCURRENT_ENTRIES)
        .try_for_each(|()| async { Ok(()) })
        .await
}

#[cfg(test)]
mod tests;
