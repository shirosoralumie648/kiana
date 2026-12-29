//! Bounded diagnostics for read-only Git status.

use std::io::Read;
use std::process::{Command, Stdio};

use super::{IdeError, MAX_GIT_OUTPUT, git_failed, read_output};

pub(super) fn git_output_with_diagnostics(
    command: &mut Command,
) -> Result<(Vec<u8>, bool), IdeError> {
    let mut child = command
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| git_failed())?;
    let stderr = child.stderr.take().expect("Git stderr is piped");
    std::thread::scope(|scope| {
        let diagnostic = scope.spawn(move || {
            let mut bytes = Vec::new();
            stderr
                .take(MAX_GIT_OUTPUT + 1)
                .read_to_end(&mut bytes)
                .map(|_| !bytes.is_empty())
        });
        let output = read_output(&mut child)?;
        let diagnostic = diagnostic
            .join()
            .map_err(|_| git_failed())?
            .map_err(|_| git_failed())?;
        Ok((output, diagnostic))
    })
}
