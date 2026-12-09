//! `core/project-trust.ts` 的决策表测试（TS 侧没有直接测试；七步判定 + 回调语义）。
//!
//! 覆盖：
//! 1. `trustOverride`；
//! 2. 无需要信任的资源；
//! 3. 扩展事件（`trusted === "yes"` / `remember` / 错误回调 / 无结果回退）；
//! 4. trust store 决定；
//! 5. `defaultProjectTrust`；
//! 6. 无 UI；
//! 7. UI 选择与 `saveProjectTrustPromptResult`。另测提示文案逐字。

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_config::auth::lock::{LockGuard, acquire_lock_sync_with_retry};
use kiana_config::settings::schema::DefaultProjectTrust;
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_config::trust::project_trust::{
    EmitProjectTrustResult, ProjectTrustContext, ProjectTrustEmitter, ProjectTrustEvent,
    ProjectTrustEventError, ProjectTrustEventOutcome, ProjectTrustUi, ResolveProjectTrustedOptions,
    format_project_trust_prompt, resolve_project_trusted, save_project_trust_prompt_result,
};
use tempfile::TempDir;

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 创建带 trust-requiring 资源的项目目录。
fn project_with_resources(temp_dir: &TempDir) -> String {
    let cwd = temp_dir.path().join("project");
    fs::create_dir_all(cwd.join(".kiana")).unwrap();
    fs::write(cwd.join(".kiana").join("settings.json"), "{}").unwrap();
    path_string(&cwd)
}

fn agent_dir(temp_dir: &TempDir) -> String {
    let dir = temp_dir.path().join("agent");
    fs::create_dir_all(&dir).unwrap();
    path_string(&dir)
}

#[derive(Default)]
struct RecordingUi {
    selected: Option<String>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

#[async_trait(?Send)]
impl ProjectTrustUi for RecordingUi {
    async fn select(&self, title: &str, options: Vec<String>) -> Option<String> {
        self.calls
            .lock()
            .unwrap()
            .push((title.to_string(), options));
        self.selected.clone()
    }
}

struct StaticEmitter {
    outcome: EmitProjectTrustResult,
}

#[async_trait(?Send)]
impl ProjectTrustEmitter for StaticEmitter {
    async fn emit_project_trust(&self, event: ProjectTrustEvent) -> EmitProjectTrustResult {
        assert!(!event.cwd.is_empty());
        self.outcome.clone()
    }
}

fn base_options(cwd: String, trust_store: ProjectTrustStore) -> ResolveProjectTrustedOptions {
    ResolveProjectTrustedOptions {
        cwd,
        trust_store,
        trust_override: None,
        default_project_trust: None,
        project_trust_context: ProjectTrustContext::default(),
        emit_project_trust: None,
        on_extension_error: None,
    }
}

/// 1. trustOverride 优先于一切
#[tokio::test]
async fn trust_override_wins_over_everything() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_with_resources(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));

    let mut options = base_options(cwd.clone(), store.clone());
    options.trust_override = Some(true);
    options.default_project_trust = Some(DefaultProjectTrust::Never);
    assert!(resolve_project_trusted(options).await.unwrap());

    let mut options = base_options(cwd, store);
    options.trust_override = Some(false);
    options.default_project_trust = Some(DefaultProjectTrust::Always);
    assert!(!resolve_project_trusted(options).await.unwrap());
}

/// 2. 没有需要信任的项目资源时直接 true
#[tokio::test]
async fn returns_true_without_trust_requiring_resources() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = path_string(&temp_dir.path().join("plain"));
    fs::create_dir_all(&cwd).unwrap();
    let mut options = base_options(cwd, ProjectTrustStore::new(&agent_dir(&temp_dir)));
    options.default_project_trust = Some(DefaultProjectTrust::Never);
    assert!(resolve_project_trusted(options).await.unwrap());
}

#[tokio::test]
async fn no_resources_short_circuits_without_reading_trust_store() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = temp_dir.path().join("project");
    fs::create_dir(&cwd).unwrap();
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));
    fs::write(store.trust_path(), "{not-json").unwrap();

    let options = || {
        let mut options = base_options(path_string(&cwd), store.clone());
        options.default_project_trust = Some(DefaultProjectTrust::Ask);
        options
    };
    assert_eq!(resolve_project_trusted(options()).await, Ok(true));

    let agents = cwd.join(".kiana").join("agents");
    fs::create_dir_all(&agents).unwrap();
    fs::write(agents.join("x.md"), "# 模拟项目代理").unwrap();
    let error = resolve_project_trusted(options()).await.unwrap_err();
    assert!(error.message.contains("Expected property name"), "{error}");
    fs::remove_dir_all(cwd.join(".kiana")).unwrap();

    fs::write(cwd.join("AGENTS.md"), "# 模拟项目指令").unwrap();
    let error = resolve_project_trusted(options()).await.unwrap_err();
    assert!(error.message.contains("Expected property name"), "{error}");
}

