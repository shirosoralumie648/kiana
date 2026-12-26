//! 账号绑定文档持久化测试（#578）。

use kiana_ai::auth::account_binding::{
    ACCOUNT_BOOK_VERSION, AccountBookDocument, BindingPolicy, ScopeBinding,
};
use kiana_ai::auth::accounts::{AccountRecord, AccountState, AuthSource, UpstreamRoute};
use kiana_ai::auth::types::AuthType;

use crate::auth::account_bindings::{
    ACCOUNT_BINDINGS_FILE_NAME, AccountBindingsStore, default_account_bindings_path,
};

fn sample_record(account_id: &str, alias: &str) -> AccountRecord {
    AccountRecord {
        account_id: account_id.to_string(),
        provider_id: "acme".to_string(),
        alias: alias.to_string(),
        email: Some("same@example.com".to_string()),
        auth_type: AuthType::ApiKey,
        auth_source: AuthSource::stored(AuthType::ApiKey),
        upstream_route: UpstreamRoute::Direct,
        stable_evidence: Some("same@example.com".to_string()),
        state: AccountState::Active,
        state_reason: None,
    }
}

fn sample_document() -> AccountBookDocument {
    let mut document = AccountBookDocument::default();
    document.accounts.push(sample_record("acct_a", "工作"));
    document.accounts.push(sample_record("acct_b", "个人"));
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
    document
}

#[test]
fn default_path_points_at_account_bindings_file() {
    let path = default_account_bindings_path();
    assert!(path.ends_with(ACCOUNT_BINDINGS_FILE_NAME));
    assert!(path.ends_with("account-bindings.json"));
}

#[test]
fn save_and_load_round_trip_without_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(ACCOUNT_BINDINGS_FILE_NAME);
    let store = AccountBindingsStore::new(path.to_string_lossy().into_owned());
    let document = sample_document();
    store.save(&document).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded, document);
    assert_eq!(loaded.version, ACCOUNT_BOOK_VERSION);
    assert_eq!(
        loaded.defaults.get("acme").map(String::as_str),
        Some("acct_a")
    );
    assert_eq!(loaded.scopes.len(), 1);

    let raw = std::fs::read_to_string(store.path()).unwrap();
    assert!(raw.contains("\"version\": 1"));
    assert!(raw.contains("工作"));
    assert!(!raw.contains("sk-"));
    assert!(!raw.contains("Bearer "));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store.path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn update_writes_inside_lock_and_propagates_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(ACCOUNT_BINDINGS_FILE_NAME);
    let store = AccountBindingsStore::new(path.to_string_lossy().into_owned());
    store.save(&sample_document()).unwrap();

    let updated = store
        .update(|document| {
            document
                .defaults
                .insert("acme".to_string(), "acct_b".to_string());
            document.scopes.push(ScopeBinding {
                scope_id: "child".to_string(),
                provider_id: "acme".to_string(),
                policy: BindingPolicy::Fixed {
                    account_id: "acct_b".to_string(),
                },
                parent_scope: Some("session-a".to_string()),
                inherited: true,
            });
            Ok(())
        })
        .unwrap();
    assert_eq!(
        updated.defaults.get("acme").map(String::as_str),
        Some("acct_b")
    );
    let loaded = store.load().unwrap();
    assert_eq!(loaded.scopes.len(), 2);
    assert!(loaded.scopes[1].inherited);

    let error = store
        .update(|document| {
            document
                .defaults
                .insert("acme".to_string(), "acct_missing".to_string());
            Ok(())
        })
        .unwrap_err();
    assert!(error.message.contains("找不到账号"));
    assert_eq!(
        store
            .load()
            .unwrap()
            .defaults
            .get("acme")
            .map(String::as_str),
        Some("acct_b")
    );
}

#[test]
fn empty_missing_and_malformed_files_are_handled() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(ACCOUNT_BINDINGS_FILE_NAME);
    let store = AccountBindingsStore::new(path.to_string_lossy().into_owned());
    assert_eq!(store.load().unwrap(), AccountBookDocument::default());

    std::fs::write(store.path(), "{}").unwrap();
    assert_eq!(store.load().unwrap(), AccountBookDocument::default());

    std::fs::write(store.path(), "  \n").unwrap();
    assert_eq!(store.load().unwrap(), AccountBookDocument::default());

    std::fs::write(store.path(), "{").unwrap();
    let malformed = store.load().unwrap_err();
    assert!(malformed.message.contains("无效"));

    std::fs::write(
        store.path(),
        "{\"version\": 99, \"accounts\": [], \"defaults\": {}, \"scopes\": []}",
    )
    .unwrap();
    let unsupported = store.load().unwrap_err();
    assert!(unsupported.message.contains("版本"));
}

#[test]
fn invalid_documents_are_rejected_before_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(ACCOUNT_BINDINGS_FILE_NAME);
    let store = AccountBindingsStore::new(path.to_string_lossy().into_owned());

    let mut duplicate_alias = sample_document();
    let mut second = sample_record("acct_c", "工作");
    second.email = Some("other@example.com".to_string());
    duplicate_alias.accounts.push(second);
    let error = store.save(&duplicate_alias).unwrap_err();
    assert!(error.message.contains("别名"));

    let mut bad_scope = sample_document();
    bad_scope.scopes[0].policy = BindingPolicy::Fixed {
        account_id: "acct_missing".to_string(),
    };
    let error = store.save(&bad_scope).unwrap_err();
    assert!(error.message.contains("找不到账号"));
    assert_eq!(store.load().unwrap(), AccountBookDocument::default());
}
