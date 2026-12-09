//! The host's inherited stdio, signals, file identity, and process containment.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufRead, Read};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;

use crate::logging::Diagnostics;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

pub(crate) use platform::{
    ProcessGroup, ShutdownSignals, create_session_file, same_file, workspace_path,
};

const CONSOLE_DRAIN: Duration = Duration::from_millis(100);
const MAX_CONSOLE_LINE: u64 = 64 * 1024;

pub(crate) fn stdin() -> io::Result<File> {
    platform::duplicate(platform::STDIN)
}

pub(crate) fn stdout() -> io::Result<File> {
    platform::duplicate(platform::STDOUT)
}

pub(crate) fn stderr() -> io::Result<File> {
    platform::duplicate(platform::STDERR)
}

pub(crate) fn random_token() -> io::Result<String> {
    let mut bytes = [0; 32];
    platform::fill_random(&mut bytes)?;
    let mut token = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        write!(token, "{byte:02x}").expect("writing to String succeeds");
    }
    Ok(token)
}

pub(crate) struct Console {
    redirect: Option<platform::ConsoleRedirect>,
    drained: oneshot::Receiver<()>,
}

impl Drop for Console {
    fn drop(&mut self) {
        drop(self.redirect.take());
        let deadline = std::time::Instant::now() + CONSOLE_DRAIN;
        while matches!(
            self.drained.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ) && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

pub(crate) fn redirect_console(diagnostics: &Arc<Diagnostics>) -> io::Result<Console> {
    let (reader, writer) = io::pipe()?;
    let diagnostics = Arc::clone(diagnostics);
    let (done, drained) = oneshot::channel();
    std::thread::Builder::new()
        .name("host-console".into())
        .spawn(move || {
            let mut reader = io::BufReader::new(reader);
            copy_console(&mut reader, &diagnostics);
            let _ = done.send(());
        })?;
    Ok(Console {
        redirect: Some(platform::ConsoleRedirect::new(writer)?),
        drained,
    })
}

fn copy_console(reader: &mut impl BufRead, diagnostics: &Diagnostics) {
    let mut line = Vec::new();
    while let Ok(len) = reader
        .by_ref()
        .take(MAX_CONSOLE_LINE)
        .read_until(b'\n', &mut line)
    {
        if len == 0 {
            break;
        }
        if (len as u64) < MAX_CONSOLE_LINE || line.ends_with(b"\n") {
            diagnostics.write(&String::from_utf8_lossy(&line));
        } else {
            diagnostics.write("oversized console record discarded");
            if reader.skip_until(b'\n').is_err() {
                break;
            }
        }
        line.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_tokens_have_256_bits_encoded_as_lowercase_hex() {
        let first = random_token().unwrap();
        let second = random_token().unwrap();
        for token in [&first, &second] {
            assert_eq!(token.len(), 64);
            assert!(
                token
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            );
        }
        assert_ne!(first, second);
    }

    #[test]
    fn file_identity_recognizes_hard_links() {
        let directory = tempfile::tempdir().unwrap();
        let session = directory.path().join("session.jsonl");
        create_session_file(&session).unwrap();
        let alias = directory.path().join("alias.log");
        std::fs::hard_link(&session, &alias).unwrap();
        assert!(same_file(&session, &alias));
        assert!(!same_file(&session, &directory.path().join("missing")));
    }
}
