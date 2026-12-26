use std::time::Duration;

use async_trait::async_trait;
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemorySelector, MemoryService, MemoryStore,
    MemoryType, RecallCandidate, RecallConfig, RecallSession, RecallStrategy, ScopePaths,
    WriteBatch, WriteSource, estimate_tokens,
};

fn service(dir: &tempfile::TempDir) -> MemoryService {
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path().join("memory"));
    MemoryService::trusted(MemoryStore::open(paths, MemoryConfig::default()).unwrap())
}

fn add(service: &MemoryService, name: &str, description: &str, body: &str) -> String {
    let report = service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                name,
                description,
                MemoryType::User,
                body,
            )),
            WriteSource::Tool,
        )
        .unwrap();
    report.applied.into_iter().next().unwrap().id
}

#[tokio::test]
async fn chinese_query_recalls_all_relevant_titles_and_bodies_before_shared_character_noise() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let title = add(&service, "扭矩校准记录", "操作手册", "采用标准测量流程。");
    let body = add(&service, "设备备忘", "班组交接", "扭矩校准在周五完成。");
    add(&service, "扭力监控", "远程告警", "设备状态正常。");
    let config = RecallConfig {
        max_selected: 2,
        ..RecallConfig::default()
    };

    let report = RecallSession::new()
        .recall(service.store(), "扭矩校准", None, &config)
        .await
        .unwrap();

    assert_eq!(report.strategy, RecallStrategy::Heuristic);
    let ids: Vec<_> = report.selected.iter().map(|memory| &memory.id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&&title));
    assert!(ids.contains(&&body));
    let message = report.message.unwrap().content;
    assert!(message.contains("扭矩校准在周五完成。"));
    assert!(!message.contains("扭力监控"));
}

struct UnavailableSelector;

#[async_trait]
impl MemorySelector for UnavailableSelector {
    async fn select(
        &self,
        _query: &str,
        _candidates: &[RecallCandidate],
    ) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
        Err("provider unavailable".into())
    }
}

#[tokio::test]
async fn mixed_query_recalls_description_and_body_after_provider_error() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let description = add(&service, "问题笔记", "修复 CI 工件缓存", "记录了复盘结论。");
    let body = add(
        &service,
        "Build log",
        "Verification diary",
        "CI 工件缓存已修复。",
    );
    add(&service, "发布计划", "上线时间", "明早部署。");

    let manifest = service.store().scan_manifest().unwrap();
    let report = RecallSession::new()
        .recall_from_manifest(
            manifest,
            "ci 工件缓存",
            Some(&UnavailableSelector),
            &RecallConfig::default(),
        )
        .await
        .unwrap();

    assert_eq!(report.strategy, RecallStrategy::Heuristic);
    assert!(
        report
            .fallback_reason
            .unwrap()
            .contains("provider unavailable")
    );
    let ids: Vec<_> = report.selected.iter().map(|memory| &memory.id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&&description));
    assert!(ids.contains(&&body));
}

#[tokio::test]
async fn single_ideographs_japanese_korean_and_unicode_words_can_match_body() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let id = add(
        &service,
        "Field notes",
        "Language samples",
        "猫。設定変更。설정점검。ÁRBOL.",
    );

    for query in ["猫", "定変更", "정점", "árbol"] {
        let report = RecallSession::new()
            .recall(service.store(), query, None, &RecallConfig::default())
            .await
            .unwrap();
        assert_eq!(report.selected.len(), 1, "{query}");
        assert_eq!(report.selected[0].id, id, "{query}");
    }
}

#[test]
fn recall_token_estimation_buckets_cjk_words_numbers_and_code() {
    assert_eq!(estimate_tokens(""), 0);
    assert_eq!(estimate_tokens(&"数据".repeat(100)), 350);
    assert_eq!(estimate_tokens("設定値"), 6);
    assert_eq!(estimate_tokens("설정값"), 6);
    assert_eq!(estimate_tokens("𠀀"), 2);
    assert_eq!(estimate_tokens("记忆CI"), 5);
    assert_eq!(estimate_tokens("one two three"), 4);
    assert_eq!(estimate_tokens("1234567"), 3);
    assert_eq!(estimate_tokens("Vec2<T>"), 4);
}

