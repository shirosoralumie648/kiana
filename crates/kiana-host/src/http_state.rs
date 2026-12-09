//! Persistent HTTP space state, session journal repair, and workspace session lookup.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use kiana_server::event_feed::EventFeed;
use kiana_session::subagent::result::sha256_hex;
use kiana_session_core::session_manager::{NewSessionOptions, SessionManager, create_session_id};
use kiana_session_core::session_writer_lease::SessionWriterLease;

pub(super) struct State {
    #[cfg(test)]
    pub(super) session_id: String,
    pub(super) session_path: PathBuf,
    pub(super) feed: EventFeed,
    // Only one HTTP host may allocate sequences for this journal at a time.
    _journal_lease: SessionWriterLease,
}

impl State {
    pub(super) fn open(agent_dir: &Path, cwd: &Path) -> io::Result<Self> {
        let (cwd_str, dir) = state_dir(agent_dir, cwd)?;
        fs::create_dir_all(&dir)?;
        let journal = dir.join("events.jsonl");
        let lease = SessionWriterLease::acquire(&journal).map_err(io::Error::other)?;
        let session_id = load_session_id(&dir)?;
        let session_path = prepare_session_file(&dir, cwd_str, &session_id)?;
        match crate::sys::create_session_file(&journal) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let mut file = File::options().read(true).write(true).open(&journal)?;
        repair_journal_tail(&mut file)?;
        file.sync_all()?;
        #[cfg(unix)]
        File::open(&dir)?.sync_all()?;
        Ok(Self {
            #[cfg(test)]
            session_id,
            session_path,
            feed: EventFeed::with_log(journal),
            _journal_lease: lease,
        })
    }
}

pub(super) fn prepare_space_session(agent_dir: &Path, cwd: &Path) -> io::Result<PathBuf> {
    let (cwd_str, dir) = state_dir(agent_dir, cwd)?;
    fs::create_dir_all(&dir)?;
    let path = dir.join("session.jsonl");
    let _lease = SessionWriterLease::acquire(&path).map_err(io::Error::other)?;
    let session_id = load_session_id(&dir)?;
    let prepared = prepare_session_file(&dir, cwd_str, &session_id)?;
    #[cfg(unix)]
    File::open(&dir)?.sync_all()?;
    Ok(prepared)
}

fn state_dir<'a>(agent_dir: &Path, cwd: &'a Path) -> io::Result<(&'a str, PathBuf)> {
    let cwd = cwd
        .to_str()
        .ok_or_else(|| io::Error::other("workspace path must be UTF-8"))?;
    let dir = agent_dir
        .join("http-daemon")
        .join(sha256_hex(cwd.as_bytes()));
    Ok((cwd, dir))
}

fn prepare_session_file(dir: &Path, cwd: &str, session_id: &str) -> io::Result<PathBuf> {
    let path = dir.join("session.jsonl");
    match crate::sys::create_session_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let mut file = File::options().read(true).write(true).open(&path)?;
    repair_journal_tail(&mut file)?;
    if file.metadata()?.len() == 0 {
        let seed = SessionManager::in_memory(
            cwd,
            Some(NewSessionOptions {
                id: Some(session_id.to_owned()),
                ..NewSessionOptions::default()
            }),
            None,
        )
        .map_err(io::Error::other)?;
        let header = seed
            .get_header()
            .ok_or_else(|| io::Error::other("missing generated session header"))?;
        let line = kiana_json::js_object::stringify(
            &serde_json::to_value(header).map_err(io::Error::other)?,
        );
        file.seek(SeekFrom::Start(0))?;
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
    }
    file.sync_all()?;
    Ok(path)
}

fn load_session_id(dir: &Path) -> io::Result<String> {
    let path = dir.join("session-id");
    match fs::read_to_string(&path) {
        Ok(id) => return Ok(id.trim_end().to_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let id = create_session_id();
    let temporary = dir.join(".session-id.tmp");
    let mut file = File::create(&temporary)?;
    writeln!(file, "{id}")?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, path)?;
    Ok(id)
}

// A killed writer may leave an unfinished line. Discard it before appending
// again so it cannot hide the next complete event from the replay reader.
fn repair_journal_tail(file: &mut File) -> io::Result<()> {
    let length = file.metadata()?.len();
    let mut end = length;
    let mut buffer = [0; 4096];
    while end > 0 {
        let start = end.saturating_sub(buffer.len() as u64);
        let bytes = &mut buffer[..(end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(bytes)?;
        if let Some(index) = bytes.iter().rposition(|&byte| byte == b'\n') {
            end = start + index as u64 + 1;
            break;
        }
        end = start;
    }
    if end < length {
        file.set_len(end)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_server::event_feed::EventChannel;

    #[test]
    fn reopening_restores_identity_and_replay_after_a_torn_tail() {
        let agent = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let state = State::open(agent.path(), workspace.path()).unwrap();
        let session_id = state.session_id.clone();
        let session_path = state.session_path.clone();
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

        let state = State::open(agent.path(), workspace.path()).unwrap();
        assert_eq!(state.session_id, session_id);
        assert_eq!(state.session_path, session_path);
        let reopened = SessionManager::open(
            state.session_path.to_str().unwrap(),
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

        let state = State::open(agent.path(), workspace.path()).unwrap();
        assert_eq!(state.feed.latest_page(1).events[0].json(), third.json());
        let other = State::open(agent.path(), agent.path()).unwrap();
        assert_ne!(other.session_id, session_id);
        assert_eq!(other.feed.next_seq(), 1);
    }
}
