//! Install the URI reader *inside* the existing worker permission boundary.
//! This runs after the allowlist, sandbox remapping and read-only overrides.
use super::*;

pub(super) fn bind(
    parent: &mut SubagentParentContext,
    pool: ToolPool,
    transcript: &SubagentTranscript,
) -> ToolPool {
    let Some(archive) = parent.archive.take() else {
        return pool;
    };
    if pool.get("read").is_none() {
        return pool;
    }
    let link = transcript.link();
    let local = archive.child(&link.child_session_id, &link.sidechain_id);
    parent.archive = Some(local.clone());
    let provider: kiana_tools::definition::archive::ArchiveProvider =
        Arc::new(move || Some(local.clone()));
    ToolPool::new(pool.all().into_iter().map(|tool| {
        if tool.name == "read" {
            kiana_tools::definition::archive::wrap(tool, true, provider.clone(), None)
        } else {
            tool
        }
    }))
}

#[cfg(test)]
mod tests;
