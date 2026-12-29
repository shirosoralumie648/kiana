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