#[tokio::test]
async fn oversized_cjk_memory_is_truncated_to_a_readable_prefix_within_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let body = "运行数据库迁移脚本，完成后核对记录。".repeat(120);
    let id = add(&service, "数据库迁移", "数据库操作手册", &body);
    let config = RecallConfig {
        token_budget: 140,
        ..RecallConfig::default()
    };
    let report = RecallSession::new()
        .recall(service.store(), "数据库迁移", None, &config)
        .await
        .unwrap();
    let message = report.message.unwrap();
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, id);
    let prefix = report.selected[0].body.strip_suffix('…').unwrap();
    assert!(prefix.len() < body.len());
    assert!(prefix.starts_with("运行数据库迁移脚本"));
    assert!(body.starts_with(prefix));
    assert!(message.content.contains(prefix));
    assert_eq!(report.tokens_estimated, estimate_tokens(&message.content));
    assert!((config.token_budget - 2..=config.token_budget).contains(&report.tokens_estimated));
}

#[tokio::test]
async fn chinese_query_filters_conversational_words_and_keeps_negation() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    add(&service, "工单留言", "用户请求", "请帮我处理工单。");
    let id = add(&service, "发布规范", "部署规约", "勿连接真实环境。");

    let report = RecallSession::new()
        .recall(
            service.store(),
            "请帮我：勿",
            None,
            &RecallConfig::default(),
        )
        .await
        .unwrap();
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, id);
}

struct DelayedSelector(String);

#[async_trait]
impl MemorySelector for DelayedSelector {
    async fn select(
        &self,
        _query: &str,
        _candidates: &[RecallCandidate],
    ) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
        tokio::time::sleep(Duration::from_millis(900)).await;
        Ok(vec![self.0.clone()])
    }
}

#[tokio::test]
async fn default_provider_timeout_allows_results_after_the_previous_800_ms_limit() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let id = add(&service, "CI", "Pipeline", "Build status");
    let config = RecallConfig::default();
    assert_eq!(config.provider_timeout, Duration::from_millis(2_500));

    let report = RecallSession::new()
        .recall(
            service.store(),
            "CI",
            Some(&DelayedSelector(id.clone())),
            &config,
        )
        .await
        .unwrap();

    assert_eq!(report.strategy, RecallStrategy::Model);
    assert!(report.fallback_reason.is_none());
    assert_eq!(report.selected[0].id, id);
}

fn one_item_config() -> RecallConfig {
    RecallConfig {
        max_selected: 1,
        ..RecallConfig::default()
    }
}

async fn heuristic_recall_one(service: &MemoryService, query: &str) -> kiana_memory::RecallReport {
    RecallSession::new()
        .recall_from_manifest(
            service.store().scan_manifest().unwrap(),
            query,
            Some(&UnavailableSelector),
            &one_item_config(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn fallback_prefers_trip_lodging_subject_over_generic_gift_cap() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    // Same MemoryType::User category, deliberately close in measure wording.
    let lodging = add(
        &service,
        "差旅住宿标准，每晚最多四百元",
        "财务制度",
        "出差住店报销按财务制度执行。",
    );
    let gift = add(
        &service,
        "节日礼品上限，每份两百元",
        "福利",
        "节日礼品额度按福利规定发放。",
    );

    let report = heuristic_recall_one(&service, "出差住店上限").await;
    assert_eq!(report.strategy, RecallStrategy::Heuristic);
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, lodging);
    assert_ne!(report.selected[0].id, gift);

    // Without the trip word, "住宿上限" still selects lodging.
    let report = heuristic_recall_one(&service, "住宿上限").await;
    assert_eq!(report.selected[0].id, lodging);

    // User-editable wording in name/description also hits directly without a model.
    let custom = add(&service, "出差打车报销叫法", "交通费", "打车票据留存。");
    let report = heuristic_recall_one(&service, "打车报销").await;
    assert_eq!(report.selected[0].id, custom);
}

#[tokio::test]
async fn fallback_keeps_upper_and_lower_limit_intent_apart() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let upper = add(
        &service,
        "差旅住宿标准，每晚最多四百元",
        "财务制度",
        "住宿上限规定，超出部分自理。",
    );
    add(
        &service,
        "节日礼品上限，每份两百元",
        "福利",
        "节日礼品额度。",
    );
    let lower = add(
        &service,
        "差旅住宿补贴下限规定",
        "财务制度",
        "住宿补贴下限按城市等级核定。",
    );

    let report = heuristic_recall_one(&service, "住宿补贴下限").await;
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, lower);
    assert_ne!(report.selected[0].id, upper);

    // Asking for the upper limit still returns the upper-limit rule, not the lower one.
    let report = heuristic_recall_one(&service, "住宿上限").await;
    assert_eq!(report.selected[0].id, upper);
}

