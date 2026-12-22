//! Local audit only. A reference is bound to a single active scope, revision and digest.
use super::*;

impl MemoryAdmin {
    pub fn overview(
        &self,
        scope: MemoryScope,
    ) -> Result<kiana_memory::OverviewAudit, MemoryAdminError> {
        self.require_existing(scope)?
            .audit_overview()
            .map_err(|error| MemoryAdminError::from_memory(scope, error))
    }

    pub fn overview_source(
        &self,
        scope: MemoryScope,
        reference: &str,
    ) -> Result<MemoryEntryView, MemoryAdminError> {
        let unavailable =
            || MemoryAdminError::Io("来源不可用、已变化或不再允许召回，请重新核对总览。".into());
        let (id, revision) = reference.rsplit_once('@').ok_or_else(unavailable)?;
        validate_id(id)?;
        let revision = revision.parse::<u64>().map_err(|_| unavailable())?;
        let store = self.require_existing(scope)?;
        let audit = store
            .audit_overview()
            .map_err(|error| MemoryAdminError::from_memory(scope, error))?;
        let source = audit
            .claims
            .iter()
            .flat_map(|claim| &claim.sources)
            .find(|source| source.id == id && source.revision == revision)
            .ok_or_else(unavailable)?;
        let entry = store
            .open_overview_source(source)
            .map_err(|error| MemoryAdminError::from_memory(scope, error))?
            .ok_or_else(unavailable)?;
        Ok(MemoryEntryView {
            preference_scope: entry.preference_scope.clone(),
            recall: RecallState::for_entry(&entry),
            path: store.paths().entry_path(id),
            id: entry.id,
            name: entry.name,
            description: entry.description,
            mtype: entry.mtype.as_str().into(),
            revision: entry.revision,
            bytes: entry.body.len(),
            body: entry.body,
        })
    }
}

pub fn format_overview(scope: MemoryScope, audit: &kiana_memory::OverviewAudit) -> String {
    let mut lines = vec![format!(
        "{} · 记忆总览核对 · {} 条有效来源，{} 组陈述",
        scope.as_str(),
        audit.active_sources,
        audit.claims.len()
    )];
    for row in &audit.claims {
        let label = if row.conflict {
            "待核对 · 同一范围取值冲突"
        } else if row.covered {
            "已覆盖"
        } else {
            "待核对 · 未找到完整原文"
        };
        let links = row
            .sources
            .iter()
            .map(|s| format!("{}@{}", s.id, s.revision))
            .collect::<Vec<_>>();
        lines.push(format!("{label}  {}", links.join("  ")));
    }
    lines.push(format!(
        "未匹配行 {}，失效引用 {}，不可读来源 {}。总览 {} 字，原文 {} 字。",
        audit.unsupported_lines,
        audit.stale_links,
        audit.unreadable_sources,
        audit.overview_chars,
        audit.original_chars
    ));
    lines.push(format!(
        "用 /memory source <编号>@<版本> --scope {} 查看原条目。",
        scope.as_str()
    ));
    lines.join("\n")
}
