//! Compose AST results, file touches and confirmed provenance without guessing missing edges.

use super::*;

pub(super) fn relations_snapshot(
    ide: &Ide,
    space_id: &str,
    query: Option<&str>,
) -> Result<Value, IdeError> {
    let space = trusted_space(ide, space_id, "Relations queries require a trusted Space")?;
    let path_filter = parse_optional_confined_path(&space, query)?;
    let symbol_filter = query_param(query, "symbol")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());

    let (provenance_revision, records) = read_workspace_provenance(&space.root, true);
    let touches = crate::lock_unpoisoned(&space.touches).latest_in_space(&space.id);
    let pinned_paths = space.context.selection().pins;

    let mut referenced_paths: BTreeSet<String> = BTreeSet::new();
    let mut discovery_notes = Vec::new();
    if let Some(path) = &path_filter {
        referenced_paths.insert(path.clone());
    } else {
        for record in &records {
            referenced_paths.insert(record.path.clone());
        }
        for path in touches.keys() {
            referenced_paths.insert(path.clone());
        }
        for pinned in &pinned_paths {
            referenced_paths.insert(pinned.clone());
        }
        if referenced_paths.is_empty() || symbol_filter.is_some() {
            let outcome = discovery::discover_workspace_files(&space.root, &mut referenced_paths);
            discovery_notes = outcome.notes();
        }
    }

    let (mut projection, indexed_entries) =
        current_projection(&space, path_filter.as_deref(), &referenced_paths)?;
    if !discovery_notes.is_empty() {
        projection.degraded = true;
        projection.notes.extend(discovery_notes);
    }

    let effective_workspace_revision = projection.workspace_revision.max(provenance_revision);
    let current_hashes: BTreeMap<String, String> = projection
        .files
        .iter()
        .map(|summary| {
            (
                summary.path.clone(),
                summary.revision.content_sha256.clone(),
            )
        })
        .collect();
    let current_revisions: BTreeMap<String, FileRevision> = projection
        .files
        .iter()
        .map(|summary| (summary.path.clone(), summary.revision.clone()))
        .collect();

    let mut hunk_mappings_by_key: BTreeMap<(String, u32, u32), HunkSymbolMapping> = BTreeMap::new();

    projection.workspace_revision = effective_workspace_revision;
    add_record_edges(
        &mut projection,
        &space,
        path_filter.as_deref(),
        &records,
        &indexed_entries,
        &mut hunk_mappings_by_key,
    );
    add_touch_edges(
        &mut projection,
        &space,
        path_filter.as_deref(),
        touches.iter(),
        &indexed_entries,
        &mut hunk_mappings_by_key,
        &current_revisions,
    );
    add_pins(
        &mut projection,
        &space,
        path_filter.as_deref(),
        pinned_paths.iter(),
        &current_revisions,
    );
    finish_projection(
        projection,
        &space,
        symbol_filter,
        &current_hashes,
        effective_workspace_revision,
        hunk_mappings_by_key,
    )
}
type Mappings = BTreeMap<(String, u32, u32), HunkSymbolMapping>;

fn add_record_edges(
    projection: &mut RelationsProjection,
    space: &Space,
    path_filter: Option<&str>,
    records: &[FileProvenanceRecord],
    indexed_entries: &BTreeMap<String, FileIndexEntry>,
    hunk_mappings_by_key: &mut Mappings,
) {
    // 2. Live + persisted FileProvenanceLedger edges (Recorded / RuntimeObserved / Unknown)
    //    enriched with deterministic AST hunk-to-symbol mappings when available.
    for (index_pos, record) in records.iter().enumerate() {
        let matches_path = path_filter.is_none_or(|filter| {
            record.path == filter || record.old_path.as_deref() == Some(filter)
        });
        if !matches_path {
            continue;
        }
        let observed_rev = Some((index_pos as u64).saturating_add(1));
        let mut mapped_symbols: Vec<FileSymbol> = Vec::new();
        if let Some(entry) = indexed_entries.get(&record.path) {
            for hunk in &record.hunks {
                let (start_line, end_line) = hunk.new_line_range();
                if start_line == 0 || end_line < start_line {
                    continue;
                }
                let mapping = map_hunk_with_entry(entry, LineSpan::new(start_line, end_line));
                if !mapping.fallback_to_file_line {
                    for sym in &mapping.symbols {
                        if !mapped_symbols.iter().any(|existing| existing.id == sym.id) {
                            mapped_symbols.push(sym.clone());
                        }
                    }
                }
                hunk_mappings_by_key
                    .entry((record.path.clone(), start_line, end_line))
                    .or_insert(mapping);
            }
        }
        projection.edges.extend(edges_from_provenance_record(
            record,
            &space.id,
            observed_rev,
            &mapped_symbols,
        ));
    }
}