/// 3. 扩展事件：yes/no、remember、错误回调、无结果回退
#[tokio::test]
async fn extension_event_outcome_is_applied() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_with_resources(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));

    // trusted === "yes" + remember → 写入 true
    let mut options = base_options(cwd.clone(), store.clone());
    options.emit_project_trust = Some(Arc::new(StaticEmitter {
        outcome: EmitProjectTrustResult {
            result: Some(ProjectTrustEventOutcome {
                trusted: "yes".to_string(),
                remember: Some(true),
            }),
            errors: Vec::new(),
        },
    }));
    assert!(resolve_project_trusted(options).await.unwrap());
    assert_eq!(store.get(&cwd).unwrap(), Some(true));

    // trusted === "no"（任意非 "yes"）+ remember → 写入 false
    let mut options = base_options(cwd.clone(), store.clone());
    options.emit_project_trust = Some(Arc::new(StaticEmitter {
        outcome: EmitProjectTrustResult {
            result: Some(ProjectTrustEventOutcome {
                trusted: "no".to_string(),
                remember: Some(true),
            }),
            errors: Vec::new(),
        },
    }));
    assert!(!resolve_project_trusted(options).await.unwrap());
    assert_eq!(store.get(&cwd).unwrap(), Some(false));

    // remember 不是 true（缺失 / false）→ 不写
    store.set(&cwd, None).unwrap();
    let mut options = base_options(cwd.clone(), store.clone());
    options.emit_project_trust = Some(Arc::new(StaticEmitter {
        outcome: EmitProjectTrustResult {
            result: Some(ProjectTrustEventOutcome {
                trusted: "yes".to_string(),
                remember: None,
            }),
            errors: Vec::new(),
        },
    }));
    assert!(resolve_project_trusted(options).await.unwrap());
    assert_eq!(store.get(&cwd).unwrap(), None);

    // 错误回调逐字
    let messages: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let messages_in_callback = Arc::clone(&messages);
    let mut options = base_options(cwd.clone(), store.clone());
    options.emit_project_trust = Some(Arc::new(StaticEmitter {
        outcome: EmitProjectTrustResult {
            result: None,
            errors: vec![ProjectTrustEventError {
                extension_path: "/ext/index.ts".to_string(),
                error: "boom".to_string(),
            }],
        },
    }));
    options.on_extension_error = Some(Arc::new(move |message: &str| {
        messages_in_callback
            .lock()
            .unwrap()
            .push(message.to_string());
    }));
    // 无结果 → 回退到 store / 默认值（这里默认 ask 且无 UI → false）
    options.default_project_trust = Some(DefaultProjectTrust::Ask);
    assert!(!resolve_project_trusted(options).await.unwrap());
    assert_eq!(
        *messages.lock().unwrap(),
        vec!["Extension \"/ext/index.ts\" project_trust error: boom".to_string()]
    );
}

/// 4. trust store 的最近决定优先于 defaultProjectTrust
#[tokio::test]
async fn stored_decision_wins_over_defaults() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_with_resources(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));
    store.set(&cwd, Some(true)).unwrap();

    let mut options = base_options(cwd.clone(), store.clone());
    options.default_project_trust = Some(DefaultProjectTrust::Never);
    assert!(resolve_project_trusted(options).await.unwrap());

    store.set(&cwd, Some(false)).unwrap();
    let mut options = base_options(cwd.clone(), store);
    options.default_project_trust = Some(DefaultProjectTrust::Always);
    assert!(!resolve_project_trusted(options).await.unwrap());
}

/// 5. defaultProjectTrust 的 always / never
#[tokio::test]
async fn default_project_trust_setting_is_applied() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_with_resources(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));

    let mut options = base_options(cwd.clone(), store.clone());
    options.default_project_trust = Some(DefaultProjectTrust::Always);
    assert!(resolve_project_trusted(options).await.unwrap());

    let mut options = base_options(cwd, store);
    options.default_project_trust = Some(DefaultProjectTrust::Never);
    assert!(!resolve_project_trusted(options).await.unwrap());
}

