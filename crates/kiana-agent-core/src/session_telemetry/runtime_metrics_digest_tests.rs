//! Compare cached request digests against independently serialized payloads.

use super::*;
use kiana_ai::types::{
    SystemContent, SystemMessage, SystemRole, Tool, ToolReference, UserContent, UserMessage,
    UserRole,
};

#[test]
fn wire_digest_matches_old_serialization_shape() {
    let system = Message::System(SystemMessage {
        role: SystemRole::System,
        content: SystemContent::Text("sys".into()),
        sections: None,
        tools_added: Some(vec![
            Tool {
                name: "read".into(),
                description: "d".into(),
                parameters: serde_json::json!({"type": "object"}),
                constrained_sampling: None,
            },
            Tool {
                name: "bash".into(),
                description: "d".into(),
                parameters: serde_json::json!({"type": "object"}),
                constrained_sampling: None,
            },
        ]),
        tools_removed: None,
        timestamp: 0,
    });
    let user = |text: &str, timestamp| {
        Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.into()),
            timestamp,
        })
    };
    let messages = vec![system, user("hello 9007199254740993", 1)];
    let old_tools: Vec<String> = kiana_ai::utils::transcript::get_current_tools(&messages)
        .into_iter()
        .map(|tool| tool.name)
        .collect();
    let payload = serde_json::json!({"messages": messages, "tools": old_tools});
    let text = kiana_json::stringify(&kiana_json::normalize_numbers(payload));
    let old = sha256_hex(text.as_bytes());
    assert_eq!(wire_digest_uncached(&messages), old);
    let mut cache = WireDigestCache::default();
    assert_eq!(cache.digest(&messages), old);
    let mut extended = messages.clone();
    extended.push(user("next", 2));
    assert_ne!(cache.digest(&extended), old);
    assert_eq!(cache.digest(&extended), wire_digest_uncached(&extended));
    assert_eq!(cache.digest(&messages), old);
    let mut fork = messages.clone();
    fork[1] = extended[2].clone();
    fork.push(messages[1].clone());
    assert_eq!(cache.digest(&fork), wire_digest_uncached(&fork));
    assert_eq!(cache.digest(&[]), wire_digest_uncached(&[]));
    // 工具移除与重新加入保持首次插入序之外的重排语义。
    let mut removed = messages.clone();
    if let Message::System(system) = &mut removed[0] {
        system.tools_removed = Some(vec![ToolReference {
            name: "read".into(),
        }]);
    }
    assert_eq!(cache.digest(&removed), wire_digest_uncached(&removed));
}

#[test]
fn alternating_transformed_transcripts_keep_two_exact_prefixes() {
    let user = |text: &str| {
        Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.into()),
            timestamp: 1,
        })
    };
    let shared = user("shared");
    let original = vec![shared.clone(), user("original")];
    let transformed = vec![shared, user("transformed")];
    let mut cache = WireDigestCaches::default();
    for messages in [&original, &transformed, &original, &transformed] {
        assert_eq!(cache.digest(messages), wire_digest_uncached(messages));
    }
    assert_eq!(
        cache
            .slots
            .iter()
            .filter(|slot| slot.prefixes.len() == 2)
            .count(),
        2
    );
    let mut extended = original.clone();
    extended.push(user("appended"));
    assert_eq!(cache.digest(&extended), wire_digest_uncached(&extended));
    assert_eq!(
        cache.digest(&transformed),
        wire_digest_uncached(&transformed)
    );
    extended[0] = user("changed");
    assert_eq!(cache.digest(&extended), wire_digest_uncached(&extended));
}

#[test]
fn alternating_prefix_and_extension_remain_cached() {
    let message = |text: &str| {
        Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.into()),
            timestamp: 1,
        })
    };
    let short = vec![message("shared")];
    let long = vec![short[0].clone(), message("tail")];
    let mut cache = WireDigestCaches::default();
    assert_eq!(cache.digest(&short), wire_digest_uncached(&short));
    assert_eq!(cache.digest(&long), wire_digest_uncached(&long));
    let initial_serializations: usize = cache.slots.iter().map(|slot| slot.serializations).sum();
    for messages in [&short, &long, &short, &long] {
        assert_eq!(cache.digest(messages), wire_digest_uncached(messages));
        let mut lengths = cache.slots.each_ref().map(|slot| slot.prefixes.len());
        lengths.sort();
        assert_eq!(lengths, [1, 2]);
        assert_eq!(
            cache
                .slots
                .iter()
                .map(|slot| slot.serializations)
                .sum::<usize>(),
            initial_serializations
        );
    }
}

#[test]
fn exact_digest_hit_reuses_tools_and_mutations_invalidate_it() {
    let mut cache = WireDigestCaches::default();
    let message = |text: &str| {
        Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.into()),
            timestamp: 1,
        })
    };
    let original = vec![message("original")];
    assert_eq!(cache.digest(&original), wire_digest_uncached(&original));
    let scans: usize = cache.slots.iter().map(|slot| slot.tool_scans).sum();
    for _ in 0..3 {
        assert_eq!(cache.digest(&original), wire_digest_uncached(&original));
        assert_eq!(
            cache
                .slots
                .iter()
                .map(|slot| slot.tool_scans)
                .sum::<usize>(),
            scans
        );
    }
    let mut changed = original.clone();
    changed.push(message("appended"));
    assert_eq!(cache.digest(&changed), wire_digest_uncached(&changed));
    assert!(
        cache
            .slots
            .iter()
            .map(|slot| slot.tool_scans)
            .sum::<usize>()
            > scans
    );
    changed[0] = message("modified");
    assert_eq!(cache.digest(&changed), wire_digest_uncached(&changed));
    let mut system = vec![Message::System(SystemMessage {
        role: SystemRole::System,
        content: SystemContent::Text("system".into()),
        sections: None,
        tools_added: Some(vec![Tool {
            name: "read".into(),
            description: "read files".into(),
            parameters: serde_json::json!({"type": "object"}),
            constrained_sampling: None,
        }]),
        tools_removed: None,
        timestamp: 0,
    })];
    assert_eq!(cache.digest(&system), wire_digest_uncached(&system));
    assert_eq!(cache.digest(&system), wire_digest_uncached(&system));
    if let Message::System(message) = &mut system[0] {
        message.tools_removed = Some(vec![ToolReference {
            name: "read".into(),
        }]);
    }
    assert_eq!(cache.digest(&system), wire_digest_uncached(&system));
}

#[test]
fn reordered_json_keys_in_tool_schema_invalidate_cached_digest() {
    let make = |schema: &str| {
        Message::System(SystemMessage {
            role: SystemRole::System,
            content: SystemContent::Text("system".into()),
            sections: None,
            tools_added: Some(vec![Tool {
                name: "read".into(),
                description: "read files".into(),
                parameters: serde_json::from_str(schema).expect("valid fixture"),
                constrained_sampling: None,
            }]),
            tools_removed: None,
            timestamp: 0,
        })
    };
    let first = vec![make(r#"{"outer":{"alpha":1,"beta":2}}"#)];
    let reordered = vec![make(r#"{"outer":{"beta":2,"alpha":1}}"#)];
    assert_eq!(
        first, reordered,
        "fixture exposes order-insensitive PartialEq"
    );
    assert_ne!(
        wire_digest_uncached(&first),
        wire_digest_uncached(&reordered)
    );
    let mut cache = WireDigestCaches::default();
    assert_eq!(cache.digest(&first), wire_digest_uncached(&first));
    assert_eq!(cache.digest(&reordered), wire_digest_uncached(&reordered));
    assert_eq!(cache.digest(&first), wire_digest_uncached(&first));
}
