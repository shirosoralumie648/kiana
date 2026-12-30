use super::*;

#[tokio::test]
async fn legacy_cache_is_not_restored_or_conditionally_revalidated() {
    check_legacy_cache("openai", None).await;
    check_legacy_cache("openai", Some(1)).await;
    check_legacy_cache("my-gateway", Some(1)).await;
}

async fn check_legacy_cache(provider: &str, version: Option<u64>) {
    use kiana_ai::models::{InMemoryModelsStore, ModelsStore, ModelsStoreEntry};
    use wiremock::matchers::{header, header_exists, method, path};
    use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

    struct MissingEtag;
    impl Match for MissingEtag {
        fn matches(&self, request: &Request) -> bool {
            !header_exists("if-none-match").matches(request)
        }
    }

    let server = MockServer::start().await;
    let target =
        super::super::GatewayCatalog::new(provider, "openai-responses", false, &server.uri(), None)
            .unwrap();
    let auth = super::super::ModelAuth::default();
    let store = InMemoryModelsStore::default();
    let key = target.store_key(&auth).unwrap();
    let mut old = ModelsStoreEntry {
        etag: Some("old".into()),
        ..Default::default()
    };
    old.extra.insert("declared".into(), json!({}));
    if let Some(version) = version {
        old.extra.insert(DERIVATION_VERSION.into(), json!(version));
    }
    store
        .write(&key, old.clone(), Default::default())
        .await
        .unwrap();
    assert!(target.restore(&store, &auth, None).await.unwrap().is_none());
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(MissingEtag)
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "new")
                .set_body_json(
                    json!({"data":[{"id":"example"}, {"id":"small","context_window":8192}]}),
                ),
        )
        .expect(1)
        .mount(&server)
        .await;
    let fresh = target.fetch(&[], &auth, Some(&old)).await.unwrap();
    assert!(current_cache(&fresh));
    assert_eq!(fresh.models[0].model().context_window, None);
    assert_eq!(fresh.models[1].model().context_window, Some(8192));
    server.verify().await;
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("if-none-match", "new"))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    let unchanged = target.fetch(&[], &auth, Some(&fresh)).await.unwrap();
    assert!(current_cache(&unchanged));
    assert_eq!(unchanged.models[0].model().context_window, None);
    assert_eq!(unchanged.models[1].model().context_window, Some(8192));
    server.verify().await;
}

fn seed(id: &str, window: u64) -> Model {
    Model {
        id: id.into(),
        provider: "openai".into(),
        context_window: Some(window),
        ..Model::default()
    }
}

#[test]
fn dates_and_named_families_are_only_display_estimates() {
    let seeds = vec![
        seed("gpt-4.1", 1_000_000),
        seed("gpt-6-terra", 120_000),
        seed("gpt-5-terra", 80_000),
    ];
    assert_eq!(
        estimated_context("gpt-4.1-2025-04-14", "openai", &seeds),
        Some(1_000_000)
    );
    assert_eq!(
        estimated_context("gpt-6.1-terra", "openai", &seeds),
        Some(80_000)
    );
    assert_eq!(
        estimated_context("gpt-4.1-2025-02-29", "openai", &seeds),
        None
    );
    assert_eq!(
        estimated_context("gpt-4.1-mini-2025-04-14", "openai", &seeds),
        None
    );
    assert_eq!(estimated_context("gpt-6.2-astra", "openai", &seeds), None);
    assert_eq!(
        estimated_context("gpt-4.1-2025-04-14", "other", &seeds),
        None
    );
}

#[test]
fn unknown_models_never_acquire_family_reasoning() {
    let mut template = seed("gpt-6-terra", 120_000);
    template.reasoning = Some(true);
    let seeds = [template];
    let official = super::super::GatewayCatalog::new(
        "openai",
        "openai-responses",
        false,
        "https://api.openai.com/v1",
        None,
    )
    .unwrap();
    let custom = super::super::GatewayCatalog::new(
        "openai",
        "openai-responses",
        false,
        "https://example.test/v1",
        None,
    )
    .unwrap();
    for (id, target, mut metadata) in [
        (
            "gpt-6.1-terra",
            &official,
            CatalogMetadata {
                context_window: Some(64_000),
                ..Default::default()
            },
        ),
        ("gpt-6.1-terra", &custom, CatalogMetadata::default()),
        ("gpt-6.1-astra", &official, CatalogMetadata::default()),
    ] {
        let mut model = AnyModel::Chat(Model {
            id: id.into(),
            provider: "openai".into(),
            ..Default::default()
        });
        metadata.finalize(
            &mut model,
            id,
            target,
            &super::super::ModelAuth::default(),
            &seeds,
            false,
        );
        assert_eq!(model.model().reasoning, None);
    }
}