/// 6. ask + 无 UI → false
#[tokio::test]
async fn ask_without_ui_returns_false() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_with_resources(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));
    let mut options = base_options(cwd, store);
    options.default_project_trust = Some(DefaultProjectTrust::Ask);
    options.project_trust_context = ProjectTrustContext {
        has_ui: true,
        ui: None,
    };
    assert!(!resolve_project_trusted(options).await.unwrap());
}

/// 7. UI 选择：保存 updates（会话级选项不写盘），取消 → false
#[tokio::test]
async fn ui_selection_saves_updates() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_with_resources(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));

    // 选择 "Trust"：写入 cwd=true。
    let ui = Arc::new(RecordingUi {
        selected: Some("Trust".to_string()),
        ..Default::default()
    });
    let mut options = base_options(cwd.clone(), store.clone());
    options.project_trust_context = ProjectTrustContext {
        has_ui: true,
        ui: Some(ui.clone()),
    };
    assert!(resolve_project_trusted(options).await.unwrap());
    assert_eq!(store.get(&cwd).unwrap(), Some(true));
    {
        let calls = ui.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, format_project_trust_prompt(&cwd));
        let expected_labels: Vec<String> = vec![
            "Trust".to_string(),
            format!(
                "Trust parent folder ({})",
                kiana_config::trust::manager::get_project_trust_parent_path(&cwd).unwrap()
            ),
            "Trust (this session only)".to_string(),
            "Do not trust".to_string(),
            "Do not trust (this session only)".to_string(),
        ];
        assert_eq!(calls[0].1, expected_labels);
    }

    // "Do not trust"：写入 cwd=false（先清掉上一例保存的决定，让流程走到 UI）。
    store.set(&cwd, None).unwrap();
    let ui = Arc::new(RecordingUi {
        selected: Some("Do not trust".to_string()),
        ..Default::default()
    });
    let mut options = base_options(cwd.clone(), store.clone());
    options.project_trust_context = ProjectTrustContext {
        has_ui: true,
        ui: Some(ui),
    };
    assert!(!resolve_project_trusted(options).await.unwrap());
    assert_eq!(store.get(&cwd).unwrap(), Some(false));

    // 会话级选项：updates 为空，不写盘。
    let trust_ui = Arc::new(RecordingUi {
        selected: Some("Trust (this session only)".to_string()),
        ..Default::default()
    });
    store.set(&cwd, None).unwrap();
    let mut options = base_options(cwd.clone(), store.clone());
    options.project_trust_context = ProjectTrustContext {
        has_ui: true,
        ui: Some(trust_ui),
    };
    assert!(resolve_project_trusted(options).await.unwrap());
    assert_eq!(store.get(&cwd).unwrap(), None);

    // 取消（select 返回 None）→ false，不写盘。
    let ui = Arc::new(RecordingUi {
        selected: None,
        ..Default::default()
    });
    let mut options = base_options(cwd.clone(), store.clone());
    options.project_trust_context = ProjectTrustContext {
        has_ui: true,
        ui: Some(ui),
    };
    assert!(!resolve_project_trusted(options).await.unwrap());
    assert_eq!(store.get(&cwd).unwrap(), None);
}

/// formatProjectTrustPrompt 逐字
#[test]
fn formats_the_project_trust_prompt_verbatim() {
    assert_eq!(
        format_project_trust_prompt("/work/project"),
        "Trust project folder?\n/work/project\n\nThis allows kiana to load .kiana settings and resources, install missing project packages, and execute project extensions."
    );
    // 黄金文件（Node 生成）交叉验证。
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/trust/prompt.json")).unwrap();
    assert_eq!(
        format_project_trust_prompt("/work/project"),
        fixture["prompt"].as_str().unwrap()
    );
}

/// saveProjectTrustPromptResult：updates 为空时不写盘
#[test]
fn save_project_trust_prompt_result_only_writes_non_empty_updates() {
    let temp_dir = TempDir::new().unwrap();
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));
    let session_only = kiana_config::trust::manager::ProjectTrustOption {
        label: "Trust (this session only)".to_string(),
        trusted: true,
        updates: Vec::new(),
        saved_path: None,
    };
    save_project_trust_prompt_result(&store, &session_only).unwrap();
    assert!(!Path::new(store.trust_path()).exists());
}

/// 在选择回调内占用锁，让第 4 步能读到信任存储，第 7 步写入时才失败。
struct LockOnSelectUi {
    target: String,
    held: Mutex<Option<LockGuard>>,
    selected: Option<String>,
}

