use kiana_interactive::workbench::review;

use kiana_session::subagent::result::sha256_hex;
use kiana_session_core::work_protocol::{
    errors::ErrorCode,
    hello::Limits,
    partitions::{
        EvidenceHandle, EvidencePreviewParams, EvidenceStatus, EvidenceVerdict, PreviewRequest,
        ReadParams,
    },
};
use review::evidence::{EXPANDED_BYTES, EvidenceViewer, PAGE_BYTES, PREVIEW_BYTES};

fn handle(status: EvidenceStatus) -> EvidenceHandle {
    EvidenceHandle {
        evidence_id: "ev-7".into(),
        status: status.into(),
        observed_version: "rev-12".into(),
        source_version: "rev-11".into(),
        verdict: EvidenceVerdict::Verified.into(),
    }
}

fn viewer<'a>(
    handle: &'a EvidenceHandle,
    sha256: &'a str,
    limits: &'a Limits,
) -> EvidenceViewer<'a> {
    EvidenceViewer {
        handle,
        relative_path: Some("evidence/\x1b[31mcheck.txt\x1b[0m"),
        sha256: Some(sha256),
        manifest_ref: Some("manifest-7"),
        capture_status: Some("Captured"),
        legacy: false,
        limits,
    }
}

#[test]
fn content_addressed_and_capture_status() {
    assert!(EvidenceViewer::opens_on("\x1b[18~"));
    assert!(!EvidenceViewer::opens_on("\x1b[17~"));
    assert!(!EvidenceViewer::opens_on("\x1b[15~"));
    let handle = handle(EvidenceStatus::Available);
    let limits = Limits::default();
    let input = b"captured \x1b[31mtext\x1b[0m";
    let digest = sha256_hex(input);
    let view = viewer(&handle, &digest, &limits);
    assert_eq!(view.open_capture(input).unwrap().preview(), "captured text");
    assert!(matches!(
        view.open_capture(b"tampered"),
        Err(ErrorCode::Conflict)
    ));
    let output = view.render_header();
    assert!(output.contains(&format!("sha256 prefix: {}\n", &digest[..12])));
    assert!(!output.contains(&digest));
    insta::assert_snapshot!("capture_metadata", output);
}

#[test]
fn tier_limits_and_utf8_pages() {
    let handle = handle(EvidenceStatus::Moved);
    let limits = Limits::default();
    let input = "界".repeat(EXPANDED_BYTES);
    let digest = sha256_hex(input.as_bytes());
    let view = viewer(&handle, &digest, &limits);
    let capture = view.open_capture(input.as_bytes()).unwrap();
    assert!(capture.truncated);
    assert!(capture.preview().len() <= PREVIEW_BYTES);
    assert!(capture.preview().len() >= PREVIEW_BYTES - 3);
    assert!(capture.expanded().len() <= EXPANDED_BYTES);
    let first = capture.page(0).unwrap();
    assert!(first.content.len() <= PAGE_BYTES);
    assert!(first.content.len() >= PAGE_BYTES - 3);
    assert!(capture.page(1).is_none());
    let mut reconstructed = String::from(first.content);
    let mut cursor = first.next_offset;
    while let Some(offset) = cursor {
        let chunk = capture.page(offset).unwrap();
        reconstructed.push_str(chunk.content);
        cursor = chunk.next_offset;
    }
    assert_eq!(reconstructed, capture.expanded());
}

#[test]
fn wire_preview_is_read_only_and_bound_to_the_cursor() {
    let handle = handle(EvidenceStatus::Available);
    let limits = Limits::default();
    let view = viewer(&handle, "", &limits);
    for (cursor, max_bytes) in [(None, PREVIEW_BYTES), (Some("next"), PAGE_BYTES)] {
        let wire = view
            .preview_request(
                "rpc",
                "work-1",
                ReadParams {
                    cursor: cursor.map(str::to_owned),
                    as_of_seq: Some(12),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(wire.method, "evidence.preview");
        let request: EvidencePreviewParams = wire.decode_params().unwrap();
        assert_eq!(request.evidence_id, "ev-7");
        assert_eq!(request.page.cursor.as_deref(), cursor);
        assert_eq!(request.page.as_of_seq, Some(12));
        assert_eq!(
            request.view,
            PreviewRequest::Text {
                max_bytes: max_bytes as u32
            }
        );
    }
}

#[test]
fn missing_stale_and_legacy_are_unverifiable() {
    let limits = Limits::default();
    let digest = sha256_hex(b"file");
    for status in [EvidenceStatus::Stale, EvidenceStatus::Missing] {
        let handle = handle(status);
        let view = viewer(&handle, &digest, &limits);
        let output = view.render_header();
        assert!(output.contains(status.as_str()));
        assert!(output.contains("Unverifiable"));
        assert!(!output.contains("Verified"));
        assert!(view.open_capture(b"file").is_err());
        assert!(
            view.preview_request("rpc", "work-1", ReadParams::default())
                .is_err()
        );
    }
    let handle = handle(EvidenceStatus::Available);
    let mut view = viewer(&handle, &digest, &limits);
    view.legacy = true;
    assert!(
        view.render_header()
            .contains("Legacy evidence · Unverifiable")
    );
    assert!(view.open_capture(b"file").is_err());
}

#[test]
fn absolute_and_traversing_paths_are_never_rendered() {
    let handle = handle(EvidenceStatus::Available);
    let limits = Limits::default();
    let mut view = viewer(&handle, "", &limits);
    for input in [
        "/private/capture",
        " C:\\private\\capture",
        "\\\\server\\capture",
        "../private/capture",
        "\x1b[30m/private/capture",
        "evidence/../capture",
    ] {
        view.relative_path = Some(input);
        let output = view.render_header();
        assert!(output.contains("path: Unavailable"));
        assert!(!output.contains("private"));
    }
}
