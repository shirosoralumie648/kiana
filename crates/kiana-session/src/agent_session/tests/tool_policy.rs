use super::super::tool_policy::observed_black_box_changes;
use crate::provenance::{
    AttributionSource, FileChangeKind, FileProvenanceRecord, ProvenanceContext,
};

#[test]
fn observed_black_box_changes_only_accept_recorded_tool_attribution() {
    let context = ProvenanceContext::default();
    let mut recorded = FileProvenanceRecord::from_context(
        "src/a.py",
        FileChangeKind::Modify,
        AttributionSource::RecordedTool,
        &context,
    );
    recorded.before_sha256 = Some("before".into());
    let records = vec![
        recorded,
        FileProvenanceRecord::from_context(
            "other/session.py",
            FileChangeKind::Modify,
            AttributionSource::UnknownConcurrent,
            &context,
        ),
        FileProvenanceRecord::from_context(
            "notes.md",
            FileChangeKind::Create,
            AttributionSource::ExternalEditor,
            &context,
        ),
        FileProvenanceRecord::from_context(
            "src/a.py",
            FileChangeKind::Read,
            AttributionSource::RecordedTool,
            &context,
        ),
        FileProvenanceRecord::from_context(
            "src/removed.py",
            FileChangeKind::Delete,
            AttributionSource::RecordedTool,
            &context,
        ),
    ];
    let changes = observed_black_box_changes(&records);
    assert_eq!(
        changes,
        vec![
            (
                FileChangeKind::Modify,
                "src/a.py".to_string(),
                Some("before".to_string())
            ),
            (FileChangeKind::Delete, "src/removed.py".to_string(), None),
        ]
    );
}
