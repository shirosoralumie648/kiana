//! Checks session lifecycle, replay and ephemeral storage.

use super::*;
use kiana_server::event_feed::EventChannel;

#[test]
fn reopening_restores_identity_and_replay_after_a_torn_tail() {
    let _env_guard = env_lock();
    let agent = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let state = State::open_with_ephemeral(agent.path(), workspace.path(), false).unwrap();
    let session_id = state.session_id.clone();
    let SessionSource::File(path) = &state.session else {
        panic!("expected file session")
    };
    let session_path = path.clone();
    assert!(session_path.is_file());
    let opened = SessionManager::open(
        session_path.to_str().unwrap(),
        None,
        Some(workspace.path().to_str().unwrap()),
    )
    .unwrap();
    assert_eq!(opened.get_session_id(), session_id);
    drop(opened);
    let first = state
        .feed
        .publish(EventChannel::Durable, "first", &0)
        .unwrap();
    let second = state
        .feed
        .publish(EventChannel::Durable, "second", &1)
        .unwrap();
    drop(state);

    let mut torn_session = File::options().append(true).open(&session_path).unwrap();
    torn_session.write_all(b"{\"type\":\"message\",").unwrap();
    drop(torn_session);

    let journal = agent
        .path()
        .join("http-daemon")
        .join(sha256_hex(workspace.path().to_str().unwrap().as_bytes()))
        .join("events.jsonl");
    let mut file = File::options().append(true).open(journal).unwrap();
    file.write_all(b"{\"seq\":3,").unwrap();
    file.write_all(&[b' '; 4096]).unwrap();
    drop(file);

    let state = State::open_with_ephemeral(agent.path(), workspace.path(), false).unwrap();
    assert_eq!(state.session_id, session_id);
    let SessionSource::File(path) = &state.session else {
        panic!("expected file session")
    };
    assert_eq!(path, &session_path);
    let reopened = SessionManager::open(
        path.to_str().unwrap(),
        None,
        Some(workspace.path().to_str().unwrap()),
    )
    .unwrap();
    assert_eq!(reopened.get_session_id(), session_id);
    drop(reopened);
    assert_eq!(state.feed.next_seq(), second.seq() + 1);
    let replay = state.feed.subscribe(Some(first.seq())).subscription.drain();
    assert_eq!(replay.len(), 2);
    assert_eq!(replay[0].seq(), second.seq());
    assert_eq!(replay[1].json(), second.json());
    let third = state
        .feed
        .publish(EventChannel::Durable, "third", &2)
        .unwrap();
    drop(state);

    let state = State::open_with_ephemeral(agent.path(), workspace.path(), false).unwrap();
    assert_eq!(state.feed.latest_page(1).events[0].json(), third.json());
    let other = State::open_with_ephemeral(agent.path(), agent.path(), false).unwrap();
    assert_ne!(other.session_id, session_id);
    assert_eq!(other.feed.next_seq(), 1);
}

fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct ScopedEnv {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl ScopedEnv {
    fn set(key: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(key);
        // SAFETY: serialized by `env_lock()` in tests.
        unsafe { std::env::set_var(key, value) };
        Self { key, previous }
    }
}

impl Drop for ScopedEnv {
    fn drop(&mut self) {
        match &self.previous {
            // SAFETY: serialized by `env_lock()` in tests.
            Some(value) => unsafe { std::env::set_var(self.key, value) },
            // SAFETY: serialized by `env_lock()` in tests.
            None => unsafe { std::env::remove_var(self.key) },
        }
    }
}

#[test]
fn ephemeral_mode_writes_zero_files_under_agent_dir() {
    let _env_guard = env_lock();
    let _ephemeral = ScopedEnv::set("KIANA_EPHEMERAL", "1");

    let agent = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();

    assert!(is_ephemeral_active());
    let state = State::open(agent.path(), workspace.path()).unwrap();
    let SessionSource::Memory(session) = &state.session else {
        panic!("ephemeral mode must supply the runtime with an in-memory session");
    };
    assert!(!session.is_persisted());
    assert_eq!(session.get_session_id(), state.session_id);

    // Publishing events to the ephemeral feed stays strictly in memory.
    let published = state
        .feed
        .publish(EventChannel::Durable, "ephemeral.event", &1)
        .unwrap();
    assert_eq!(state.feed.latest_page(1).events[0].json(), published.json());

    // Space session preparation rejects disk creation even if called directly.
    let space_err = prepare_space_session(agent.path(), workspace.path())
        .expect_err("ephemeral mode must forbid creating space session files");
    assert_eq!(space_err.kind(), io::ErrorKind::Unsupported);

    // Zero files or directories may exist under agent_dir.
    let entries: Vec<_> = fs::read_dir(agent.path())
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(
        entries.is_empty(),
        "ephemeral mode must write zero files under agent_dir, found: {entries:?}"
    );
}
