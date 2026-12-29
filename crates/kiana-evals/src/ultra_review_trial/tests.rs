use super::*;

fn config(id: &str, input: f64, output: f64) -> serde_json::Value {
    json!({"providers":{"trial":{"baseUrl":"https://example.invalid/v1", "api":"openai-completions", "models":[{"id":id, "maxTokens":512, "cost":{"input":input,"output":output}}]}}})
}

#[test]
fn selection_is_explicit_and_unpriced_only_permitted_for_six() {
    let args = |id: &str, suite: &str, extra: &[&str]| {
        [
            vec![
                "program",
                "--isolated-model-dir",
                "dir",
                "trial",
                "--model-id",
                id,
                suite,
            ],
            extra.to_vec(),
        ]
        .concat()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    };
    for id in ["gpt-6-luna", "codex/gpt-6-luna"] {
        let input = args(id, "six", &["--accept-unpriced"]);
        let parsed = parse_cli(&input).unwrap();
        assert_eq!(parsed.model_id, id);
        assert_eq!(parsed.provider, "trial");
        assert!(parsed.unpriced);
    }
    for (id, suite, extra) in [
        ("other/gpt-6-luna", "six", vec!["--accept-unpriced"]),
        ("gpt-6-luna", "edge", vec!["--accept-unpriced"]),
        ("gpt-6-luna", "six", vec!["--other"]),
    ] {
        assert!(parse_cli(&args(id, suite, &extra)).is_err());
    }
}

#[test]
fn configuration_binds_route_pricing_and_output_limit() {
    let valid = config("codex/gpt-6-luna", 1.0, 1.0);
    assert!(safe_config(&valid, "trial", "codex/gpt-6-luna", false));
    assert!(!safe_config(&valid, "trial", "gpt-6-luna", false));
    assert!(!safe_config(&valid, "other", "codex/gpt-6-luna", false));
    assert!(!safe_config(&valid, "trial", "codex/gpt-6-luna", true));
    let mut unknown = config("gpt-6-luna", 0.0, 0.0);
    assert!(
        unknown["providers"]["trial"]["models"][0]
            .as_object_mut()
            .unwrap()
            .remove("cost")
            .is_some()
    );
    assert!(!safe_config(&unknown, "trial", "gpt-6-luna", false));
    assert!(safe_config(&unknown, "trial", "gpt-6-luna", true));
    let mut partial = config("gpt-6-luna", 0.0, 1.0);
    partial["providers"]["trial"]["models"][0]["cost"]["cacheRead"] = json!(0.0);
    assert!(!safe_config(&partial, "trial", "gpt-6-luna", true));
    assert!(!safe_config(&partial, "trial", "gpt-6-luna", false));
    for limit in [json!(0), json!(513), serde_json::Value::Null] {
        let mut bad = valid.clone();
        bad["providers"]["trial"]["models"][0]["maxTokens"] = limit;
        assert!(!safe_config(&bad, "trial", "codex/gpt-6-luna", false));
    }
    let mut wrong_api = valid.clone();
    wrong_api["providers"]["trial"]["api"] = json!("openai-responses");
    assert!(!safe_config(&wrong_api, "trial", "codex/gpt-6-luna", false));
}

#[test]
fn model_configuration_rejects_embedded_credentials_and_unknown_fields() {
    let valid = config("gpt-6-luna", 1.0, 1.0);
    for endpoint in [
        "https://user:secret@example.invalid/v1",
        "https://example.invalid/v1?token=secret",
        "https://example.invalid/secret",
    ] {
        let mut invalid = valid.clone();
        invalid["providers"]["trial"]["baseUrl"] = json!(endpoint);
        assert!(!safe_config(&invalid, "trial", "gpt-6-luna", false));
    }
    for field in ["apiKey", "auth", "headers", "samplingParams", "baseUrl"] {
        let mut invalid = valid.clone();
        invalid["providers"]["trial"]["models"][0][field] = json!("secret");
        assert!(!safe_config(&invalid, "trial", "gpt-6-luna", false));
    }
}

/// Constructs the actual Work and freezes its plan without a provider,
/// model request, candidate, or synthetic executor.
#[tokio::test(flavor = "current_thread")]
async fn offline_work_prerequisites_accept_the_trial_contract() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let root = tempfile::tempdir().unwrap();
            let cwd = root.path().to_string_lossy().into_owned();
            let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                credentials: Some(Arc::new(InMemoryCredentialStore::new())),
                models_store: Some(Arc::new(InMemoryModelsStore::new())),
                models_path: ModelsPathOption::Disabled,
                allow_model_network: false,
                refresh_on_create: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
            let settings = SettingsManager::in_memory(Default::default());
            #[expect(clippy::arc_with_non_send_sync, reason = "single-threaded test")]
            let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                cwd: cwd.clone(),
                agent_dir: cwd.clone(),
                settings_manager: Some(settings.clone()),
                no_extensions: true,
                no_skills: true,
                no_prompt_templates: true,
                no_themes: true,
                no_context_files: true,
                ..Default::default()
            }));
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.clone()),
                agent_dir: Some(cwd.clone()),
                model_runtime: Some(runtime),
                skip_default_model_discovery: true,
                no_tools: Some(NoTools::All),
                session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
                settings_manager: Some(settings),
                resource_loader: Some(loader),
                memory_enabled_override: Some(false),
                continuity: Some(ContinuityOptions {
                    execution: false,
                    checkpoints: false,
                    background: false,
                    ..ContinuityOptions::new(root.path().join("continuity"))
                }),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            let work = prepare_work(&session).expect("trial prerequisites must be accepted");
            assert!(work.plan().is_some());
            session.dispose();
        })
        .await;
}