#[tokio::test]
async fn fallback_distinguishes_cities_for_similar_trip_policies() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let beijing = add(
        &service,
        "北京差旅住宿上限",
        "华北财务制度",
        "北京出差住店每晚最多五百元。",
    );
    let shanghai = add(
        &service,
        "上海差旅住宿上限",
        "华东财务制度",
        "上海出差住店每晚最多六百五十元。",
    );

    assert_eq!(
        heuristic_recall_one(&service, "北京出差住店上限")
            .await
            .selected[0]
            .id,
        beijing
    );
    assert_eq!(
        heuristic_recall_one(&service, "上海出差住店上限")
            .await
            .selected[0]
            .id,
        shanghai
    );
}

#[tokio::test]
async fn generic_only_query_is_conservative_deterministic_and_subject_context_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let lodging = add(
        &service,
        "差旅住宿标准",
        "财务制度",
        "每晚最多四百元，这是上限规定。",
    );
    add(&service, "节日礼品上限", "福利", "每份两百元。");

    // Only a generic measure suffix with demonstratives: no panic, no strong
    // ungrounded confidence, and identical output on repeated calls.
    let first = heuristic_recall_one(&service, "那个上限").await;
    let second = heuristic_recall_one(&service, "那个上限").await;
    assert_eq!(first.selected.len(), 1);
    let first_ids: Vec<_> = first
        .selected
        .iter()
        .map(|m| (&m.id, m.relevance))
        .collect();
    let second_ids: Vec<_> = second
        .selected
        .iter()
        .map(|m| (&m.id, m.relevance))
        .collect();
    assert_eq!(first_ids, second_ids);
    assert!(first.selected.iter().all(|m| m.relevance < 5_000));

    // Existing recall APIs take only the query text (no conversation-history parameter).
    // When subject context is present in the query, it resolves the vague follow-up.
    let contextual = heuristic_recall_one(&service, "出差住宿那个上限").await;
    assert_eq!(contextual.selected[0].id, lodging);
}

#[tokio::test]
async fn fallback_matches_english_words_on_token_boundaries_not_substrings() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let notes = add(&service, "工作笔记", "日常记录", "I use Rust daily.");
    let trusted = add(&service, "Trusted contacts", "常用联系人", "常用联系人。");

    let report = heuristic_recall_one(&service, "rust").await;
    assert_eq!(report.strategy, RecallStrategy::Heuristic);
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, notes);
    assert_ne!(report.selected[0].id, trusted);
}

#[tokio::test]
async fn fallback_associates_direction_marker_with_requested_subject() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let beijing = add(
        &service,
        "北京住宿报销标准",
        "北京住宿报销标准",
        "北京住宿每晚不超过五百元，酒店最低评级为三星。",
    );
    let shanghai = add(
        &service,
        "上海住宿上限",
        "华东财务制度",
        "上海住宿每晚最多六百元。",
    );

    let report = heuristic_recall_one(&service, "北京住宿上限").await;
    assert_eq!(report.strategy, RecallStrategy::Heuristic);
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, beijing);
    assert_ne!(report.selected[0].id, shanghai);
}

#[tokio::test]
async fn fallback_does_not_treat_synonym_alias_as_extra_missing_fact() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let process = add(&service, "出差报销流程", "说明", "内容。");
    let invoice = add(&service, "出差报销发票", "说明", "内容。");
    let trip = add(&service, "差旅安排", "说明", "内容。");
    let config = RecallConfig {
        max_selected: 2,
        ..RecallConfig::default()
    };

    let report = RecallSession::new()
        .recall(
            service.store(),
            "出差报销",
            Some(&UnavailableSelector),
            &config,
        )
        .await
        .unwrap();
    assert_eq!(report.strategy, RecallStrategy::Heuristic);
    let ids: Vec<_> = report.selected.iter().map(|memory| &memory.id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&&process));
    assert!(ids.contains(&&invoice));
    assert!(!ids.contains(&&trip));
}

#[tokio::test]
async fn fallback_still_matches_long_cjk_synonym_expansion() {
    let dir = tempfile::tempdir().unwrap();
    let service = service(&dir);
    let equipment = add(&service, "办公设备", "采购记录", "计算机 采购清单。");
    add(&service, "餐饮安排", "后勤", "午餐菜单。");

    let report = heuristic_recall_one(&service, "电脑").await;
    assert_eq!(report.strategy, RecallStrategy::Heuristic);
    assert_eq!(report.selected.len(), 1);
    assert_eq!(report.selected[0].id, equipment);
}