#[test]
fn estimates_never_become_effective_limits_and_explicit_values_win() {
    let target = super::super::GatewayCatalog::new(
        "openai",
        "openai-responses",
        false,
        "https://api.openai.com/v1",
        None,
    )
    .unwrap();
    let seeds = vec![seed("gpt-4.1", 1_000_000)];
    let mut meta = CatalogMetadata::default();
    meta.estimate_for(
        "gpt-4.1-2025-04-14",
        &target,
        &super::super::ModelAuth::default(),
        &seeds,
    );
    let mut model = AnyModel::Chat(Model::default());
    meta.apply(match &mut model {
        AnyModel::Chat(m) => m,
        _ => unreachable!(),
    });
    meta.clear_fallback(&mut model);
    assert_eq!(model.model().context_window, None);
    assert_eq!(meta.estimated_context_window, Some(1_000_000));
    assert_eq!(model.model().cost.input, 0.0);
    let mut explicit = CatalogMetadata {
        context_window: Some(32_000),
        ..Default::default()
    };
    explicit.estimate_for(
        "gpt-4.1-2025-04-14",
        &target,
        &super::super::ModelAuth::default(),
        &seeds,
    );
    assert_eq!(explicit.estimated_context_window, None);
    let mut model = Model::default();
    explicit.apply(&mut model);
    assert_eq!(model.context_window, Some(32_000));
    let mut auth = super::super::ModelAuth::default();
    auth.base_url = Some("https://example.test/v1".into());
    let mut other = CatalogMetadata::default();
    other.estimate_for("gpt-4.1-2025-04-14", &target, &auth, &seeds);
    assert_eq!(other.estimated_context_window, None);
}

#[test]
fn listing_preserves_explicit_evidence_and_keeps_estimates_out_of_model() {
    use std::collections::HashMap;
    let target = super::super::GatewayCatalog::new(
        "openai",
        "openai-responses",
        false,
        "https://api.openai.com/v1",
        None,
    )
    .unwrap();
    let seeds = [AnyModel::Chat(seed("gpt-4.1", 1_000_000))];
    let rows = vec![
        json!({"id":"gpt-4.1-2025-04-14"}),
        json!({"id":"gpt-4.1-2025-04-15", "context_window":32000, "reasoning":false, "capabilities":{"tools":false}}),
        json!({"id":"gpt-4.1-2025-04-16", "type":"embedding"}),
    ];
    let mut declared = HashMap::new();
    let models = super::super::catalog_models(
        &rows,
        &target,
        &seeds,
        &super::super::ModelAuth::default(),
        &mut declared,
    )
    .unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].model().context_window, None);
    assert_eq!(models[0].model().cost.input, 0.0);
    assert_eq!(
        declared["gpt-4.1-2025-04-14"].estimated_context_window,
        Some(1_000_000)
    );
    assert_eq!(models[1].model().context_window, Some(32_000));
    assert_eq!(models[1].model().reasoning, Some(false));
    assert_eq!(
        models[1].model().compat.as_ref().unwrap()["supportsTools"],
        false
    );
    assert_eq!(
        declared["gpt-4.1-2025-04-15"].estimated_context_window,
        None
    );
}

#[test]
fn estimated_remote_clears_projected_fallback_without_changing_raw_data() {
    let meta = CatalogMetadata {
        estimated_context_window: Some(1_000_000),
        ..Default::default()
    };
    let raw = json!({"id": "gpt-4.1-2025-04-14", "extension": {"kept": true}});
    let mut remote = AnyModel::Remote {
        model: Model {
            context_window: Some(8192),
            ..Model::default()
        },
        json: raw.clone(),
    };
    meta.clear_fallback(&mut remote);
    assert_eq!(remote.model().context_window, None);
    match remote {
        AnyModel::Remote { json, .. } => assert_eq!(json, raw),
        _ => panic!("expected remote model"),
    }
}
