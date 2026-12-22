use crate::prompt::protect_memory_delimiters;
use crate::sync_layers::MemoryLayer;

use super::token_budget::truncate_memory_block;
use super::{
    DropReason, DroppedMemory, MEMORY_CONTEXT_CLOSE, MEMORY_CONTEXT_NOTE, MEMORY_CONTEXT_OPEN,
    MemoryContextMessage, RecalledMemory, estimate_tokens,
};

/// 渲染 `<memory-context>` 消息（单条），并按 token 预算裁剪。
pub(super) fn render_context(
    selected: Vec<RecalledMemory>,
    token_budget: usize,
) -> (
    Option<MemoryContextMessage>,
    Vec<RecalledMemory>,
    Vec<DroppedMemory>,
) {
    let header = format!("{MEMORY_CONTEXT_OPEN}\n{MEMORY_CONTEXT_NOTE}\n");
    let footer = format!("\n{MEMORY_CONTEXT_CLOSE}");
    let base_tokens = estimate_tokens(&format!("{header}{footer}"));
    if base_tokens > token_budget {
        return (None, Vec::new(), token_budget_drops(selected));
    }

    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    let mut body = String::new();
    for mut memory in selected {
        let block = render_memory_block(&memory);
        let candidate = format!("{header}{body}{block}{footer}");
        if estimate_tokens(&candidate) <= token_budget {
            body.push_str(&block);
            kept.push(memory);
            continue;
        }
        if kept.is_empty()
            && let Some(block) = truncate_memory_block(&mut memory, &header, &footer, token_budget)
        {
            body.push_str(&block);
            kept.push(memory);
            continue;
        }
        dropped.push(DroppedMemory {
            id: dropped_id(&memory),
            reason: DropReason::TokenBudget,
        });
    }
    if kept.is_empty() {
        return (None, Vec::new(), dropped);
    }
    let content = format!("{header}{body}{footer}");
    (Some(MemoryContextMessage { content }), kept, dropped)
}

fn dropped_id(memory: &RecalledMemory) -> String {
    memory.id.clone()
}

fn token_budget_drops(selected: Vec<RecalledMemory>) -> Vec<DroppedMemory> {
    selected
        .into_iter()
        .map(|memory| DroppedMemory {
            id: memory.id,
            reason: DropReason::TokenBudget,
        })
        .collect()
}

pub(super) fn render_memory_block(memory: &RecalledMemory) -> String {
    let freshness = if memory.age_days > 1 {
        format!(
            " ({} days old — point-in-time observation; verify before relying on it)",
            memory.age_days
        )
    } else {
        String::new()
    };
    let stale = if memory.expired {
        format!(
            "[STALE] Verification is older than 28 days. Revalidate, update, or forget memory id:{} before using it.\n",
            memory.id
        )
    } else {
        memory
        .verification_tool
        .as_deref()
            .map_or_else(
                || {
                    if memory.requires_reverification {
                        format!(
                            "[STALE: a recorded source changed — review memory id:{} before using it.]\n",
                            memory.id
                        )
                    } else {
                        String::new()
                    }
                },
                |tool| {
                    format!("[STALE: anchored state changed — re-verify via {tool}]\nUpdate or forget memory id:{} if the fact has changed.\n", memory.id)
                },
            )
    };
    let applicability = match memory.applicability.as_ref() {
        Some(crate::entry::PreferenceUse::Entire) => "Scope: This preference applies to this request's explicitly labelled deliverables. Explicit instructions in the current request take priority.\n".into(),
        Some(crate::entry::PreferenceUse::Segments(segments)) => format!(
            "Scope: Apply only to @deliverable sections numbered {segments:?} in this request, counting from one. Explicit instructions in the current request take priority.\n"
        ),
        _ => String::new(),
    };
    let block = format!(
        "\n## {} [{} · {} · id:{}]{freshness}\n{stale}{applicability}{}\n",
        memory.name,
        layer_label(memory.layer),
        memory.mtype,
        memory.id,
        memory.body
    );
    match protect_memory_delimiters(&block) {
        std::borrow::Cow::Borrowed(_) => block,
        std::borrow::Cow::Owned(protected) => protected,
    }
}

pub(super) fn layer_label(layer: MemoryLayer) -> &'static str {
    match layer {
        MemoryLayer::UserGlobal => "user",
        MemoryLayer::ProjectShared => "project",
        MemoryLayer::DeviceLocal => "device",
        MemoryLayer::EphemeralSession => "session",
    }
}