#[async_trait(?Send)]
impl ProjectTrustUi for LockOnSelectUi {
    async fn select(&self, _title: &str, _options: Vec<String>) -> Option<String> {
        let target = Path::new(&self.target);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        *self.held.lock().unwrap() = Some(acquire_lock_sync_with_retry(target).unwrap());
        self.selected.clone()
    }
}

#[tokio::test]
async fn ui_selection_propagates_trust_store_write_failure() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_with_resources(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));
    let ui = Arc::new(LockOnSelectUi {
        target: store.trust_path().to_owned(),
        held: Mutex::new(None),
        selected: Some("Trust".to_string()),
    });
    let mut options = base_options(cwd.clone(), store.clone());
    options.project_trust_context = ProjectTrustContext {
        has_ui: true,
        ui: Some(ui),
    };

    let error = resolve_project_trusted(options)
        .await
        .expect_err("saving the UI selection must fail while the lock is held");
    assert!(
        error.message.contains("Lock file is already being held"),
        "unexpected trust store write error: {}",
        error.message
    );

    assert_eq!(store.get(&cwd).unwrap(), None);
}

/// agents-only 项目：只有 `.kiana/agents/x.md`，没有 settings.json。
fn project_agents_only(temp_dir: &TempDir) -> String {
    let cwd = temp_dir.path().join("project");
    let agents = cwd.join(".kiana").join("agents");
    fs::create_dir_all(&agents).unwrap();
    fs::write(agents.join("x.md"), "# 模拟项目代理").unwrap();
    path_string(&cwd)
}

#[tokio::test]
async fn agents_only_project_follows_the_seven_step_order() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_agents_only(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));

    for (decision, default) in [
        (true, DefaultProjectTrust::Never),
        (false, DefaultProjectTrust::Always),
    ] {
        let mut options = base_options(cwd.clone(), store.clone());
        options.trust_override = Some(decision);
        options.default_project_trust = Some(default);
        assert_eq!(
            resolve_project_trusted(options).await,
            Ok(decision),
            "override must win for cwd {cwd}"
        );
    }

    let mut options = base_options(cwd.clone(), store.clone());
    options.default_project_trust = Some(DefaultProjectTrust::Never);
    assert_eq!(
        resolve_project_trusted(options).await,
        Ok(false),
        "agents must trigger the trust check for cwd {cwd}"
    );

    let mut options = base_options(cwd.clone(), store.clone());
    options.default_project_trust = Some(DefaultProjectTrust::Ask);
    assert_eq!(
        resolve_project_trusted(options).await,
        Ok(false),
        "Ask without UI must deny cwd {cwd}"
    );

    let mut options = base_options(cwd.clone(), store.clone());
    options.emit_project_trust = Some(Arc::new(StaticEmitter {
        outcome: EmitProjectTrustResult {
            result: Some(ProjectTrustEventOutcome {
                trusted: "yes".to_string(),
                remember: Some(true),
            }),
            errors: Vec::new(),
        },
    }));
    assert_eq!(
        resolve_project_trusted(options).await,
        Ok(true),
        "extension must grant trust for cwd {cwd}"
    );
    assert_eq!(
        store.get(&cwd),
        Ok(Some(true)),
        "extension must persist trust for cwd {cwd}"
    );
}

#[tokio::test]
async fn stored_decision_wins_over_defaults_for_agents_only_projects() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_agents_only(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));

    for (decision, default) in [
        (true, DefaultProjectTrust::Never),
        (false, DefaultProjectTrust::Always),
    ] {
        store.set(&cwd, Some(decision)).unwrap();
        let mut options = base_options(cwd.clone(), store.clone());
        options.default_project_trust = Some(default);
        assert_eq!(
            resolve_project_trusted(options).await,
            Ok(decision),
            "stored decision must win for cwd {cwd}"
        );
        assert_eq!(
            store.get(&cwd),
            Ok(Some(decision)),
            "stored decision must be preserved for cwd {cwd}"
        );
    }
}

