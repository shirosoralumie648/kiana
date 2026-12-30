//! Turn-scoped, read-only excerpts from the PM's workspace.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub use crate::confined_fs::{PeekError, WorkspaceRoot};
use crate::subagent::result::sha256_hex;

pub const MAX_PEEK_SOURCE_LINES: usize = 100;
/// Absolute read bound for locating source lines, including skipped lines.
pub const MAX_PEEK_SOURCE_SCAN_BYTES: usize = 8 * 1024 * 1024;

/// Maximum number of source and artifact excerpts combined in one turn.
pub const MAX_PEEKS_PER_TURN: usize = 2;
/// Maximum number of bytes returned by one artifact peek.
pub const MAX_PEEK_BYTES: usize = 4 * 1024;
const MAX_ARTIFACT_ID_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePeek {
    pub text: String,
    pub start_line: usize,
    /// Last line with returned bytes, or `None` for an empty excerpt.
    pub end_line: Option<usize>,
    /// The line range, excerpt size, or line scan hit a hard limit.
    pub truncated: bool,
}

/// Bounded artifact excerpt and its evidence receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactPeek {
    pub bytes: Vec<u8>,
    pub receipt: PeekReceipt,
    /// More bytes exist after this segment.
    pub truncated: bool,
}

/// Source path and range metadata for an artifact peek.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeekReceipt {
    pub artifact_id: String,
    pub path: PathBuf,
    pub offset: u64,
    pub length: usize,
    /// SHA-256 of the artifact identity, relative path, offset, and returned bytes.
    pub sha256: String,
}

impl PeekReceipt {
    /// Computes an evidence digest for the supplied excerpt bytes.
    pub fn digest(&self, bytes: &[u8]) -> String {
        let mut input = b"kiana.pm-v2.peek-artifact.v1\0".to_vec();
        for field in [
            self.artifact_id.as_bytes(),
            self.path.as_os_str().as_encoded_bytes(),
        ] {
            input.extend_from_slice(&(field.len() as u64).to_be_bytes());
            input.extend_from_slice(field);
        }
        input.extend_from_slice(&self.offset.to_be_bytes());
        input.extend_from_slice(bytes);
        sha256_hex(&input)
    }
}

/// Create one instance per PM turn. Rejected calls count toward its quota.
#[derive(Debug)]
pub struct PeekTurn {
    root: WorkspaceRoot,
    remaining: usize,
}

impl PeekTurn {
    pub fn new(workspace_root: impl AsRef<Path>) -> Result<Self, PeekError> {
        Ok(Self {
            root: WorkspaceRoot::open(workspace_root.as_ref())?,
            remaining: MAX_PEEKS_PER_TURN,
        })
    }

    /// Return an excerpt from a one-based inclusive range in a UTF-8 source file.
    pub fn peek_source(
        &mut self,
        path: impl AsRef<Path>,
        start_line: usize,
        end_line: usize,
    ) -> Result<SourcePeek, PeekError> {
        let call = self.begin_peek()?;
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
        let call = self.begin_peek()?;
        if artifact_id.len() > MAX_ARTIFACT_ID_BYTES
            || artifact_id.trim().is_empty()
            || artifact_id.chars().any(char::is_control)
        {
            return Err(PeekError::InvalidArtifactId);
        }
        if limit == 0 {
            return Err(PeekError::InvalidArtifactLimit);
        }
        let (path, mut file) = call.open_file(path.as_ref())?;
        let limit = limit.min(MAX_PEEK_BYTES);
        let mut bytes = Vec::new();
        if offset < file.metadata()?.len() {
            file.seek(SeekFrom::Start(offset))?;
            file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        }
        let truncated = bytes.len() > limit;
        bytes.truncate(limit);
        let mut receipt = PeekReceipt {
            artifact_id: artifact_id.to_owned(),
            path,
            offset,
            length: bytes.len(),
            sha256: String::new(),
        };
        receipt.sha256 = receipt.digest(&bytes);
        Ok(ArtifactPeek {
            bytes,
            receipt,
            truncated,
        })
    }

    /// Reserve one read before validating the requested excerpt.
    pub fn begin_peek(&mut self) -> Result<PeekCall<'_>, PeekError> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(PeekError::TurnLimitReached)?;
        Ok(PeekCall(&self.root))
    }
}

/// A single quota-charged read from a workspace.
pub struct PeekCall<'a>(&'a WorkspaceRoot);

impl PeekCall<'_> {
    /// Open a regular workspace file using the same confinement as artifact peeks.
    pub fn open_file(self, path: &Path) -> Result<(PathBuf, File), PeekError> {
        self.0.open_file(path)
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
