//! Turn-scoped, read-only excerpts from the PM's workspace.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use thiserror::Error;

use kiana_session::work_pm_v2::peek::{PeekError as RuntimeError, PeekTurn as ArtifactTurn};

pub use kiana_session::work_pm_v2::peek::{
    ArtifactPeek, MAX_PEEK_BYTES, MAX_PEEKS_PER_TURN, PeekReceipt,
};

pub const MAX_PEEK_SOURCE_LINES: usize = 100;
/// Absolute read bound for locating source lines, including skipped lines.
pub const MAX_PEEK_SOURCE_SCAN_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum PeekError {
    #[error("peek requires a file path confined to the workspace: {0}")]
    UnsafePath(PathBuf),
    #[error("peek requires a regular file: {0}")]
    NotRegularFile(PathBuf),
    #[error("source lines must form a one-based inclusive range")]
    InvalidLineRange,
    #[error("artifact ID must be nonblank, at most 256 bytes, and free of control characters")]
    InvalidArtifactId,
    #[error("artifact byte limit must be positive")]
    InvalidArtifactLimit,
    #[error("source excerpt contains invalid UTF-8")]
    NonUtf8Source,
    #[error("peek limit reached for this turn; delegate further inspection to a Scout")]
    TurnLimitReached,
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePeek {
    pub text: String,
    pub start_line: usize,
    /// Last line with returned bytes, or `None` for an empty excerpt.
    pub end_line: Option<usize>,
    /// The line range, excerpt size, or line scan hit a hard limit.
    pub truncated: bool,
}

/// Recompute the digest of an artifact segment in an offline evaluation.
pub trait VerifyPeekReceipt {
    fn verify(&self, bytes: &[u8]) -> bool;
}

impl VerifyPeekReceipt for PeekReceipt {
    fn verify(&self, bytes: &[u8]) -> bool {
        self.length == bytes.len()
            && bytes.len() <= MAX_PEEK_BYTES
            && self.sha256 == self.digest(bytes)
    }
}

impl From<RuntimeError> for PeekError {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::UnsafePath(path) => Self::UnsafePath(path),
            RuntimeError::NotRegularFile(path) => Self::NotRegularFile(path),
            RuntimeError::InvalidArtifactId => Self::InvalidArtifactId,
            RuntimeError::InvalidArtifactLimit => Self::InvalidArtifactLimit,
            RuntimeError::TurnLimitReached => Self::TurnLimitReached,
            RuntimeError::Io(error) => Self::Io(error),
        }
    }
}

/// Create one instance per PM turn. Both tools share its quota, and rejected
/// calls count toward the quota.
#[derive(Debug)]
pub struct PeekTurn(ArtifactTurn);

impl PeekTurn {
    pub fn new(workspace_root: impl AsRef<Path>) -> Result<Self, PeekError> {
        Ok(Self(ArtifactTurn::new(workspace_root)?))
    }

    /// Return an excerpt from a one-based inclusive range in a UTF-8 source file.
    pub fn peek_source(
        &mut self,
        path: impl AsRef<Path>,
        start_line: usize,
        end_line: usize,
    ) -> Result<SourcePeek, PeekError> {
        let call = self.0.begin_peek()?;
        if start_line == 0 || start_line > end_line {
            return Err(PeekError::InvalidLineRange);
        }
        let (_, file) = call.open_file(path.as_ref())?;
        let last_line = end_line.min(start_line.saturating_add(MAX_PEEK_SOURCE_LINES - 1));
        let (mut bytes, limited) = read_source(file, start_line, last_line)?;
        if let Err(error) = std::str::from_utf8(&bytes) {
            if !limited || error.error_len().is_some() {
                return Err(PeekError::NonUtf8Source);
            }
            bytes.truncate(error.valid_up_to());
        }
        let text = String::from_utf8(bytes).map_err(|_| PeekError::NonUtf8Source)?;
        let end = text.lines().count().checked_sub(1).map(|n| start_line + n);
        Ok(SourcePeek {
            text,
            start_line,
            end_line: end,
            truncated: limited || last_line < end_line,
        })
    }

    /// Read one bounded byte segment. The host resolves the artifact ID and
    /// corresponding workspace-relative path from its ledger before calling.
    pub fn peek_artifact(
        &mut self,
        artifact_id: &str,
        path: impl AsRef<Path>,
        offset: u64,
        limit: usize,
    ) -> Result<ArtifactPeek, PeekError> {
        Ok(self.0.peek_artifact(artifact_id, path, offset, limit)?)
    }
}

fn read_source(file: File, start: usize, end: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut reader = BufReader::new(file.take(MAX_PEEK_SOURCE_SCAN_BYTES as u64 + 1));
    let mut output = Vec::new();
    let mut line = 1;
    let mut scanned = 0;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok((output, false));
        }
        let chunk_len = chunk.len().min(MAX_PEEK_SOURCE_SCAN_BYTES - scanned);
        if chunk_len == 0 {
            return Ok((output, true));
        }
        for &byte in &chunk[..chunk_len] {
            if line >= start {
                if output.len() == MAX_PEEK_BYTES {
                    return Ok((output, true));
                }
                output.push(byte);
            }
            if byte == b'\n' {
                if line == end {
                    return Ok((output, false));
                }
                line += 1;
            }
        }
        reader.consume(chunk_len);
        scanned += chunk_len;
    }
}