#[tokio::test]
async fn inherits_parent_decision_and_trust_parent_writes_parent_removing_child() {
    use kiana_config::trust::manager::{get_project_trust_parent_path, normalize_cwd};

    {
        let temp_dir = TempDir::new().unwrap();
        let parent = temp_dir.path().join("trusted-parent");
        let child = parent.join("project");
        fs::create_dir_all(&child).unwrap();
        fs::write(parent.join("AGENTS.md"), "# 父目录指令\n").unwrap();
        let cwd = path_string(&child);
        let parent_string = path_string(&parent);
        let store = ProjectTrustStore::new(&agent_dir(&temp_dir));
        store.set(&parent_string, Some(false)).unwrap();

        let entry = store
            .get_entry(&cwd)
            .unwrap()
            .unwrap_or_else(|| panic!("missing inherited entry for cwd {cwd}"));
        assert_eq!(
            entry.path,
            normalize_cwd(&parent_string),
            "unexpected inherited path for cwd {cwd}"
        );
        assert!(
            !entry.decision,
            "expected an inherited denial for cwd {cwd}, got {entry:?}"
        );
        assert_eq!(
            store.get(&cwd),
            Ok(Some(false)),
            "child must inherit the parent denial for cwd {cwd}"
        );

        let mut options = base_options(cwd.clone(), store);
        options.default_project_trust = Some(DefaultProjectTrust::Always);
        assert_eq!(
            resolve_project_trusted(options).await,
            Ok(false),
            "inherited denial must override Always for cwd {cwd}"
        );
    }

    // 使用空白存储和默认 Ask，让判定进入选择器。
    let temp_dir = TempDir::new().unwrap();
    let parent = temp_dir.path().join("trusted-parent");
    let child = parent.join("project");
    fs::create_dir_all(&child).unwrap();
    fs::write(parent.join("AGENTS.md"), "# 父目录指令\n").unwrap();
    let cwd = path_string(&child);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));
    let parent_label = format!(
        "Trust parent folder ({})",
        get_project_trust_parent_path(&cwd).unwrap()
    );
    let ui = Arc::new(RecordingUi {
        selected: Some(parent_label.clone()),
        ..Default::default()
    });
    let mut options = base_options(cwd.clone(), store.clone());
    options.project_trust_context = ProjectTrustContext {
        has_ui: true,
        ui: Some(ui.clone()),
    };
    assert_eq!(
        resolve_project_trusted(options).await,
        Ok(true),
        "trusting the parent must grant trust for cwd {cwd}"
    );
    {
        let calls = ui.calls.lock().unwrap();
        assert_eq!(
            calls.len(),
            1,
            "unexpected UI calls for cwd {cwd}: {calls:?}"
        );
        assert!(
            calls[0].1.contains(&parent_label),
            "missing parent option {parent_label:?} for cwd {cwd}: {calls:?}"
        );
    }

    let written = fs::read_to_string(store.trust_path()).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written)
        .unwrap_or_else(|error| panic!("invalid trust.json for cwd {cwd}: {error}; {written:?}"));
    let object = parsed
        .as_object()
        .unwrap_or_else(|| panic!("expected a trust.json object for cwd {cwd}: {written:?}"));
    let parent_key = normalize_cwd(&path_string(&parent));
    let child_key = normalize_cwd(&cwd);
    assert_eq!(
        object.get(&parent_key),
        Some(&serde_json::Value::Bool(true)),
        "missing persisted trust for parent {parent_key} of cwd {cwd}: {written:?}"
    );
    assert!(
        !object.contains_key(&child_key),
        "unexpected child key for cwd {cwd}: {written:?}"
    );
    assert!(
        !written.contains(&format!("\"{child_key}\"")),
        "unexpected child key in trust.json for cwd {cwd}: {written:?}"
    );

    let entry = store
        .get_entry(&cwd)
        .unwrap()
        .unwrap_or_else(|| panic!("missing inherited entry for cwd {cwd}: {written:?}"));
    assert_eq!(
        entry.path, parent_key,
        "unexpected inherited path for cwd {cwd}: {written:?}"
    );
    assert!(
        entry.decision,
        "expected inherited trust for cwd {cwd}, got {entry:?}: {written:?}"
    );
    assert_eq!(
        store.get(&cwd),
        Ok(Some(true)),
        "child must inherit persisted parent trust for cwd {cwd}: {written:?}"
    );

    store.set(&cwd, Some(false)).unwrap();
    let mut options = base_options(cwd.clone(), store);
    options.default_project_trust = Some(DefaultProjectTrust::Always);
    assert_eq!(
        resolve_project_trusted(options).await,
        Ok(false),
        "nearest child denial must win for cwd {cwd}"
    );
}

