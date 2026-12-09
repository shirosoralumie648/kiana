use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_config::auth::keyring::{KeyringBackend, KeyringError, KeyringKey};

#[derive(Clone, Copy)]
enum CrashPoint {
    BeforeWrite,
    AfterWrite,
}

pub struct DirectoryKeyring {
    root: PathBuf,
    crash: Option<CrashPoint>,
    reads: AtomicUsize,
    writes: AtomicUsize,
    unavailable: AtomicBool,
    pub locked: AtomicBool,
    failure: Mutex<Option<KeyringError>>,
    corrupt_next_write: AtomicBool,
}

impl DirectoryKeyring {
    pub fn new(root: &Path) -> Self {
        fs::create_dir_all(root).unwrap();
        Self {
            root: root.to_owned(),
            crash: None,
            reads: AtomicUsize::new(0),
            writes: AtomicUsize::new(0),
            unavailable: AtomicBool::new(false),
            locked: AtomicBool::new(false),
            failure: Mutex::new(None),
            corrupt_next_write: AtomicBool::new(false),
        }
    }

    pub fn from_child_env() -> Self {
        let root = std::env::var_os("KIANA_TEST_KEYRING_DIR").unwrap();
        let mut backend = Self::new(Path::new(&root));
        backend.crash =
            if std::env::var("KIANA_TEST_CRASH_BEFORE_KEYRING_WRITE").as_deref() == Ok("1") {
                Some(CrashPoint::BeforeWrite)
            } else if std::env::var("KIANA_TEST_CRASH_BEFORE_DELETE").as_deref() == Ok("1") {
                Some(CrashPoint::AfterWrite)
            } else {
                None
            };
        backend
    }

    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::Relaxed)
    }

    pub fn writes(&self) -> usize {
        self.writes.load(Ordering::Relaxed)
    }

    pub fn set_unavailable(&self, unavailable: bool) {
        self.unavailable.store(unavailable, Ordering::Relaxed);
    }

    pub fn corrupt_next_write(&self) {
        self.corrupt_next_write.store(true, Ordering::Relaxed);
    }

    fn path(&self, key: &KeyringKey) -> PathBuf {
        self.root
            .join(format!("{}-{}", key.service(), key.account()))
    }

    pub fn fail_with(&self, error: KeyringError) {
        *self.failure.lock().unwrap() = Some(error);
    }

    fn ensure_available(&self) -> Result<(), KeyringError> {
        if let Some(error) = self.failure.lock().unwrap().clone() {
            return Err(error);
        }
        if self.locked.load(Ordering::Relaxed) {
            return Err(KeyringError::Locked);
        }
        if self.unavailable.load(Ordering::Relaxed) {
            return Err(KeyringError::Unavailable("backend offline".into()));
        }
        Ok(())
    }
}

fn disk_error(error: io::Error) -> KeyringError {
    KeyringError::BackendError(error.to_string())
}

#[async_trait]
impl KeyringBackend for DirectoryKeyring {
    fn name(&self) -> &str {
        "directory-keyring"
    }

    async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.ensure_available()?;
        match fs::read_to_string(self.path(key)) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(disk_error(error)),
        }
    }

    async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        self.ensure_available()?;
        if matches!(self.crash, Some(CrashPoint::BeforeWrite)) {
            std::process::abort();
        }
        let corrupt = kiana_json::js_object::stringify(&serde_json::json!({}));
        let payload = if self.corrupt_next_write.swap(false, Ordering::Relaxed) {
            &corrupt
        } else {
            payload
        };
        write_atomic(
            &self.path(key),
            payload.as_bytes(),
            AtomicWriteMode::Private,
        )
        .map_err(disk_error)?;
        if matches!(self.crash, Some(CrashPoint::AfterWrite)) {
            std::process::abort();
        }
        Ok(())
    }

    async fn delete(&self, key: &KeyringKey) -> Result<(), KeyringError> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        self.ensure_available()?;
        match fs::remove_file(self.path(key)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(disk_error(error)),
        }
    }
}
