//! Translate individual ledger entries into typed file, symbol and execution edges.

use super::*;

pub(super) fn edges_from_provenance_record(
    record: &FileProvenanceRecord,
    space_id: &str,
    observed_rev: Option<u64>,
    mapped_symbols: &[FileSymbol],
) -> Vec<RelationEdge> {
    let mut edges = Vec::new();
    let source = map_provenance_source(record.relation_source());
    let target = target_node_for_record(record);
    let range = first_hunk_symbol_range(&record.hunks);
    let file_revision = record.after_sha256.as_ref().map(|sha| FileRevision {
        content_sha256: sha.clone(),
        byte_len: 0,
        mtime_ns: None,
        workspace_revision: observed_rev,
    });

    let actor_node = actor_for_record(record, space_id);
    let primary_kind = if record.kind == FileChangeKind::Read {
        RelationKind::References
    } else {
        RelationKind::FileMutation
    };

    let mut primary = RelationEdge::new(actor_node.clone(), target.clone(), primary_kind, source);
    primary.file_revision = file_revision.clone();
    primary.observed_workspace_revision = observed_rev;
    primary.notes = record.reason_summary.clone().or_else(|| {
        Some(format!(
            "{}:{}",
            record.source.as_str(),
            record.kind.as_str()
        ))
    });
    primary.evidence_ref = record.evidence_id.clone();
    primary.range = range.clone();
    edges.push(primary);

    // Emit symbol-targeted provenance edges when recorded hunks deterministically map to AST symbols.
    for sym in mapped_symbols {
        let mut sym_edge = RelationEdge::new(
            actor_node.clone(),
            RelationNodeRef::Symbol {
                id: sym.id.clone(),
                kind: Some(sym.kind),
                line: Some(sym.range.start_line),
            },
            primary_kind,
            source,
        );
        sym_edge.file_revision = file_revision.clone();
        sym_edge.observed_workspace_revision = observed_rev;
        sym_edge.notes = Some("provenance_hunk_symbol_mapping".to_owned());
        sym_edge.evidence_ref = record.evidence_id.clone();
        sym_edge.range = range.clone();
        edges.push(sym_edge);
    }

    for (kind, id, relation, relation_source) in [
        (
            "tool_call",
            &record.tool_call_id,
            RelationKind::ToolCall,
            source,
        ),
        ("work", &record.work_uid, primary_kind, source),
        (
            "decision",
            &record.decision_id,
            RelationKind::Decision,
            RelationSource::Recorded,
        ),
        (
            "evidence",
            &record.evidence_id,
            RelationKind::AcceptanceEvidence,
            RelationSource::Recorded,
        ),
        (
            "worktree",
            &record.worktree_id,
            RelationKind::FileMutation,
            RelationSource::Recorded,
        ),
    ] {
        let Some(id) = id else {
            continue;
        };
        let mut edge = RelationEdge::new(
            RelationNodeRef::Entity {
                entity_type: kind.to_owned(),
                id: id.clone(),
            },
            target.clone(),
            relation,
            relation_source,
        );
        edge.file_revision = file_revision.clone();
        edge.observed_workspace_revision = observed_rev;
        edge.range = range.clone();
        if kind == "tool_call" {
            edge.notes = record.tool_name.clone();
        }
        if kind == "evidence" {
            edge.evidence_ref = Some(id.clone());
        }
        edges.push(edge);
    }
    edges
}

fn target_node_for_record(record: &FileProvenanceRecord) -> RelationNodeRef {
    if let Some((start_line, end_line)) = merged_hunk_bounds(&record.hunks) {
        RelationNodeRef::FileLineRange {
            path: record.path.clone(),
            start_line,
            end_line,
        }
    } else {
        RelationNodeRef::File {
            path: record.path.clone(),
        }
    }
}

fn merged_hunk_bounds(hunks: &[ProvenanceHunk]) -> Option<(u32, u32)> {
    let mut lo = u32::MAX;
    let mut hi = 0u32;
    for hunk in hunks {
        let (start, end) = hunk.new_line_range();
        lo = lo.min(start);
        hi = hi.max(end);
    }
    (lo <= hi && hi > 0).then_some((lo, hi))
}

fn first_hunk_symbol_range(hunks: &[ProvenanceHunk]) -> Option<SymbolRange> {
    let (start_line, end_line) = merged_hunk_bounds(hunks)?;
    Some(line_symbol_range(start_line, end_line))
}

pub(super) fn line_symbol_range(start_line: u32, end_line: u32) -> SymbolRange {
    SymbolRange {
        start_line,
        start_column: 1,
        end_line,
        end_column: 1,
        start_byte: 0,
        end_byte: 0,
    }
}

fn actor_for_record(record: &FileProvenanceRecord, space_id: &str) -> RelationNodeRef {
    match record.source {
        AttributionSource::UnknownConcurrent => RelationNodeRef::Entity {
            entity_type: "actor".to_owned(),
            id: "unknown_concurrent".to_owned(),
        },
        AttributionSource::ExternalEditor => RelationNodeRef::Entity {
            entity_type: "external_editor".to_owned(),
            id: space_id.to_owned(),
        },
        AttributionSource::RecordedTool | AttributionSource::IsolatedWorktreeDelta => {
            if let Some(agent_id) = &record.agent_id {
                RelationNodeRef::Entity {
                    entity_type: "agent".to_owned(),
                    id: agent_id.clone(),
                }
            } else if let Some(session_id) = &record.session_id {
                RelationNodeRef::Entity {
                    entity_type: "session".to_owned(),
                    id: session_id.clone(),
                }
            } else {
                RelationNodeRef::Entity {
                    entity_type: "workspace".to_owned(),
                    id: space_id.to_owned(),
                }
            }
        }
    }
}
