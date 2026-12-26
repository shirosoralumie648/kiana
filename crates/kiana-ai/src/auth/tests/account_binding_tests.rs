//! 多账号绑定、在途请求归属、子任务继承、失效暂停、刷新与脱敏测试（#578）。

use std::sync::{Arc, Mutex};

use indexmap::IndexMap;

use crate::auth::account_binding::{
    AccountBookDocument, AccountSwitchConsent, BindingPolicy, ScopeBinding,
};
use crate::auth::account_redact::REDACTED;
use crate::auth::account_runtime::{AccountBindingRuntime, account_credential_key};
use crate::auth::account_store::AccountBoundCredentialStore;
use crate::auth::accounts::{
    AccountError, AccountRecord, AccountRegistration, AccountState, AuthSource, AuthType,
    BillingAttribution, BillingUnknownReason, UpstreamRoute,
};
use crate::auth::credential_store::InMemoryCredentialStore;
use crate::auth::types::{
    ApiKeyCredential, AuthOperationOptions, Credential, CredentialStore, OAuthCredential,
};

fn memory_store() -> Arc<dyn CredentialStore> {
    Arc::new(InMemoryCredentialStore::new())
}

fn api_key(key: &str) -> Credential {
    Credential::ApiKey(ApiKeyCredential {
        key: Some(key.to_string()),
        env: None,
        extra: IndexMap::new(),
    })
}

fn api_key_with_email(key: &str, email: &str) -> Credential {
    let mut extra = IndexMap::new();
    extra.insert(
        "email".to_string(),
        serde_json::Value::String(email.to_string()),
    );
    Credential::ApiKey(ApiKeyCredential {
        key: Some(key.to_string()),
        env: None,
        extra,
    })
}

fn oauth(access: &str, refresh: &str, account: &str) -> Credential {
    let mut extra = IndexMap::new();
    extra.insert(
        "accountId".to_string(),
        serde_json::Value::String(account.to_string()),
    );
    Credential::OAuth(OAuthCredential {
        access: access.to_string(),
        refresh: refresh.to_string(),
        expires: 0.0,
        extra,
    })
}

async fn register_pair(runtime: &mut AccountBindingRuntime) -> (AccountRecord, AccountRecord) {
    let a = runtime
        .register_account(
            AccountRegistration::stored(
                "acme",
                "工作",
                api_key_with_email("sk-work-123456", "same@example.com"),
            )
            .with_email("same@example.com"),
        )
        .await
        .unwrap();
    let b = runtime
        .register_account(
            AccountRegistration::stored(
                "acme",
                "个人",
                api_key_with_email("sk-personal-123456", "same@example.com"),
            )
            .with_email("same@example.com"),
        )
        .await
        .unwrap();
    let a_record = runtime.registry().account(&a.account_id).unwrap().clone();
    let b_record = runtime.registry().account(&b.account_id).unwrap().clone();
    (a_record, b_record)
}

