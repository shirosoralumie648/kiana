use super::*;
use kiana_tui::text::strip_terminal_sequences;

#[test]
fn narrow_status_rows_keep_permission_and_fit_the_terminal() {
    kiana_tui::theme::init_theme(Some("dark"), false);
    let model = "long-provider-model-v2026";
    let permission = fg(ThemeColor::Error, "跳过权限确认");
    for width in 0..64 {
        let model = model_status(
            model,
            Some("高"),
            Some("routed model"),
            None,
            available_left_width(status_width(width), &permission),
        );
        let line = status_row(&model, &permission, width);
        assert!(visible_width(&line) <= width, "{width}: {line:?}");
    }
    let width = 40;
    let model = model_status(
        model,
        Some("高"),
        None,
        None,
        available_left_width(status_width(width), &permission),
    );
    let line = strip_terminal_sequences(&status_row(&model, &permission, width));
    assert!(line.starts_with("  long-provider-"), "{line:?}");
    assert!(line.contains(" · 高"), "{line:?}");
    assert!(line.ends_with("跳过权限确认"), "{line:?}");
}

#[test]
fn narrow_workspace_row_keeps_current_directory_and_branch() {
    kiana_tui::theme::init_theme(Some("dark"), false);
    let width = 42;
    let context = "上下文 20%";
    let path = workspace_status(
        "/a/very/long/workspace/project",
        Some("main"),
        Some("a long session name"),
        available_left_width(status_width(width), context),
    );
    let line = strip_terminal_sequences(&status_row(&path, context, width));
    assert!(
        line.starts_with(&format!("  …{SEP}project · main")),
        "{line:?}"
    );
    assert!(line.ends_with(context), "{line:?}");
}

