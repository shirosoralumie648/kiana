//! Builder methods for relation edges.

use super::*;

impl RelationEdge {
    /// Constructs a new edge with mandatory [`RelationSource`] and deterministic ID.
    pub fn new(
        from: RelationNodeRef,
        to: RelationNodeRef,
        kind: RelationKind,
        source: RelationSource,
    ) -> Self {
        let id = compute_edge_id(&from, &to, kind, source);
        Self {
            id,
            from,
            to,
            kind,
            source,
            file_revision: None,
            observed_workspace_revision: None,
            stale: false,
            confidence: None,
            notes: None,
            evidence_ref: None,
            range: None,
        }
    }

    /// Attaches a content-bound file revision to this edge.
    pub fn with_file_revision(mut self, revision: FileRevision) -> Self {
        self.observed_workspace_revision = self
            .observed_workspace_revision
            .or(revision.workspace_revision);
        self.file_revision = Some(revision);
        self
    }

    /// Attaches a workspace revision observation counter.
    pub fn with_workspace_revision(mut self, revision: u64) -> Self {
        self.observed_workspace_revision = Some(revision);
        self
    }

    /// Attaches a source-site range (such as a call site or import statement span).
    pub fn with_range(mut self, range: SymbolRange) -> Self {
        self.range = Some(range);
        self
    }

    /// Attaches a bounded `0..=100` confidence percentage.
    pub fn with_confidence(mut self, confidence: u8) -> Self {
        self.confidence = Some(confidence.min(100));
        self
    }

    /// Attaches a factual provenance note.
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes = Some(note.into());
        self
    }

    /// Attaches an `ArtifactStore` reference URI.
    pub fn with_evidence_ref(mut self, uri: impl Into<String>) -> Self {
        self.evidence_ref = Some(uri.into());
        self
    }

    /// Constructs a [`RelationKind::FileMutation`] edge explicitly tagged
    /// [`RelationSource::Unknown`] for ambiguous concurrent shared-workspace writes.
    pub fn ambiguous_file_mutation(
        actor: RelationNodeRef,
        path: impl Into<String>,
        note: impl Into<String>,
    ) -> Self {
        let path = normalize_rel_path(&path.into());
        Self::new(
            actor,
            RelationNodeRef::File { path },
            RelationKind::FileMutation,
            RelationSource::Unknown,
        )
        .with_note(note)
    }

    /// Deduplication key capturing semantic identity `(from, to, kind, source)`.
    pub(crate) fn dedup_key(&self) -> (String, String, RelationKind, RelationSource) {
        (
            self.from.identity_key(),
            self.to.identity_key(),
            self.kind,
            self.source,
        )
    }
}