fn add_touch_edges<'a>(
    projection: &mut RelationsProjection,
    space: &Space,
    path_filter: Option<&str>,
    touches: impl Iterator<Item = (&'a String, &'a kiana_session::cockpit_projection::FileTouch)>,
    indexed_entries: &BTreeMap<String, FileIndexEntry>,
    hunk_mappings_by_key: &mut Mappings,
    current_revisions: &BTreeMap<String, FileRevision>,
) {
    let effective_workspace_revision = projection.workspace_revision;
    // 3. Live FileTouchIndex edges (RuntimeObserved) and decision anchors (Recorded).
    for (path, touch) in touches {
        if path_filter.is_some_and(|filter| filter != path) {
            continue;
        }
        let kind = match touch.touch {
            Touch::Read => RelationKind::References,
            Touch::Verified => RelationKind::AcceptanceEvidence,
            Touch::Modified | Touch::Conflict => RelationKind::FileMutation,
        };
        let mut edge = RelationEdge::new(
            RelationNodeRef::Entity {
                entity_type: "space_session".to_owned(),
                id: space.id.clone(),
            },
            RelationNodeRef::File { path: path.clone() },
            kind,
            RelationSource::RuntimeObserved,
        )
        .with_workspace_revision(effective_workspace_revision)
        .with_note(format!("file_touch:{:?}", touch.touch).to_ascii_lowercase());
        if let Some(rev) = current_revisions.get(path) {
            edge.file_revision = Some(rev.clone());
        }
        projection.edges.push(edge);

        for hunk in &touch.hunks {
            let start_line = u32::try_from(hunk.start_line).unwrap_or(u32::MAX).max(1);
            let end_line = u32::try_from(hunk.end_line)
                .unwrap_or(u32::MAX)
                .max(start_line);
            let mapped = indexed_entries.get(path).map(|entry| {
                let mapping = map_hunk_with_entry(entry, LineSpan::new(start_line, end_line));
                hunk_mappings_by_key
                    .entry((path.clone(), start_line, end_line))
                    .or_insert_with(|| mapping.clone());
                mapping
            });
            if let Some(decision_id) = &hunk.decision_id {
                let mut decision_edge = RelationEdge::new(
                    RelationNodeRef::Entity {
                        entity_type: "decision".to_owned(),
                        id: decision_id.clone(),
                    },
                    RelationNodeRef::FileLineRange {
                        path: path.clone(),
                        start_line,
                        end_line,
                    },
                    RelationKind::Decision,
                    RelationSource::Recorded,
                )
                .with_workspace_revision(effective_workspace_revision)
                .with_range(line_symbol_range(start_line, end_line));
                if let Some(rev) = current_revisions.get(path) {
                    decision_edge.file_revision = Some(rev.clone());
                }
                projection.edges.push(decision_edge);

                if let Some(mapping) = mapped
                    && !mapping.fallback_to_file_line
                {
                    for sym in &mapping.symbols {
                        let mut sym_edge = RelationEdge::new(
                            RelationNodeRef::Entity {
                                entity_type: "decision".to_owned(),
                                id: decision_id.clone(),
                            },
                            RelationNodeRef::Symbol {
                                id: sym.id.clone(),
                                kind: Some(sym.kind),
                                line: Some(sym.range.start_line),
                            },
                            RelationKind::Decision,
                            RelationSource::Recorded,
                        )
                        .with_workspace_revision(effective_workspace_revision)
                        .with_range(line_symbol_range(start_line, end_line))
                        .with_note("decision_hunk_symbol_mapping");
                        if let Some(rev) = current_revisions.get(path) {
                            sym_edge.file_revision = Some(rev.clone());
                        }
                        projection.edges.push(sym_edge);
                    }
                }
            }
        }
    }
}

