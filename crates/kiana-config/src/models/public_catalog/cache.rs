//! A cache entry is an authenticated envelope plus the exact signed object.
//! Only the validator and local check time may change on a 304.
use super::wire::{Envelope, Manifest, Snapshot};
use super::{BAD_FORMAT, CatalogResult, MAX_MANIFEST, MAX_SNAPSHOT};
use crate::atomic_file::{AtomicWriteMode, write_atomic};
use crate::auth::lock::{LockOptions, try_lock_sync};
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

const IO: &str = "目录缓存读写失败";
const HEADER_LIMIT: usize = MAX_MANIFEST * 2;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Header {
    pub signed: Envelope,
    pub checked_at: i64,
    pub etag: Option<String>,
}

#[derive(Clone)]
pub(super) struct Record {
    pub header: Header,
    pub bytes: Arc<Vec<u8>>,
    pub snapshot: Arc<Snapshot>,
}

impl Record {
    pub(super) fn new(header: Header, stamp: &Manifest, bytes: Vec<u8>) -> CatalogResult<Self> {
        let snapshot = Snapshot::parse(stamp, &bytes)?;
        Ok(Self {
            header,
            bytes: Arc::new(bytes),
            snapshot: Arc::new(snapshot),
        })
    }

    pub(super) fn load(
        path: &Path,
        key: &VerifyingKey,
        builtin: i64,
    ) -> CatalogResult<Option<Self>> {
        match path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_file() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(IO),
        }
        let mut raw = Vec::new();
        fs::File::open(path)
            .map_err(|_| IO)?
            .take((HEADER_LIMIT + MAX_SNAPSHOT + 2) as u64)
            .read_to_end(&mut raw)
            .map_err(|_| IO)?;
        let pos = raw
            .iter()
            .position(|c| *c == b'\n')
            .filter(|p| *p <= HEADER_LIMIT)
            .ok_or(BAD_FORMAT)?;
        let header: Header = serde_json::from_slice(&raw[..pos]).map_err(|_| BAD_FORMAT)?;
        let stamp = header.signed.verify(key)?;
        if stamp.version <= builtin && !stamp.matches_builtin(builtin) {
            return Ok(None);
        }
        Self::new(header, &stamp, raw.split_off(pos + 1)).map(Some)
    }

    // A slower process must never overwrite a fresher verified snapshot.
    pub(super) fn save(&self, path: &Path, key: &VerifyingKey, builtin: i64) -> CatalogResult<()> {
        if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(dir).map_err(|_| IO)?;
        }
        let _guard = try_lock_sync(path, &LockOptions::sync_default())
            .map_err(|_| "另一进程正在更新目录缓存")?;
        if let Ok(Some(other)) = Self::load(path, key, builtin)
            && (other.snapshot.version > self.snapshot.version
                || (other.snapshot.version == self.snapshot.version && other.bytes != self.bytes))
        {
            return Err("本机已有更新的目录或相同版本内容冲突");
        }
        let header = serde_json::to_value(&self.header).map_err(|_| BAD_FORMAT)?;
        let mut raw = kiana_json::stringify_native(&header).into_bytes();
        if raw.len() > HEADER_LIMIT {
            return Err(BAD_FORMAT);
        }
        raw.push(b'\n');
        raw.extend_from_slice(&self.bytes);
        write_atomic(path, &raw, AtomicWriteMode::Private).map_err(|_| IO)
    }
}
