//! Durable governance state used to reopen a Work workflow.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::work_d0::WorkUid;
use crate::work_engine::storage;

use super::project::{ProjectState, blocked};
use super::{WorkProjectError, WorkStrategy};

const VERSION: u32 = 1;

#[derive(Serialize)]
struct SnapshotRef<'a> {
    version: u32,
    work: &'a WorkUid,
    issuer: &'a str,
    strategy: WorkStrategy,
    state: &'a ProjectState,
}

#[derive(Deserialize)]
pub(super) struct Snapshot {
    version: u32,
    work: WorkUid,
    issuer: String,
    pub(super) strategy: WorkStrategy,
    pub(super) state: ProjectState,
}

pub(super) fn load(
    path: &Path,
    work: &WorkUid,
    issuer: &str,
) -> Result<Snapshot, WorkProjectError> {
    let snapshot: Snapshot = storage::load(path)?;
    if snapshot.version != VERSION || &snapshot.work != work || snapshot.issuer != issuer {
        return Err(blocked(
            "saved Work project does not match its identity or authority",
        ));
    }
    Ok(snapshot)
}

pub(super) fn save(
    path: &Path,
    work: &WorkUid,
    issuer: &str,
    strategy: WorkStrategy,
    state: &ProjectState,
) -> Result<(), WorkProjectError> {
    storage::save(
        path,
        &SnapshotRef {
            version: VERSION,
            work,
            issuer,
            strategy,
            state,
        },
    )?;
    Ok(())
}

pub(super) mod uuid_keys {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
    use uuid::Uuid;

    pub(in crate::work_pm_v2) fn serialize<T: Serialize, S: Serializer>(
        map: &BTreeMap<Uuid, T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_map(map.iter().map(|(id, value)| (id.to_string(), value)))
    }

    pub(in crate::work_pm_v2) fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<Uuid, T>, D::Error> {
        BTreeMap::<String, T>::deserialize(deserializer)?
            .into_iter()
            .map(|(key, value)| Ok((Uuid::parse_str(&key).map_err(de::Error::custom)?, value)))
            .collect()
    }
}