mod stats_cache_tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    use indexmap::IndexMap;
    use kiana_ai::types::{
        AssistantMessage, AssistantRole, StopReason, ToolResultMessage, ToolResultRole, Usage,
        UsageCost,
    };
    use kiana_core::event_bus::Unsubscribe;
    use kiana_session_core::session_manager::{
        SessionHeader, SessionMessageEntry, SessionMessageType, SessionProjection, SessionTreeNode,
        UsageEntry, UsageEntryType,
    };

    use super::*;

    struct MockManager {
        session_id: String,
        entries: Mutex<Vec<SessionEntry>>,
        get_entries_calls: AtomicUsize,
    }

    impl MockManager {
        fn new(session_id: &str, entries: Vec<SessionEntry>) -> Self {
            Self {
                session_id: session_id.to_owned(),
                entries: Mutex::new(entries),
                get_entries_calls: AtomicUsize::new(0),
            }
        }
    }

    impl ReadonlySessionManager for MockManager {
        fn get_cwd(&self) -> &str {
            "/tmp"
        }
        fn get_session_dir(&self) -> &str {
            ""
        }
        fn get_session_id(&self) -> &str {
            &self.session_id
        }
        fn get_session_file(&self) -> Option<&str> {
            None
        }
        fn get_leaf_id(&self) -> Option<&str> {
            None
        }
        fn get_leaf_entry(&self) -> Option<&SessionEntry> {
            None
        }
        fn get_entry(&self, _id: &str) -> Option<&SessionEntry> {
            None
        }
        fn get_label(&self, _id: &str) -> Option<&str> {
            None
        }
        fn get_branch(&self, _from_id: Option<&str>) -> Vec<SessionEntry> {
            Vec::new()
        }
        fn build_context_entries(&self) -> Vec<SessionEntry> {
            Vec::new()
        }
        fn build_session_projection(&self) -> SessionProjection {
            SessionProjection {
                entries: Vec::new(),
                messages: Vec::new(),
                thinking_level: String::new(),
                model: None,
            }
        }
        fn get_header(&self) -> Option<&SessionHeader> {
            None
        }
        fn get_entries(&self) -> Vec<SessionEntry> {
            self.get_entries_calls.fetch_add(1, AtomicOrdering::SeqCst);
            self.entries.lock().unwrap().clone()
        }
        fn get_tree(&self) -> Vec<SessionTreeNode> {
            Vec::new()
        }
        fn get_session_name(&self) -> Option<String> {
            None
        }
    }

    struct MockFooterData;

    impl ReadonlyFooterDataProvider for MockFooterData {
        fn get_git_branch(&self) -> Option<String> {
            None
        }
        fn get_extension_statuses(&self) -> IndexMap<String, String> {
            IndexMap::new()
        }
        fn on_branch_change(&self, _callback: Arc<dyn Fn() + Send + Sync>) -> Unsubscribe {
            Box::new(|| {})
        }
        fn get_available_provider_count(&self) -> usize {
            1
        }
    }

    struct SwitchableSession {
        manager: Arc<Mutex<Arc<MockManager>>>,
        fast_key: Arc<Mutex<Option<(String, usize, Option<String>)>>>,
    }

    impl FooterSession for SwitchableSession {
        fn model(&self) -> Option<FooterModel> {
            None
        }
        fn thinking_level(&self) -> ModelThinkingLevel {
            ModelThinkingLevel::Off
        }
        fn session_manager(&self) -> Arc<dyn ReadonlySessionManager> {
            Arc::clone(&self.manager.lock().unwrap()) as Arc<dyn ReadonlySessionManager>
        }
        fn get_context_usage(&self) -> Option<ContextUsage> {
            None
        }
        fn routed_model(&self) -> Option<FooterRoutedModel> {
            None
        }
        fn is_using_subscription(&self, _provider: &str) -> bool {
            false
        }
        fn stats_cache_key(&self) -> Option<(String, usize, Option<String>)> {
            self.fast_key.lock().unwrap().clone()
        }
    }

    fn usage(input: u64, output: u64, cache_read: u64, cache_write: u64, cost: f64) -> Usage {
        Usage {
            input,
            output,
            cache_read,
            cache_write,
            cache_write1h: None,
            reasoning: None,
            total_tokens: input + output + cache_read + cache_write,
            cost: UsageCost {
                input: 0.0,
                output: 0.0,
                cache_read: 0.0,
                cache_write: 0.0,
                total: cost,
                total_from_provider: None,
            },
        }
    }

    fn assistant_entry(id: &str, u: Usage) -> SessionEntry {
        SessionEntry::Message(SessionMessageEntry {
            kind: SessionMessageType::Marker,
            id: id.to_owned(),
            parent_id: None,
            timestamp: "2026-01-01T00:00:00Z".into(),
            message: AgentMessage::Standard(Message::Assistant(AssistantMessage {
                role: AssistantRole::Assistant,
                api: "test".into(),
                provider: "test".into(),
                model: "test-1".into(),
                usage: u,
                stop_reason: StopReason::Stop,
                ..AssistantMessage::default()
            })),
            raw_message: None,
        })
    }

    fn tool_result_entry(id: &str, u: Usage) -> SessionEntry {
        SessionEntry::Message(SessionMessageEntry {
            kind: SessionMessageType::Marker,
            id: id.to_owned(),
            parent_id: None,
            timestamp: "2026-01-01T00:00:00Z".into(),
            message: AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
                role: ToolResultRole::ToolResult,
                tool_call_id: "call-1".into(),
                tool_name: "read".into(),
                content: Vec::new(),
                details: None,
                is_error: false,
                usage: Some(u),
                nested_calls: None,
                timestamp: 0,
                duration_ms: None,
            })),
            raw_message: None,
        })
    }

    fn usage_entry(id: &str, u: Usage) -> SessionEntry {
        SessionEntry::Usage(UsageEntry {
            kind: UsageEntryType::Marker,
            id: id.to_owned(),
            parent_id: None,
            timestamp: "2026-01-01T00:00:00Z".into(),
            kind_name: "aux".into(),
            provider: "test".into(),
            model: "test-1".into(),
            usage: u,
            note: None,
            raw_entry: None,
        })
    }

    fn full_scan_stats(entries: &[SessionEntry]) -> SessionStats {
        let mut stats = SessionStats {
            usage_totals: create_usage_totals(),
            latest_cache_hit_rate: None,
        };
        for entry in entries {
            FooterComponent::accumulate_entry_stats(&mut stats, entry);
        }
        stats
    }

    #[test]
    fn stats_cache_hits_increments_switches_truncates_and_invalidates() {
        let mgr1 = Arc::new(MockManager::new(
            "sess-1",
            vec![
                assistant_entry("e1", usage(100, 40, 200, 100, 0.01)),
                tool_result_entry("e2", usage(20, 5, 0, 0, 0.002)),
            ],
        ));
        let active_mgr = Arc::new(Mutex::new(Arc::clone(&mgr1)));
        let fast_key = Arc::new(Mutex::new(None));
        let mut footer = FooterComponent::from_parts(
            Box::new(SwitchableSession {
                manager: Arc::clone(&active_mgr),
                fast_key: Arc::clone(&fast_key),
            }),
            Arc::new(MockFooterData),
        );

        // 1. Initial render: full scan of 2 entries.
        let initial = footer.get_session_stats();
        assert_eq!(initial, full_scan_stats(&mgr1.entries.lock().unwrap()));
        assert_eq!(footer.stats_entries_scanned, 2);

        // 2. Cache hit: repeated call scans 0 entries.
        let hit = footer.get_session_stats();
        assert_eq!(hit, initial);
        assert_eq!(footer.stats_entries_scanned, 2);

        // 3. Fast-key cache hit: skips get_entries() entirely when key matches.
        *fast_key.lock().unwrap() = Some(("sess-1".into(), 2, Some("e2".into())));
        let _ = footer.get_session_stats(); // populates fast_key (still scans 0 entries)
        assert_eq!(footer.stats_entries_scanned, 2);
        let calls_before = mgr1.get_entries_calls.load(AtomicOrdering::SeqCst);
        let fast_hit = footer.get_session_stats();
        assert_eq!(fast_hit, initial);
        assert_eq!(
            mgr1.get_entries_calls.load(AtomicOrdering::SeqCst),
            calls_before,
            "fast_key cache hit must not call get_entries()"
        );

        // 4. Incremental append: push 2 entries -> scans ONLY the 2 new entries!
        *fast_key.lock().unwrap() = Some(("sess-1".into(), 4, Some("e4".into())));
        {
            let mut entries = mgr1.entries.lock().unwrap();
            entries.push(usage_entry("e3", usage(10, 2, 0, 0, 0.001)));
            entries.push(assistant_entry("e4", usage(50, 30, 150, 0, 0.02)));
        }
        let after_append = footer.get_session_stats();
        assert_eq!(after_append, full_scan_stats(&mgr1.entries.lock().unwrap()));
        assert_eq!(
            footer.stats_entries_scanned, 4,
            "append of 2 entries must scan only the 2 delta entries (2 + 2 = 4)"
        );

        // 5. Append assistant with 0 prompt tokens resets latest_cache_hit_rate to None.
        *fast_key.lock().unwrap() = Some(("sess-1".into(), 5, Some("e5".into())));
        mgr1.entries
            .lock()
            .unwrap()
            .push(assistant_entry("e5", usage(0, 10, 0, 0, 0.001)));
        let zero_prompt = footer.get_session_stats();
        assert_eq!(zero_prompt, full_scan_stats(&mgr1.entries.lock().unwrap()));
        assert_eq!(zero_prompt.latest_cache_hit_rate, None);
        assert_eq!(footer.stats_entries_scanned, 5);

        // 6. Truncation: drop back to 1 entry -> full recompute of 1 entry.
        *fast_key.lock().unwrap() = None;
        mgr1.entries.lock().unwrap().truncate(1);
        let truncated = footer.get_session_stats();
        assert_eq!(truncated, full_scan_stats(&mgr1.entries.lock().unwrap()));
        assert_eq!(footer.stats_entries_scanned, 6);

        // 7. Explicit invalidate(): mutating in place without changing count/id is picked up.
        mgr1.entries.lock().unwrap()[0] = assistant_entry("e1", usage(500, 100, 500, 0, 0.05));
        // Before invalidate, cache still returns old value.
        assert_eq!(footer.get_session_stats(), truncated);
        assert_eq!(footer.stats_entries_scanned, 6);
        Component::invalidate(&mut footer);
        let invalidated = footer.get_session_stats();
        assert_eq!(invalidated, full_scan_stats(&mgr1.entries.lock().unwrap()));
        assert_eq!(footer.stats_entries_scanned, 7);

        // 8. Session switch: new session_id cleanly recomputes.
        let mgr2 = Arc::new(MockManager::new(
            "sess-2",
            vec![
                assistant_entry("s2-1", usage(300, 60, 100, 0, 0.03)),
                usage_entry("s2-2", usage(40, 10, 0, 0, 0.004)),
            ],
        ));
        *active_mgr.lock().unwrap() = Arc::clone(&mgr2);
        let switched = footer.get_session_stats();
        assert_eq!(switched, full_scan_stats(&mgr2.entries.lock().unwrap()));
        assert_eq!(footer.stats_entries_scanned, 9);
    }
}
