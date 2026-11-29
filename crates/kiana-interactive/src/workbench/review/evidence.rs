use std::path::{Component, Path};

use kiana_session::subagent::result::sha256_hex;
use kiana_session_core::work_protocol::{
    WireState,
    envelope::Request,
    errors::ErrorCode,
    hello::Limits,
    partitions::{
        EvidenceHandle, EvidencePreviewParams, EvidenceStatus, EvidenceVerdict, PreviewRequest,
        ReadParams,
    },
};
use kiana_tui::keys::matches_key;

use super::{line, request, state, text};

pub const OPEN_KEY: &str = "f7";
pub const PREVIEW_BYTES: usize = 4 * 1024;
pub const EXPANDED_BYTES: usize = 64 * 1024;
pub const PAGE_BYTES: usize = 32 * 1024;

pub struct EvidenceViewer<'a> {
    pub handle: &'a EvidenceHandle,
    pub relative_path: Option<&'a str>,
    pub sha256: Option<&'a str>,
    pub manifest_ref: Option<&'a str>,
    pub capture_status: Option<&'a str>,
    pub legacy: bool,
    pub limits: &'a Limits,
}

impl EvidenceViewer<'_> {
    pub fn opens_on(key: &str) -> bool {
        matches_key(key, OPEN_KEY)
    }

    pub fn render_header(&self) -> String {
        let status = state(&self.handle.status, EvidenceStatus::as_str);
        let readable = self.is_readable();
        let verdict = if self.legacy || !readable {
            "Unverifiable"
        } else {
            state(&self.handle.verdict, EvidenceVerdict::as_str)
        };
        let path = self
            .relative_path
            .and_then(display_relative_path)
            .unwrap_or_else(|| "Unavailable".into());
        let digest = self
            .digest()
            .map(|digest| digest[..12].to_ascii_lowercase())
            .unwrap_or_else(|| "Unavailable".into());
        let manifest = self
            .manifest_ref
            .map(line)
            .unwrap_or_else(|| "Unavailable".into());
        let capture = self
            .capture_status
            .map(line)
            .unwrap_or_else(|| "Unknown".into());
        let mut heading = format!(
            "Evidence · Read-only\nevidence_id: {}\nstatus: {status}\nverdict: {verdict}\n\
             path: {path}\nsha256 prefix: {digest}\nmanifest_ref: {manifest}\nCaptureStatus: {capture}\n\
             observed_version: {}\nsource_version: {}",
            line(&self.handle.evidence_id),
            line(&self.handle.observed_version),
            line(&self.handle.source_version),
        );
        if self.legacy {
            heading.push_str("\nLegacy evidence · Unverifiable");
        }
        if matches!(status, "Missing" | "Stale") {
            heading.push_str("\nRefresh or recapture this evidence.");
        }
        heading
    }

    /// Use the server cursor for subsequent read-only text pages.
    pub fn preview_request(
        &self,
        id: &str,
        work_uid: &str,
        page: ReadParams,
    ) -> Result<Request, ErrorCode> {
        if !self.is_readable()
            || self.legacy
            || work_uid.trim().is_empty()
            || self.handle.evidence_id.trim().is_empty()
        {
            return Err(ErrorCode::InvalidParams);
        }
        if page
            .cursor
            .as_ref()
            .is_some_and(|cursor| cursor.trim().is_empty())
        {
            return Err(ErrorCode::InvalidParams);
        }
        let has_cursor = page.cursor.is_some();
        let max_bytes = if has_cursor {
            self.page_bytes()
        } else {
            self.preview_bytes()
        };
        let view = PreviewRequest::Text {
            max_bytes: max_bytes as u32,
        };
        view.validate(has_cursor)?;
        request(
            id,
            "evidence.preview",
            &EvidencePreviewParams {
                work_uid: work_uid.into(),
                evidence_id: self.handle.evidence_id.clone(),
                view,
                page,
            },
        )
    }

    /// Verify the capture against its manifest before exposing any content.
    /// This view consumes supplied bytes and never opens a path.
    pub fn open_capture(&self, bytes: &[u8]) -> Result<EvidenceCaptureView, ErrorCode> {
        if !self.is_readable() || self.legacy {
            return Err(ErrorCode::NotFound);
        }
        let expected = self.digest().ok_or(ErrorCode::InvalidParams)?;
        if !sha256_hex(bytes).eq_ignore_ascii_case(expected) {
            return Err(ErrorCode::Conflict);
        }
        let expanded = self.expanded_bytes();
        let mut end = bytes.len().min(expanded);
        if end < bytes.len()
            && let Err(error) = std::str::from_utf8(&bytes[..end])
            && error.error_len().is_none()
        {
            end = error.valid_up_to();
        }
        let sanitized = text(&String::from_utf8_lossy(&bytes[..end]));
        let limit = sanitized.floor_char_boundary(expanded.min(sanitized.len()));
        let truncated = end < bytes.len() || limit < sanitized.len();
        Ok(EvidenceCaptureView {
            content: sanitized[..limit].into(),
            preview_bytes: self.preview_bytes(),
            page_bytes: self.page_bytes(),
            truncated,
        })
    }

    fn digest(&self) -> Option<&str> {
        let digest = self.sha256?;
        let digest = digest.strip_prefix("sha256:").unwrap_or(digest);
        (digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then_some(digest)
    }

    fn is_readable(&self) -> bool {
        matches!(
            self.handle.status,
            WireState::Known(EvidenceStatus::Available | EvidenceStatus::Moved)
        )
    }

    fn preview_bytes(&self) -> usize {
        self.limits
            .preview
            .text
            .min(PREVIEW_BYTES)
            .min(self.expanded_bytes())
    }

    fn expanded_bytes(&self) -> usize {
        self.limits.preview.page.min(EXPANDED_BYTES)
    }

    fn page_bytes(&self) -> usize {
        self.expanded_bytes().min(PAGE_BYTES)
    }
}

/// Content of the verified capture up to the negotiated expanded-view limit.
pub struct EvidenceCaptureView {
    content: String,
    preview_bytes: usize,
    page_bytes: usize,
    pub truncated: bool,
}

pub struct EvidencePage<'a> {
    pub content: &'a str,
    pub next_offset: Option<usize>,
}

impl EvidenceCaptureView {
    pub fn preview(&self) -> &str {
        let end = self
            .content
            .floor_char_boundary(self.preview_bytes.min(self.content.len()));
        &self.content[..end]
    }

    pub fn expanded(&self) -> &str {
        &self.content
    }

    pub fn page(&self, offset: usize) -> Option<EvidencePage<'_>> {
        if offset >= self.content.len() || !self.content.is_char_boundary(offset) {
            return None;
        }
        let end = self.content.floor_char_boundary(
            offset
                .saturating_add(self.page_bytes)
                .min(self.content.len()),
        );
        (end > offset).then(|| EvidencePage {
            content: &self.content[offset..end],
            next_offset: (end < self.content.len()).then_some(end),
        })
    }
}

fn display_relative_path(path: &str) -> Option<String> {
    let display = line(path);
    let trimmed = display.trim();
    let path = Path::new(trimmed);
    if trimmed.is_empty()
        || trimmed.contains(['\\', ':'])
        || trimmed.split('/').any(|part| part == "." || part == "..")
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return None;
    }
    Some(trimmed.into())
}
