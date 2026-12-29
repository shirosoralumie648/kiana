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
