//! Local audit only. A reference is bound to a single active scope, revision and digest.
use super::*;
use kiana_memory::SummaryAttachment;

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
    lines.push(
        match summary_attachment_note(scope, audit.summary_attachment) {
            None => "摘要附加：随附 · 当前总览可以附加到本轮请求。".to_string(),
            Some(note) => format!("摘要附加：暂停 · {note}"),
        },
    );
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

/// 说明摘要为什么不能附加；可附加时返回 `None`。
pub fn summary_attachment_note(
    scope: MemoryScope,
    attachment: SummaryAttachment,
) -> Option<String> {
    let note = match attachment {
        SummaryAttachment::Attached => return None,
        SummaryAttachment::PreferenceScope => format!(
            "{}有按场景使用的偏好，整份摘要暂停附加。单条记忆仍按本轮请求选择。",
            match scope {
                MemoryScope::Project => "本项目",
                MemoryScope::User => "用户记忆",
            }
        ),
        SummaryAttachment::NotGenerated => "尚未生成总览。".to_string(),
        SummaryAttachment::StaleReferences => {
            "总览的来源引用已过期或失效，没有可附加的正文。".to_string()
        }
        SummaryAttachment::WithheldSources => {
            "旧摘要没有来源引用，且存在停用或不可读来源。".to_string()
        }
        SummaryAttachment::UnsupportedVersion => {
            "摘要格式版本不受支持，请重新生成总览。".to_string()
        }
        SummaryAttachment::Unreadable => "摘要文件无法读取或格式无效。".to_string(),
    };
    Some(note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_memory::{OverviewAudit, OverviewClaim, OverviewSource};

    fn audit(attachment: SummaryAttachment) -> OverviewAudit {
        OverviewAudit {
            claims: vec![OverviewClaim {
                sources: vec![OverviewSource {
                    id: "deadline".into(),
                    revision: 1,
                    digest: "digest".into(),
                }],
                covered: true,
                conflict: false,
            }],
            unsupported_lines: 0,
            unreadable_sources: 0,
            stale_links: 0,
            active_sources: 1,
            original_chars: 16,
            overview_chars: 31,
            summary_attached: attachment == SummaryAttachment::Attached,
            summary_attachment: attachment,
        }
    }

    #[test]
    fn overview_separates_coverage_from_summary_attachment() {
        let attached = format_overview(MemoryScope::Project, &audit(SummaryAttachment::Attached));
        assert!(attached.contains("已覆盖  deadline@1"), "{attached}");
        assert!(
            attached.contains("摘要附加：随附 · 当前总览可以附加到本轮请求。"),
            "{attached}"
        );
        assert!(!attached.contains("Deadline = Friday"), "{attached}");

        let paused = format_overview(
            MemoryScope::Project,
            &audit(SummaryAttachment::PreferenceScope),
        );
        assert!(paused.contains("已覆盖  deadline@1"), "{paused}");
        assert!(
            paused.contains(
                "摘要附加：暂停 · 本项目有按场景使用的偏好，整份摘要暂停附加。单条记忆仍按本轮请求选择。"
            ),
            "{paused}"
        );
        assert!(!paused.contains("Deadline = Friday"), "{paused}");

        let user = format_overview(
            MemoryScope::User,
            &audit(SummaryAttachment::PreferenceScope),
        );
        assert!(
            user.contains("用户记忆有按场景使用的偏好，整份摘要暂停附加。"),
            "{user}"
        );
    }

    #[test]
    fn overview_explains_each_paused_state() {
        for (attachment, expected) in [
            (SummaryAttachment::NotGenerated, "尚未生成总览。"),
            (
                SummaryAttachment::StaleReferences,
                "总览的来源引用已过期或失效，没有可附加的正文。",
            ),
            (
                SummaryAttachment::WithheldSources,
                "旧摘要没有来源引用，且存在停用或不可读来源。",
            ),
            (
                SummaryAttachment::UnsupportedVersion,
                "摘要格式版本不受支持，请重新生成总览。",
            ),
            (
                SummaryAttachment::Unreadable,
                "摘要文件无法读取或格式无效。",
            ),
        ] {
            let text = format_overview(MemoryScope::Project, &audit(attachment));
            assert!(
                text.contains(&format!("摘要附加：暂停 · {expected}")),
                "{text}"
            );
        }
    }
}