fn add_pins<'a>(
    projection: &mut RelationsProjection,
    space: &Space,
    path_filter: Option<&str>,
    pinned_paths: impl Iterator<Item = &'a String>,
    current_revisions: &BTreeMap<String, FileRevision>,
) {
    let effective_workspace_revision = projection.workspace_revision;
    // 4. User-pinned ContextControls files (UserDeclared).
    for pinned in pinned_paths {
        if path_filter.is_some_and(|filter| filter != pinned) {
            continue;
        }
        let mut edge = RelationEdge::new(
            RelationNodeRef::Entity {
                entity_type: "context_controls".to_owned(),
                id: space.id.clone(),
            },
            RelationNodeRef::File {
                path: pinned.clone(),
            },
            RelationKind::References,
            RelationSource::UserDeclared,
        )
        .with_workspace_revision(effective_workspace_revision)
        .with_note("user_pinned_context_file");
        if let Some(rev) = current_revisions.get(pinned) {
            edge.file_revision = Some(rev.clone());
        }
        projection.edges.push(edge);
    }
}
fn finish_projection(
    mut projection: RelationsProjection,
    space: &Space,
    symbol_filter: Option<String>,
    current_hashes: &BTreeMap<String, String>,
    effective_workspace_revision: u64,
    hunk_mappings_by_key: Mappings,
) -> Result<Value, IdeError> {
    // Recompute staleness across both AST and provenance edges, then normalize canonically.
    projection.recompute_staleness(current_hashes, effective_workspace_revision);
    for edge in &mut projection.edges {
        if let Some(edge_rev) = &edge.file_revision
            && let Some(path) = edge.to.file_path()
            && current_hashes.get(path) != Some(&edge_rev.content_sha256)
        {
            edge.stale = true;
        }
    }
    projection.normalize();

    let mut hunk_mappings: Vec<HunkSymbolMapping> = hunk_mappings_by_key.into_values().collect();

    // Filter by requested symbol substring if supplied (never fabricating matching symbols).
    if let Some(symbol) = &symbol_filter {
        projection.symbols.retain(|sym| {
            sym.name.contains(symbol.as_str())
                || sym.qualified_name.contains(symbol.as_str())
                || sym.id.canonical_key().contains(symbol.as_str())
        });
        let matched_keys: BTreeSet<String> = projection
            .symbols
            .iter()
            .map(|sym| sym.id.canonical_key())
            .collect();
        projection.edges.retain(|edge| {
            edge_matches_symbol(edge, symbol.as_str(), &matched_keys)
                || edge
                    .notes
                    .as_deref()
                    .is_some_and(|note| note.contains(symbol.as_str()))
        });
        hunk_mappings.retain(|mapping| {
            mapping.symbols.iter().any(|sym| {
                matched_keys.contains(&sym.id.canonical_key())
                    || sym.name.contains(symbol.as_str())
                    || sym.qualified_name.contains(symbol.as_str())
            })
        });
    }

    let analysis_level = overall_analysis_level(&projection.files);
    if analysis_level == AnalysisLevel::FileLineFallback && !projection.files.is_empty() {
        projection.degraded = true;
    }

    let source_counts = SourceCounts::from_edges(&projection.edges);
    let supported_sources: Vec<&'static str> = ProvenanceRelationSource::ALL
        .iter()
        .map(|source| source.as_str())
        .collect();

    Ok(json!({
        "space_id": space.id,
        "workspace_revision": projection.workspace_revision,
        "analysis_level": analysis_level,
        "files": projection.files,
        "symbols": projection.symbols,
        "edges": projection.edges,
        "hunk_mappings": hunk_mappings,
        "degraded": projection.degraded,
        "notes": projection.notes,
        "lsp_statuses": Value::Object(space.lsp_statuses()),
        "supported_sources": supported_sources,
        "source_counts": source_counts,
    }))
}
