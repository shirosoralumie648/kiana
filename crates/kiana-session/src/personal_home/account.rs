//! File-backed deployment of the same account desk used by the Worker.
//! A distinct file keeps account traffic out of local portfolio migrations,
//! ordinary Work conversations and existing personal preferences.
use super::*;
use crate::subagent::result::sha256_hex;
use kiana_pm_core::{Desk, Store};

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
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Desk::default()),
            Err(e) => Err(e),
        }
    }
    async fn save(&self, state: &Desk) -> io::Result<()> {
        write_atomic(&self.path, &private_json(state)?, AtomicWriteMode::Private)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_pm_core::{Action, Request, apply};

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
