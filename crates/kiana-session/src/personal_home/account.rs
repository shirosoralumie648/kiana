//! File-backed deployment of the same account desk used by the Worker.
//! A distinct file keeps account traffic out of local portfolio migrations,
//! ordinary Work conversations and existing personal preferences.
use super::*;
use crate::subagent::result::sha256_hex;
use kiana_pm_core::{Desk, Store};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u8,
    desk: Desk,
}

fn read_snapshot(bytes: &[u8]) -> io::Result<Desk> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(io::Error::other)?;
    if value.get("version").is_some() {
        let snapshot: Snapshot = serde_json::from_value(value).map_err(io::Error::other)?;
        if snapshot.version != 2 {
            return Err(io::Error::other("unsupported account PM snapshot version"));
        }
        Ok(snapshot.desk)
    } else {
        serde_json::from_value(value).map_err(io::Error::other)
    }
}

pub struct AccountDesk {
    path: PathBuf,
    _owner: FileLock,
}

impl AccountDesk {
    pub fn open(agent_dir: &Path, origin: &str, account: &str) -> io::Result<Self> {
        let name = sha256_hex(format!("{origin}\0{account}").as_bytes());
        let dir = agent_dir.join("account-pm");
        private_directory(&dir)?;
        let lock = FileLock::try_acquire_exclusive(dir.join(format!("{name}.lock")))?
            .ok_or_else(|| io::Error::other("此账号已有本机 PM 在运行。"))?;
        Ok(Self {
            path: dir.join(format!("{name}.json")),
            _owner: lock,
        })
    }
}

impl Store for AccountDesk {
    type Failure = io::Error;
    async fn load(&self) -> io::Result<Desk> {
        match private_bytes(&self.path, 2 * 1024 * 1024) {
            Ok(bytes) => read_snapshot(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Desk::default()),
            Err(e) => Err(e),
        }
    }
    async fn save(&self, state: &Desk) -> io::Result<()> {
        write_atomic(
            &self.path,
            &private_json(&Snapshot {
                version: 2,
                desk: state.clone(),
            })?,
            AtomicWriteMode::Private,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_pm_core::{Action, Request, apply};

    #[tokio::test]
    async fn legacy_snapshot_migrates_on_write_and_future_version_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let desk = AccountDesk::open(root.path(), "https://accounts.example", "first").unwrap();
        let legacy = private_json(&Desk::default()).unwrap();
        write_atomic(&desk.path, &legacy, AtomicWriteMode::Private).unwrap();
        let state = desk.load().await.unwrap();
        desk.save(&state).await.unwrap();
        let bytes = private_bytes(&desk.path, 2 * 1024 * 1024).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["version"], 2);
        assert_eq!(desk.load().await.unwrap().revision, 0);
        let future = private_json(&Snapshot {
            version: 3,
            desk: Desk::default(),
        })
        .unwrap();
        assert!(read_snapshot(&future).is_err());
        // A legacy reader cannot treat the versioned envelope as a Desk.
        assert!(serde_json::from_slice::<Desk>(&bytes).is_err());
    }

    #[tokio::test]
    async fn ticket_time_survives_account_reopen_and_rewrite() {
        let root = tempfile::tempdir().unwrap();
        let open = || AccountDesk::open(root.path(), "https://accounts.example", "first").unwrap();
        let desk = open();
        let request: Request = serde_json::from_str(
            r#"{"id":"time","action":{"type":"message","text":"@docs 检查 README.md 是否存在"}}"#,
        )
        .unwrap();
        let (mut state, _) = apply(&desk, &[], request, 1_000).await.unwrap();
        state.tickets[0].time = Some(kiana_pm_core::TicketTime {
            earliest_start: Some(10_000),
            deadline: Some(20_000),
            timezone: "+08:00".into(),
        });
        desk.save(&state).await.unwrap();
        drop(desk);
        let desk = open();
        let state = desk.load().await.unwrap();
        assert_eq!(
            state.tickets[0].time.as_ref().unwrap().earliest_start,
            Some(10_000)
        );
        desk.save(&state).await.unwrap();
        drop(desk);
        let state = open().load().await.unwrap();
        assert_eq!(
            state.tickets[0].time.as_ref().unwrap().deadline,
            Some(20_000)
        );
    }

    #[tokio::test]
    async fn one_writer_per_account_and_no_portfolio_format_changes() {
        let root = tempfile::tempdir().unwrap();
        let open = |account| AccountDesk::open(root.path(), "https://accounts.example", account);
        let desk = open("first").unwrap();
        assert!(open("first").is_err());
        let prefs = Request {
            id: "pref".into(),
            action: Action::Preferences {
                project: Some("docs".into()),
            },
        };
        apply(&desk, &[], prefs, 500).await.unwrap();
        drop(desk);
        assert_eq!(
            open("first")
                .unwrap()
                .load()
                .await
                .unwrap()
                .preferences
                .project
                .as_deref(),
            Some("docs")
        );
        assert_eq!(open("second").unwrap().load().await.unwrap().revision, 0);
        assert!(!directory(root.path()).join("portfolio.json").exists());
    }
}