#[tokio::test]
async fn fixed_binding_is_not_affected_by_default_changes() {
    let store = memory_store();
    let mut runtime = AccountBindingRuntime::new(Arc::clone(&store));
    let (a, b) = register_pair(&mut runtime).await;
    runtime.set_default_account("acme", &a.account_id).unwrap();
    runtime
        .bind_scope(
            "delegate-a",
            "acme",
            BindingPolicy::Fixed {
                account_id: a.account_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(
        runtime
            .resolve_account_for_scope("delegate-a", "acme")
            .unwrap()
            .account_id,
        a.account_id
    );

    runtime.set_default_account("acme", &b.account_id).unwrap();
    let fixed = runtime
        .resolve_account_for_scope("delegate-a", "acme")
        .unwrap();
    assert_eq!(fixed.account_id, a.account_id);
    assert_eq!(fixed.alias, "工作");

    runtime
        .bind_scope_follow_default("new-session", "acme")
        .unwrap();
    let fresh = runtime
        .resolve_account_for_scope("new-session", "acme")
        .unwrap();
    assert_eq!(fresh.account_id, b.account_id);
    assert_eq!(fresh.alias, "个人");

    let document = runtime.export_document();
    let restored = AccountBindingRuntime::from_document(Arc::clone(&store), document).unwrap();
    assert_eq!(
        restored
            .resolve_account_for_scope("delegate-a", "acme")
            .unwrap()
            .account_id,
        a.account_id
    );
    assert_eq!(
        restored
            .resolve_account_for_scope("new-session", "acme")
            .unwrap()
            .account_id,
        b.account_id
    );
}

#[tokio::test]
async fn switching_account_keeps_in_flight_request_owner_and_requires_consent() {
    let mut runtime = AccountBindingRuntime::new(memory_store());
    let (a, b) = register_pair(&mut runtime).await;
    runtime.set_default_account("acme", &a.account_id).unwrap();
    runtime
        .bind_scope(
            "session-a",
            "acme",
            BindingPolicy::Fixed {
                account_id: a.account_id.clone(),
            },
        )
        .unwrap();
    let in_flight = runtime.begin_request("session-a", "acme").await.unwrap();
    assert_eq!(in_flight.account_id, a.account_id);

    let implicit = runtime
        .switch_scope_account(
            "session-a",
            "acme",
            &b.account_id,
            AccountSwitchConsent::Implicit,
        )
        .unwrap_err();
    assert!(matches!(
        implicit,
        AccountError::ExplicitConsentRequired { .. }
    ));
    let wrong_alias = runtime
        .switch_scope_account(
            "session-a",
            "acme",
            &b.account_id,
            AccountSwitchConsent::ExplicitUserApproved {
                target_alias: "工作".to_string(),
            },
        )
        .unwrap_err();
    assert!(matches!(
        wrong_alias,
        AccountError::ExplicitConsentRequired { .. }
    ));

    let view = runtime
        .switch_scope_account(
            "session-a",
            "acme",
            &b.account_id,
            AccountSwitchConsent::ExplicitUserApproved {
                target_alias: "个人".to_string(),
            },
        )
        .unwrap();
    assert_eq!(view.account.account_id, b.account_id);

    let snapshot = runtime.request_snapshot(&in_flight.request_id).unwrap();
    assert_eq!(snapshot.account_id, a.account_id);
    assert_eq!(snapshot.alias, "工作");

    let next = runtime.begin_request("session-a", "acme").await.unwrap();
    assert_eq!(next.account_id, b.account_id);
    assert!(runtime.finish_request(&in_flight.request_id).is_some());
    assert_eq!(runtime.in_flight_count(), 1);
}

#[tokio::test]
async fn child_scope_inherits_parent_account_and_stays_pinned() {
    let mut runtime = AccountBindingRuntime::new(memory_store());
    let (a, b) = register_pair(&mut runtime).await;
    runtime.set_default_account("acme", &a.account_id).unwrap();
    runtime
        .bind_scope(
            "parent",
            "acme",
            BindingPolicy::Fixed {
                account_id: a.account_id.clone(),
            },
        )
        .unwrap();
    let child = runtime
        .bind_child_scope("parent", "child-1", "acme")
        .unwrap();
    assert!(child.inherited);
    assert_eq!(child.inherited_from.as_deref(), Some("parent"));
    assert_eq!(child.account.account_id, a.account_id);

    runtime
        .switch_scope_account(
            "parent",
            "acme",
            &b.account_id,
            AccountSwitchConsent::ExplicitUserApproved {
                target_alias: "个人".to_string(),
            },
        )
        .unwrap();
    assert_eq!(
        runtime
            .resolve_account_for_scope("child-1", "acme")
            .unwrap()
            .account_id,
        a.account_id
    );
    runtime.set_default_account("acme", &b.account_id).unwrap();
    assert_eq!(
        runtime
            .resolve_account_for_scope("child-1", "acme")
            .unwrap()
            .account_id,
        a.account_id
    );

    runtime
        .bind_scope_follow_default("parent-follow", "acme")
        .unwrap();
    let child2 = runtime
        .bind_child_scope("parent-follow", "child-2", "acme")
        .unwrap();
    assert_eq!(child2.account.account_id, b.account_id);
    runtime.set_default_account("acme", &a.account_id).unwrap();
    assert_eq!(
        runtime
            .resolve_account_for_scope("child-2", "acme")
            .unwrap()
            .account_id,
        b.account_id
    );
    assert!(matches!(
        runtime
            .bind_child_scope("parent", "child-1", "acme")
            .unwrap_err(),
        AccountError::ScopeAlreadyBound(_)
    ));
}

#[tokio::test]
async fn invalid_credential_pauses_instead_of_switching_channel() {
    let inner = memory_store();
    inner
        .modify(
            "acme",
            Box::new(|_| Box::pin(async { Ok(Some(api_key("sk-legacy-channel-0001"))) })),
            AuthOperationOptions::default(),
        )
        .await
        .unwrap();
    let mut runtime = AccountBindingRuntime::new(Arc::clone(&inner));
    let (a, _b) = register_pair(&mut runtime).await;
    runtime.set_default_account("acme", &a.account_id).unwrap();
    runtime
        .bind_scope(
            "session-a",
            "acme",
            BindingPolicy::Fixed {
                account_id: a.account_id.clone(),
            },
        )
        .unwrap();
    runtime
        .invalidate_account("acme", &a.account_id, "token revoked")
        .unwrap();

    let paused = runtime
        .begin_request("session-a", "acme")
        .await
        .unwrap_err();
    assert!(paused.is_paused());
    assert!(matches!(paused, AccountError::Paused { .. }));

    let shared = Arc::new(Mutex::new(runtime));
    let bound = AccountBoundCredentialStore::new(Arc::clone(&shared), "session-a");
    let error = bound
        .read("acme", AuthOperationOptions::default())
        .await
        .unwrap_err();
    assert_eq!(error.name, "AccountPaused");
    assert!(error.message.contains("已暂停"));
}

#[tokio::test]
async fn missing_credential_pauses_instead_of_fallback() {
    let inner = memory_store();
    inner
        .modify(
            "acme",
            Box::new(|_| Box::pin(async { Ok(Some(api_key("sk-legacy-channel-0002"))) })),
            AuthOperationOptions::default(),
        )
        .await
        .unwrap();
    let mut runtime = AccountBindingRuntime::new(Arc::clone(&inner));
    let a = runtime
        .register_account(AccountRegistration::stored(
            "acme",
            "工作",
            api_key("sk-account-a-123456"),
        ))
        .await
        .unwrap();
    runtime.set_default_account("acme", &a.account_id).unwrap();
    runtime
        .bind_scope(
            "session-a",
            "acme",
            BindingPolicy::Fixed {
                account_id: a.account_id.clone(),
            },
        )
        .unwrap();
    inner
        .delete(
            &account_credential_key("acme", &a.account_id),
            AuthOperationOptions::default(),
        )
        .await
        .unwrap();
    let err = runtime
        .begin_request("session-a", "acme")
        .await
        .unwrap_err();
    assert!(err.is_paused());
    let shared = Arc::new(Mutex::new(runtime));
    let bound = AccountBoundCredentialStore::new(Arc::clone(&shared), "session-a");
    let error = bound
        .read("acme", AuthOperationOptions::default())
        .await
        .unwrap_err();
    assert_eq!(error.name, "AccountPaused");
    assert!(error.message.contains("凭据不存在"));
}

#[tokio::test]
async fn refreshing_credentials_keeps_account_identity() {
    let mut runtime = AccountBindingRuntime::new(memory_store());
    let a = runtime
        .register_account(AccountRegistration::stored(
            "acme",
            "工作",
            oauth("access-old-111111", "refresh-old-111111", "acct-1"),
        ))
        .await
        .unwrap();
    runtime.set_default_account("acme", &a.account_id).unwrap();
    runtime
        .bind_scope(
            "session-a",
            "acme",
            BindingPolicy::Fixed {
                account_id: a.account_id.clone(),
            },
        )
        .unwrap();
    let refreshed = runtime
        .refresh_credential(
            "acme",
            &a.account_id,
            oauth("access-new-222222", "refresh-new-222222", "acct-1"),
        )
        .await
        .unwrap();
    assert_eq!(refreshed.account_id, a.account_id);
    assert_eq!(refreshed.alias, "工作");
    assert_eq!(refreshed.state, AccountState::Active);
    assert_eq!(
        runtime
            .resolve_account_for_scope("session-a", "acme")
            .unwrap()
            .account_id,
        a.account_id
    );
    let credential = runtime
        .credential_for_account("acme", &a.account_id)
        .await
        .unwrap();
    let oauth_credential = credential.as_oauth().unwrap();
    assert_eq!(oauth_credential.access, "access-new-222222");
    assert_eq!(oauth_credential.refresh, "refresh-new-222222");

    let redacted = runtime.redact_text(
        "old access-old-111111 refresh-old-111111 new access-new-222222 refresh-new-222222",
    );
    assert!(!redacted.contains("access-old-111111"));
    assert!(!redacted.contains("refresh-old-111111"));
    assert!(!redacted.contains("access-new-222222"));
    assert!(!redacted.contains("refresh-new-222222"));
    assert!(redacted.contains(REDACTED));
}

#[tokio::test]
async fn bound_store_modify_refreshes_without_changing_identity() {
    let inner = memory_store();
    let mut runtime = AccountBindingRuntime::new(Arc::clone(&inner));
    let a = runtime
        .register_account(AccountRegistration::stored(
            "acme",
            "工作",
            oauth("access-old-333333", "refresh-old-333333", "acct-1"),
        ))
        .await
        .unwrap();
    runtime.set_default_account("acme", &a.account_id).unwrap();
    runtime
        .bind_scope(
            "session-a",
            "acme",
            BindingPolicy::Fixed {
                account_id: a.account_id.clone(),
            },
        )
        .unwrap();
    let shared = Arc::new(Mutex::new(runtime));
    let bound = AccountBoundCredentialStore::new(Arc::clone(&shared), "session-a");
    let result = bound
        .modify(
            "acme",
            Box::new(|_current| {
                Box::pin(async {
                    Ok(Some(oauth(
                        "access-new-444444",
                        "refresh-new-444444",
                        "acct-1",
                    )))
                })
            }),
            AuthOperationOptions::default(),
        )
        .await
        .unwrap();
    assert!(result.is_some());
    {
        let guard = shared.lock().unwrap();
        let summary = guard.account_summary("acme", &a.account_id).unwrap();
        assert_eq!(summary.account_id, a.account_id);
        assert_eq!(summary.alias, "工作");
        assert_eq!(summary.auth_type, AuthType::OAuth);
        assert!(
            !guard
                .redact_text("access-new-444444")
                .contains("access-new-444444")
        );
    }
    let credential = bound
        .read("acme", AuthOperationOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(credential.as_oauth().unwrap().access, "access-new-444444");
}

#[tokio::test]
async fn bound_store_reads_only_bound_account_key() {
    let inner = memory_store();
    inner
        .modify(
            "other",
            Box::new(|_| Box::pin(async { Ok(Some(api_key("sk-legacy-other-0001"))) })),
            AuthOperationOptions::default(),
        )
        .await
        .unwrap();
    let mut runtime = AccountBindingRuntime::new(Arc::clone(&inner));
    let a = runtime
        .register_account(AccountRegistration::stored(
            "acme",
            "工作",
            api_key("sk-account-a-123456"),
        ))
        .await
        .unwrap();
    runtime.set_default_account("acme", &a.account_id).unwrap();
    runtime
        .bind_scope(
            "fixed",
            "acme",
            BindingPolicy::Fixed {
                account_id: a.account_id.clone(),
            },
        )
        .unwrap();
    runtime
        .register_account(AccountRegistration::stored(
            "bare",
            "无默认",
            api_key("sk-bare-123456"),
        ))
        .await
        .unwrap();
    let shared = Arc::new(Mutex::new(runtime));
    let fixed = AccountBoundCredentialStore::new(Arc::clone(&shared), "fixed");
    let credential = fixed
        .read("acme", AuthOperationOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        credential.as_api_key().unwrap().key.as_deref(),
        Some("sk-account-a-123456")
    );
    let plain = AccountBoundCredentialStore::new(Arc::clone(&shared), "plain");
    let legacy = plain
        .read("other", AuthOperationOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        legacy.as_api_key().unwrap().key.as_deref(),
        Some("sk-legacy-other-0001")
    );
    let infos = fixed.list(AuthOperationOptions::default()).await.unwrap();
    assert!(
        infos
            .iter()
            .all(|info| !info.provider_id.starts_with("account::"))
    );
    let error = plain
        .read("bare", AuthOperationOptions::default())
        .await
        .unwrap_err();
    assert_eq!(error.name, "AccountError");
    assert!(error.message.contains("没有默认账号"));
}

#[tokio::test]
async fn summaries_logs_and_checkpoints_redact_secrets() {
    let mut runtime = AccountBindingRuntime::new(memory_store());
    let a = runtime
        .register_account(
            AccountRegistration::stored("acme", "工作", api_key("sk-live-supersecret123456"))
                .with_email("same@example.com"),
        )
        .await
        .unwrap();
    assert!(!a.display_line().contains("sk-live-supersecret123456"));
    let debug_runtime = format!("{:?}", runtime);
    assert!(!debug_runtime.contains("sk-live-supersecret123456"));
    let debug_redactor = format!("{:?}", runtime.registry().redactor());
    assert!(!debug_redactor.contains("sk-live-supersecret123456"));
    assert!(debug_redactor.contains("secret_count"));

    let redacted = runtime.redact_text(
        "request Bearer sk-live-supersecret123456 key=sk-proj-abcdef123456 ghp_abcdefghijklmnop",
    );
    assert!(!redacted.contains("sk-live-supersecret123456"));
    assert!(!redacted.contains("sk-proj-abcdef123456"));
    assert!(!redacted.contains("ghp_abcdefghijklmnop"));
    assert!(!redacted.contains("Bearer sk-"));
    assert!(redacted.contains(REDACTED));

    let checkpoint = serde_json::json!({
        "apiKey": "sk-live-supersecret123456",
        "note": "using sk-live-supersecret123456",
        "nested": {"authorization": "Bearer abcdefghijklmnop", "count": 2}
    });
    let clean = runtime.redact_checkpoint(&checkpoint);
    let serialized = clean.to_string();
    assert!(!serialized.contains("sk-live-supersecret123456"));
    assert!(!serialized.contains("Bearer abcdefghijklmnop"));
    assert_eq!(
        clean["apiKey"],
        serde_json::Value::String(REDACTED.to_string())
    );
    assert_eq!(clean["nested"]["count"], serde_json::json!(2));

    let document_json = runtime.export_document().to_json_string();
    assert!(!document_json.contains("sk-live-supersecret123456"));
    assert!(!document_json.contains("sk-proj-abcdef123456"));
    assert!(document_json.contains("工作"));
}

#[tokio::test]
async fn forwarding_service_reports_unknown_billing() {
    let mut runtime = AccountBindingRuntime::new(memory_store());
    let forwarded = runtime
        .register_account(
            AccountRegistration::stored("acme", "转发", api_key("sk-forward-123456"))
                .with_email("same@example.com")
                .with_upstream_route(UpstreamRoute::ForwardingService {
                    name: "corp-gateway".to_string(),
                }),
        )
        .await
        .unwrap();
    assert!(!forwarded.billing_attribution.is_known());
    assert!(matches!(
        forwarded.billing_attribution,
        BillingAttribution::Unknown {
            reason: BillingUnknownReason::ForwardingService { .. }
        }
    ));
    let line = forwarded.display_line();
    assert!(line.contains("计费归属 未知"));
    assert!(line.contains("corp-gateway"));
    runtime
        .set_default_account("acme", &forwarded.account_id)
        .unwrap();
    runtime
        .bind_scope_follow_default("session-a", "acme")
        .unwrap();
    let view = runtime.scope_summary("session-a", "acme").unwrap();
    assert!(view.display_line().contains("未知"));
    let snapshot = runtime.begin_request("session-a", "acme").await.unwrap();
    assert!(snapshot.display_line().contains("未知"));

    let no_evidence = runtime
        .register_account(AccountRegistration::stored(
            "acme",
            "无证据",
            api_key("sk-noevidence-123456"),
        ))
        .await
        .unwrap();
    assert!(!no_evidence.billing_attribution.is_known());
    assert!(no_evidence.display_line().contains("未知"));
    let with_email = runtime
        .register_account(
            AccountRegistration::stored("acme", "有邮箱", api_key("sk-evidence-123456"))
                .with_email("same@example.com")
                .with_auth_source(AuthSource::Environment {
                    variable: "ACME_API_KEY".to_string(),
                }),
        )
        .await
        .unwrap();
    assert!(with_email.billing_attribution.is_known());
    assert!(with_email.display_line().contains("环境变量 ACME_API_KEY"));
}

#[test]
fn book_document_round_trips_and_rejects_invalid_documents() {
    let mut document = AccountBookDocument::default();
    document.accounts.push(AccountRecord {
        account_id: "acct_a".to_string(),
        provider_id: "acme".to_string(),
        alias: "工作".to_string(),
        email: Some("same@example.com".to_string()),
        auth_type: AuthType::ApiKey,
        auth_source: AuthSource::stored(AuthType::ApiKey),
        upstream_route: UpstreamRoute::Direct,
        stable_evidence: Some("same@example.com".to_string()),
        state: AccountState::Active,
        state_reason: None,
    });
    document
        .defaults
        .insert("acme".to_string(), "acct_a".to_string());
    document.scopes.push(ScopeBinding {
        scope_id: "session-a".to_string(),
        provider_id: "acme".to_string(),
        policy: BindingPolicy::Fixed {
            account_id: "acct_a".to_string(),
        },
        parent_scope: None,
        inherited: false,
    });
    let json = document.to_json_string();
    assert!(json.contains("\"version\": 1"));
    let parsed = AccountBookDocument::from_json_str(&json).unwrap();
    assert_eq!(parsed, document);
    assert_eq!(
        AccountBookDocument::from_json_str("  ").unwrap(),
        AccountBookDocument::default()
    );

    let mut unknown_version = document.clone();
    unknown_version.version = 2;
    assert!(matches!(
        unknown_version.validate().unwrap_err(),
        AccountError::UnsupportedVersion(2)
    ));

    let mut bad_default = document.clone();
    bad_default
        .defaults
        .insert("acme".to_string(), "acct_missing".to_string());
    assert!(matches!(
        bad_default.validate().unwrap_err(),
        AccountError::UnknownAccount { .. }
    ));

    let mut bad_scope = document.clone();
    bad_scope.scopes[0].policy = BindingPolicy::Fixed {
        account_id: "acct_missing".to_string(),
    };
    assert!(matches!(
        bad_scope.validate().unwrap_err(),
        AccountError::UnknownAccount { .. }
    ));

    let mut duplicate = document.clone();
    duplicate.accounts.push(document.accounts[0].clone());
    assert!(duplicate.validate().is_err());
    assert!(AccountBookDocument::from_json_str("{").is_err());
}