#[tokio::test]
async fn session_only_selection_leaves_no_trust_file() {
    for (label, decision) in [
        ("Trust (this session only)", true),
        ("Do not trust (this session only)", false),
    ] {
        let temp_dir = TempDir::new().unwrap();
        let cwd = project_agents_only(&temp_dir);
        let store = ProjectTrustStore::new(&agent_dir(&temp_dir));
        let ui = Arc::new(RecordingUi {
            selected: Some(label.to_string()),
            ..Default::default()
        });
        let mut options = base_options(cwd.clone(), store.clone());
        options.project_trust_context = ProjectTrustContext {
            has_ui: true,
            ui: Some(ui.clone()),
        };

        assert_eq!(
            resolve_project_trusted(options).await,
            Ok(decision),
            "unexpected session decision for {label:?} in cwd {cwd}"
        );
        let calls = ui.calls.lock().unwrap();
        assert_eq!(
            calls.len(),
            1,
            "unexpected UI calls for cwd {cwd}: {calls:?}"
        );
        assert!(
            calls[0].1.iter().any(|option| option == label),
            "missing session option {label:?} for cwd {cwd}: {calls:?}"
        );
        assert!(
            !Path::new(store.trust_path()).exists(),
            "{label:?} created trust file {} for cwd {cwd}",
            store.trust_path()
        );
        assert_eq!(
            store.get(&cwd),
            Ok(None),
            "{label:?} must not persist a decision for cwd {cwd}"
        );
    }
}

#[tokio::test]
async fn trust_file_bytes_stay_stable_after_persisted_trust() {
    use kiana_config::trust::manager::normalize_cwd;

    let temp_dir = TempDir::new().unwrap();
    let cwd = project_agents_only(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));
    let ui = Arc::new(RecordingUi {
        selected: Some("Trust".to_string()),
        ..Default::default()
    });
    let mut options = base_options(cwd.clone(), store.clone());
    options.project_trust_context = ProjectTrustContext {
        has_ui: true,
        ui: Some(ui),
    };

    assert_eq!(
        resolve_project_trusted(options).await,
        Ok(true),
        "selecting Trust must grant trust for cwd {cwd}"
    );
    let written = fs::read_to_string(store.trust_path()).unwrap();
    assert_eq!(
        written,
        format!("{{\n  \"{}\": true\n}}\n", normalize_cwd(&cwd)),
        "trust.json bytes changed for cwd {cwd}"
    );
    assert_eq!(
        store.get(&cwd),
        Ok(Some(true)),
        "selecting Trust must persist trust for cwd {cwd}: {written:?}"
    );
}

#[tokio::test]
async fn extension_event_applies_and_remembers_for_agents_only_projects() {
    let temp_dir = TempDir::new().unwrap();
    let cwd = project_agents_only(&temp_dir);
    let store = ProjectTrustStore::new(&agent_dir(&temp_dir));

    for (trusted, remember, decision) in [("yes", true, true), ("no", false, false)] {
        let mut options = base_options(cwd.clone(), store.clone());
        options.emit_project_trust = Some(Arc::new(StaticEmitter {
            outcome: EmitProjectTrustResult {
                result: Some(ProjectTrustEventOutcome {
                    trusted: trusted.to_string(),
                    remember: Some(remember),
                }),
                errors: Vec::new(),
            },
        }));
        assert_eq!(
            resolve_project_trusted(options).await,
            Ok(decision),
            "unexpected extension decision for {trusted:?} in cwd {cwd}"
        );
        assert_eq!(
            store.get(&cwd),
            Ok(Some(true)),
            "unexpected stored decision after {trusted:?} in cwd {cwd}"
        );
    }

    let messages = Arc::new(Mutex::new(Vec::new()));
    let messages_in_callback = Arc::clone(&messages);
    let mut options = base_options(cwd.clone(), store);
    options.emit_project_trust = Some(Arc::new(StaticEmitter {
        outcome: EmitProjectTrustResult {
            result: None,
            errors: vec![ProjectTrustEventError {
                extension_path: "/ext/index.ts".to_string(),
                error: "boom".to_string(),
            }],
        },
    }));
    options.on_extension_error = Some(Arc::new(move |message: &str| {
        messages_in_callback
            .lock()
            .unwrap()
            .push(message.to_string());
    }));
    options.default_project_trust = Some(DefaultProjectTrust::Ask);

    assert_eq!(
        resolve_project_trusted(options).await,
        Ok(true),
        "extension without a result must fall back to stored trust for cwd {cwd}"
    );
    assert_eq!(
        *messages.lock().unwrap(),
        ["Extension \"/ext/index.ts\" project_trust error: boom"],
        "unexpected extension error callback for cwd {cwd}"
    );
}
