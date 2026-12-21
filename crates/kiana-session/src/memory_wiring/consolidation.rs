//! Turn proposed changes into local operations. Existing topic bodies stay on disk.
use super::*;

#[derive(serde::Deserialize)]
struct ConsolidationOperationJson {
    action: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "type", default)]
    mtype: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    source_key: Option<String>,
    #[serde(default)]
    derived_from: Vec<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    revoke: Vec<String>,
}

#[derive(serde::Deserialize)]
struct ConsolidationJson {
    #[serde(default)]
    operations: Vec<ConsolidationOperationJson>,
    #[serde(default)]
    synopsis: String,
    #[serde(default)]
    carried_forward: usize,
}

#[async_trait]
impl Phase2Consolidator for ProviderPhase2Consolidator {
    async fn consolidate(
        &self,
        existing: &[ManifestEntry],
        draft: &ExtractionDraft,
    ) -> MemoryResult<ConsolidationPlan> {
        let mut existing_lines = String::new();
        for entry in existing {
            existing_lines.push_str(&format!(
                "- id: {} | name: {} | type: {} | {}\n",
                entry.id,
                entry.name,
                entry.mtype.map(MemoryType::as_str).unwrap_or("unknown"),
                entry.description
            ));
        }
        let mut draft_lines = String::new();
        for memory in &draft.memories {
            draft_lines.push_str(&format!(
                "- name: {} | type: {} | source_key: {:?} | {}\n  {}\n",
                memory.name,
                memory.mtype.as_str(),
                memory.source_key,
                memory.description,
                memory.body
            ));
        }
        let system = "Consolidate extracted memories into the existing memory index. \
                      Return ONLY JSON: {\"operations\":[{\"action\":\"upsert\",\"name\":...,\
                      \"description\":...,\"type\":...,\"body\":...,\"source_key\":...}],\
                      \"synopsis\":\"merged summary\"}. Use \
                      {\"action\":\"remove\",\"id\":\"<existing id>\",\"reason\":\"<why>\"} \
                      only when the user explicitly removes a whole topic by title. Use upsert only for new topics. \
                      For an explicit change to one existing topic use \
                      {\"action\":\"amend\",\"name\":\"existing title\",\"source_key\":null,\
                      \"add\":[\"literal independent user fact\"],\"revoke\":[\"exact old fact withdrawn\"]}. \
                      Quote facts verbatim, without directive verbs or sentence punctuation. \
                      Never guess, remove a whole topic for a partial change, or add a withdrawal as a fact. \
                      Omit ambiguous edits. Carry forward all unchanged topics. \
                      Keep each memory durable and non-secret.";
        let user = format!(
            "Existing entries:\n{existing_lines}\nSession synopsis:\n{}\nNew memories:\n{draft_lines}",
            draft.synopsis
        );
        let response = self
            .bridge
            .complete(system, &user, 2_000)
            .await
            .map_err(MemoryError::Provider)?;
        let payload: ConsolidationJson = serde_json::from_value(
            parse_json_payload(&response)
                .ok_or_else(|| MemoryError::Provider("phase 2 returned invalid JSON".into()))?,
        )
        .map_err(|error| MemoryError::Provider(format!("phase 2 JSON shape: {error}")))?;
        let mut operations = Vec::new();
        for operation in payload.operations {
            match operation.action.to_ascii_lowercase().as_str() {
                "upsert" | "add" | "replace" => {
                    let name = operation.name.unwrap_or_default();
                    let body = operation.body.unwrap_or_default();
                    if name.trim().is_empty() || body.trim().is_empty() {
                        continue;
                    }
                    operations.push(ConsolidationOperation::Upsert(MemoryEntryDraft {
                        name,
                        description: operation.description.unwrap_or_default(),
                        mtype: memory_type_from_str(operation.mtype.as_deref()),
                        body,
                        derived_from: operation.derived_from,
                        source_key: operation.source_key,
                    }));
                }
                "amend" => operations.push(ConsolidationOperation::Amend {
                    name: operation.name.unwrap_or_default(),
                    source_key: operation.source_key,
                    add: operation.add,
                    revoke: operation.revoke,
                }),
                "remove" | "delete" => {
                    if let Some(id) = operation.id {
                        operations.push(ConsolidationOperation::Remove {
                            id,
                            reason: operation
                                .reason
                                .unwrap_or_else(|| "consolidated as completed".to_string()),
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(ConsolidationPlan {
            operations,
            synopsis: payload.synopsis,
            carried_forward: payload.carried_forward,
        })
    }
}

#[cfg(test)]
mod tests;
