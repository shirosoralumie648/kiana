use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use super::layers::ConfigLayerSource;
use super::manager::SettingsManager;
use super::manager_types::{SettingsManagerCreateOptions, SettingsScope};
use super::schema::Settings;
use super::storage::{
    InMemorySettingsStorage, SettingsLockCallback, SettingsStorage, SettingsStorageError,
};

enum LoadStatus {
    Waiting(mpsc::Sender<()>),
    Finished,
}

struct PausedSettingsStorage {
    inner: InMemorySettingsStorage,
    paused_scope: SettingsScope,
    load_status: Mutex<Option<mpsc::Sender<LoadStatus>>>,
}

impl PausedSettingsStorage {
    fn new(paused_scope: SettingsScope) -> Self {
        Self {
            inner: InMemorySettingsStorage::new(),
            paused_scope,
            load_status: Mutex::new(None),
        }
    }

    fn set_contents(&self, scope: SettingsScope, contents: &str) {
        self.inner
            .with_lock(scope, &mut |_| Ok(Some(contents.to_string())))
            .unwrap();
    }
}

impl SettingsStorage for PausedSettingsStorage {
    fn with_lock(
        &self,
        scope: SettingsScope,
        callback: &mut SettingsLockCallback<'_>,
    ) -> Result<(), SettingsStorageError> {
        if scope == self.paused_scope {
            let load_status = self.load_status.lock().unwrap().take();
            if let Some(load_status) = load_status {
                let (resume, released) = mpsc::channel();
                load_status.send(LoadStatus::Waiting(resume)).unwrap();
                let _ = released.recv();
            }
        }
        self.inner.with_lock(scope, callback)
    }
}

fn while_load_waits<T>(
    manager: &SettingsManager,
    storage: &PausedSettingsStorage,
    refresh: impl FnOnce(&SettingsManager) + Send,
    while_waiting: impl FnOnce(&SettingsManager) -> T,
) -> T {
    let (load_status, status) = mpsc::channel();
    *storage.load_status.lock().unwrap() = Some(load_status.clone());
    thread::scope(|threads| {
        let refresh = threads.spawn(move || {
            refresh(manager);
            let _ = load_status.send(LoadStatus::Finished);
        });
        let LoadStatus::Waiting(resume) = status.recv().unwrap() else {
            panic!("expected a storage read");
        };
        let observed = while_waiting(manager);
        resume.send(()).unwrap();
        refresh.join().unwrap();
        observed
    })
}

fn read_unblocked_settings(manager: &SettingsManager) -> Settings {
    // Fail immediately if the getter would deadlock against the paused load.
    let probe = manager.shared.state.try_read();
    assert!(probe.is_ok(), "settings state is locked during storage I/O");
    drop(probe);
    manager.get_settings()
}

#[test]
fn reload_keeps_settings_readable_while_waiting_for_storage() {
    let storage = Arc::new(PausedSettingsStorage::new(SettingsScope::Global));
    storage.set_contents(SettingsScope::Global, r#"{"theme":"old"}"#);
    let manager = SettingsManager::from_storage(storage.clone());
    storage.set_contents(SettingsScope::Global, r#"{"theme":"new"}"#);

    let during = while_load_waits(
        &manager,
        &storage,
        |manager| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(manager.reload());
        },
        read_unblocked_settings,
    );
    assert_eq!(during.theme.as_deref(), Some("old"));
    assert_eq!(manager.get_settings().theme.as_deref(), Some("new"));
}

#[test]
fn set_project_trusted_keeps_settings_readable_while_waiting_for_storage() {
    let storage = Arc::new(PausedSettingsStorage::new(SettingsScope::Project));
    storage.set_contents(SettingsScope::Global, r#"{"theme":"user"}"#);
    storage.set_contents(SettingsScope::Project, r#"{"theme":"project"}"#);
    let manager = SettingsManager::from_storage_with_options(
        storage.clone(),
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );

    let during = while_load_waits(
        &manager,
        &storage,
        |manager| manager.set_project_trusted(true),
        read_unblocked_settings,
    );
    assert_eq!(during.theme.as_deref(), Some("user"));
    assert_eq!(manager.get_settings().theme.as_deref(), Some("project"));
}

#[test]
fn revoking_project_trust_discards_a_pending_grant() {
    let storage = Arc::new(PausedSettingsStorage::new(SettingsScope::Project));
    storage.set_contents(SettingsScope::Project, r#"{"theme":"project"}"#);
    let manager = SettingsManager::from_storage_with_options(
        storage.clone(),
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );

    while_load_waits(
        &manager,
        &storage,
        |manager| manager.set_project_trusted(true),
        |manager| {
            assert!(manager.shared.state.try_write().is_ok());
            manager.set_project_trusted(false);
        },
    );
    assert!(!manager.is_project_trusted());
    assert_ne!(
        manager.resolved().origin("theme"),
        Some(ConfigLayerSource::Project)
    );
}
