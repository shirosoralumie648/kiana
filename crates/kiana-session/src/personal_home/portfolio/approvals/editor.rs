//! Approval-only discovery for a trusted local IDE window. This never
//! publishes its full Host bearer or adds a synthetic ticket to Work.
//! A lock held on the exact registration file invalidates it on a crash.
use super::*;

const LABEL: &str = "Kiana IDE";

pub struct EditorOwner {
    root: PathBuf,
    cwd: PathBuf,
    key: String,
    session: String,
    launch: String,
}

fn location(root: &Path, key: &str) -> PathBuf {
    root.join("editor-approvals").join(format!("{key}.json"))
}

impl EditorOwner {
    pub fn open(root: PathBuf, cwd: PathBuf, session: String) -> Result<Self> {
        if crate::provenance::is_ephemeral_env() || !valid_offer(&session) {
            return Err("当前会话不支持跨窗口审批。".into());
        }
        let key = binding(&cwd)?;
        Ok(Self {
            root,
            cwd,
            key,
            session,
            launch: format!("ide-{}", uuid::Uuid::new_v4()),
        })
    }

    pub fn id(&self) -> &str {
        &self.launch
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    pub fn check(&self, request: &ApprovalRecord) -> Option<String> {
        (request.work_id == 0
            && request.work_uid.is_none()
            && request
                .run_id
                .strip_prefix("foreground-")
                .is_some_and(valid_offer)
            && binding(&self.cwd).ok()? == self.key)
            .then(|| LABEL.to_owned())
    }

    pub fn publish(
        &self,
        request: &ApprovalRecord,
        port: u16,
        token: &str,
    ) -> Result<Registration> {
        self.check(request)
            .ok_or("当前审批不属于这个编辑器项目。")?;
        self.register(port, token)
    }

    fn register(&self, port: u16, token: &str) -> Result<Registration> {
        let path = location(&self.root, &self.key);
        private_directory(path.parent().expect("editor directory")).map_err(error)?;
        let endpoint = ApprovalEndpoint {
            version: VERSION,
            profile: self.key.clone(),
            ticket: self.launch.clone(),
            project: LABEL.to_owned(),
            run_id: self.session.clone(),
            work_id: 0,
            work_uid: String::new(),
            port,
            token: token.to_owned(),
        };
        write_atomic(
            &path,
            &private_json(&endpoint).map_err(error)?,
            AtomicWriteMode::Private,
        )
        .map_err(error)?;
        let mut registration = Registration {
            path,
            token: token.to_owned(),
            _lock: None,
        };
        let file = private_reader(&registration.path, MAX_ENDPOINT_BYTES).map_err(error)?;
        file.try_lock().map_err(error)?;
        registration._lock = Some(file);
        Ok(registration)
    }
}

pub(super) fn live(root: &Path, cwd: &Path) -> Option<ApprovalEndpoint> {
    let dir = root.join("editor-approvals");
    check_directory(&dir).ok()?;
    let key = binding(cwd).ok()?;
    let path = location(root, &key);
    let file = private_reader(&path, MAX_ENDPOINT_BYTES).ok()?;
    if !matches!(
        file.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    ) {
        return None;
    }
    let endpoint: ApprovalEndpoint =
        serde_json::from_reader(file.take(MAX_ENDPOINT_BYTES + 1)).ok()?;
    (endpoint.version == VERSION
        && endpoint.profile == key
        && endpoint.project == LABEL
        && endpoint
            .ticket
            .strip_prefix("ide-")
            .is_some_and(valid_offer)
        && valid_offer(&endpoint.run_id)
        && endpoint.work_id == 0
        && endpoint.work_uid.is_empty()
        && endpoint.port != 0
        && endpoint.token.len() == 64
        && endpoint.token.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(endpoint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn approval_discovery_requires_matching_project_and_live_file_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("checkout");
        fs::create_dir(&cwd).unwrap();
        let root = tmp.path().join("state");
        let owner =
            EditorOwner::open(root.clone(), cwd.clone(), uuid::Uuid::new_v4().to_string()).unwrap();
        let mut registration = owner.register(8100, &"a".repeat(64)).unwrap();
        let client = ApprovalInbox::for_project(root.clone(), &cwd);
        assert_eq!(client.endpoints()[0].port, 8100);
        assert!(
            ApprovalInbox::for_project(root.clone(), tmp.path())
                .endpoints()
                .is_empty()
        );
        assert!(
            ApprovalInbox::for_ticket(root.clone(), owner.launch.clone())
                .endpoints()
                .is_empty()
        );
        fs::rename(&cwd, tmp.path().join("old")).unwrap();
        fs::create_dir(&cwd).unwrap();
        assert!(client.endpoints().is_empty());
        fs::remove_dir(&cwd).unwrap();
        fs::rename(tmp.path().join("old"), &cwd).unwrap();
        assert_eq!(client.endpoints().len(), 1);
        registration._lock = None;
        assert!(client.endpoints().is_empty());
        drop(registration);
        assert!(!location(&root, &owner.key).exists());
    }
}
