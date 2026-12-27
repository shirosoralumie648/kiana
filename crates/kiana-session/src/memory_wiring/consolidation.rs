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
    body: Option<String>,
    #[serde(default)]
    source_key: Option<String>,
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
    carried_forward: usize,
}

fn consolidation_system() -> &'static str {
    "Consolidate extracted memories into the existing memory index. \
     Return ONLY JSON: {\"operations\":[{\"action\":\"upsert\",\"name\":...,\
     \"description\":...,\"type\":...,\"body\":...,\"source_key\":...}],\
     \"synopsis\":\"merged summary\"}. Use \
     {\"action\":\"remove\",\"id\":\"<existing id>\",\"reason\":\"<why>\"} \
     only when the user explicitly removes a whole topic by title. For new topics copy name and body verbatim from one proposed memory. \
     For an explicit change to one existing topic use \
     {\"action\":\"amend\",\"name\":\"existing title\",\"source_key\":null,\
     \"add\":[\"literal independent user fact\"],\"revoke\":[\"exact old fact withdrawn\"]}. \
     Quote facts verbatim, without directive verbs or sentence punctuation. \
     Never guess, remove a whole topic for a partial change, or add a withdrawal as a fact. \
     Omit ambiguous edits. Carry forward all unchanged topics. \
     Keep each memory durable and non-secret."
}

fn consolidation_payload(response: &str) -> MemoryResult<ConsolidationJson> {
    serde_json::from_value(
        parse_json_payload(response)
            .ok_or_else(|| MemoryError::Provider("phase 2 returned invalid JSON".into()))?,
    )
    .map_err(|error| MemoryError::Provider(format!("phase 2 JSON shape: {error}")))
}

fn consolidation_operations(
    payload: ConsolidationJson,
    draft: &ExtractionDraft,
    decisions: &admission::Decisions,
) -> Vec<ConsolidationOperation> {
    let mut operations = Vec::new();
    for operation in payload.operations {
        match operation.action.to_ascii_lowercase().as_str() {
            "upsert" | "add" | "replace" => {
                let name = operation.name.unwrap_or_default();
                let body = operation.body.unwrap_or_default();
                if let Some(entry) = admission::create(draft, &name, &body) {
                    operations.push(ConsolidationOperation::Upsert(entry));
                } else {
                    admission::record(decisions, "整理结果与已核对的原文不符");
                }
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
    operations
}

fn consolidation_draft_line(memory: &RawMemory) -> String {
    format!(
        "- name: {} | type: {} | source_key: {:?} | {}\n  {}\n",
        memory.name,
        memory.mtype.as_str(),
        memory.source_key,
        memory.description,
        memory.body
    )
}

fn consolidation_existing_line(entry: &ManifestEntry) -> String {
    format!(
        "- id: {} | name: {} | type: {} | {}\n",
        entry.id,
        entry.name,
        entry.mtype.map(MemoryType::as_str).unwrap_or("unknown"),
        entry.description
    )
}

impl ProviderPhase2Consolidator {
    async fn consolidate_call(
        &self,
        existing_lines: &str,
        synopsis: &str,
        draft_lines: &str,
    ) -> MemoryResult<ConsolidationJson> {
        let user = format!(
            "Existing entries:\n{existing_lines}\nSession synopsis:\n{synopsis}\nNew memories:\n{draft_lines}"
        );
        let response = self
            .bridge
            .complete(
                "memory_phase2",
                consolidation_system(),
                &user,
                2_000,
                Some(self.cancel.clone()),
            )
            .await
            .map_err(MemoryError::Provider)?;
        consolidation_payload(&response)
    }
}

#[async_trait]
impl Phase2Consolidator for ProviderPhase2Consolidator {
    async fn consolidate(
        &self,
        existing: &[ManifestEntry],
        draft: &ExtractionDraft,
    ) -> MemoryResult<ConsolidationPlan> {
        if draft.memories.is_empty() {
            return Ok(ConsolidationPlan::default());
        }
        let synopsis = truncate_chars(&draft.synopsis, 800);
        let labels = "Existing entries:\n\nSession synopsis:\n\nNew memories:\n";
        let budget = MAX_BACKGROUND_CONTEXT_BYTES.saturating_sub(
            json_escaped_len(consolidation_system())
                + json_escaped_len(labels)
                + json_escaped_len(synopsis)
                + 512,
        );
        let lines: Vec<String> = draft
            .memories
            .iter()
            .map(consolidation_draft_line)
            .collect();
        let costs: Vec<usize> = lines.iter().map(|line| json_escaped_len(line)).collect();
        let total: usize = costs.iter().sum();
        let mut operations = Vec::new();
        let mut carried_forward = 0usize;
        if total <= budget {
            let mut existing_lines = String::new();
            let mut left = budget - total;
            for entry in existing {
                let line = consolidation_existing_line(entry);
                let cost = json_escaped_len(&line);
                if cost > left {
                    admission::record(&self.decisions, "现有条目超出后台请求预算");
                    continue;
                }
                left -= cost;
                existing_lines.push_str(&line);
            }
            let payload = self
                .consolidate_call(&existing_lines, synopsis, &lines.concat())
                .await?;
            carried_forward = payload.carried_forward;
            operations.extend(consolidation_operations(payload, draft, &self.decisions));
        } else {
            let mut batch = String::new();
            let mut batch_cost = 0usize;
            for (line, cost) in lines.iter().zip(&costs) {
                if *cost > budget {
                    admission::record(&self.decisions, "整理条目超出后台请求预算");
                    continue;
                }
                if batch_cost + cost > budget {
                    let payload = self.consolidate_call("", synopsis, &batch).await?;
                    carried_forward = carried_forward.max(payload.carried_forward);
                    operations.extend(consolidation_operations(payload, draft, &self.decisions));
                    batch.clear();
                    batch_cost = 0;
                }
                batch.push_str(line);
                batch_cost += cost;
            }
            if !batch.is_empty() {
                let payload = self.consolidate_call("", synopsis, &batch).await?;
                carried_forward = carried_forward.max(payload.carried_forward);
                operations.extend(consolidation_operations(payload, draft, &self.decisions));
            }
        }
        // Never pass a free-form model synopsis around the claim gate.
        let synopsis = if operations
            .iter()
            .any(|op| matches!(op, ConsolidationOperation::Upsert(_)))
        {
            kiana_memory::VERIFIED_OVERVIEW.to_owned()
        } else {
            String::new()
        };
        Ok(ConsolidationPlan {
            operations,
            synopsis,
            carried_forward,
        })
    }
}

#[cfg(test)]
mod tests;
