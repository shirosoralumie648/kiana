//! 四层记忆同步引擎的传输、访客审批和持久记忆验收。

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Arc;

use kiana_memory::sync_engine::{
    ConflictResolution, InMemorySyncRelay, MemorySyncEngine, MemorySyncTransport, ProposalQueue,
    PushOutcome, SyncAccess, SyncError, SyncRuntimeMode, SyncScope, SyncUpdate, SyncWrite,
};
use kiana_memory::sync_layers::{MemoryLayer, MemorySharingPolicy, MemorySyncEnvelope};
use kiana_memory::{
    DenyAllGate, MemoryConfig, MemoryEntry, MemoryEntryDraft, MemoryError, MemoryScope,
    MemoryService, MemoryStore, MemoryType, ScopePaths, WriteBatch, WriteSource, content_digest,
    read_audit, read_tombstones,
};

struct Device {
    _directory: tempfile::TempDir,
    memory: MemoryService,
}

impl Device {
    fn new(scope: MemoryScope) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let paths = ScopePaths::at_root(scope, directory.path().join("memory"));
        let store = MemoryStore::open(paths, MemoryConfig::default()).unwrap();
        Self {
            _directory: directory,
            memory: MemoryService::trusted(store),
        }
    }

    fn store(&self) -> &MemoryStore {
        self.memory.store()
    }

    fn add(&self, id: &str, body: &str) {
        self.memory
            .apply(WriteBatch::new().add(draft(id, body)), WriteSource::User)
            .unwrap();
    }

    fn replace(&self, id: &str, body: &str, updated_at_seconds: u64) {
        self.memory
            .apply(
                WriteBatch::new().replace(id, draft(id, body)),
                WriteSource::User,
            )
            .unwrap();
        let mut entry = self.store().read_entry(id).unwrap();
        entry.updated_at_ms = Some(updated_at_seconds * 1_000);
        std::fs::write(self.store().paths().entry_path(id), entry.to_file_bytes()).unwrap();
    }

    fn body(&self, id: &str) -> String {
        self.store().read_entry(id).unwrap().body
    }
}

fn policy() -> MemorySharingPolicy {
    MemorySharingPolicy {
        allow_user_global_sync: true,
        allowed_project_ids: BTreeSet::from(["team-a".into(), "team-b".into()]),
    }
}

fn account_engine(device: &str) -> MemorySyncEngine {
    MemorySyncEngine::new(
        SyncScope::Account,
        policy(),
        device,
        SyncRuntimeMode::Online,
        SyncAccess::ReadWrite,
    )
}

fn draft(id: &str, body: &str) -> MemoryEntryDraft {
    MemoryEntryDraft::new(id, "portable guidance", MemoryType::User, body)
}

fn envelope(
    id: &str,
    layer: MemoryLayer,
    project: Option<&str>,
    device: &str,
    body: &str,
) -> MemorySyncEnvelope {
    let entry = MemoryEntry::from_draft(draft(id, body), id.into(), 1);
    let payload = String::from_utf8(entry.to_file_bytes()).unwrap();
    MemorySyncEnvelope {
        entry_id: id.into(),
        layer,
        project_id: project.map(str::to_owned),
        device_id: device.into(),
        revision: 1,
        updated_at_ms: 1_765_000_000_000,
        content_sha256: content_digest(payload.as_bytes()),
        tombstone: false,
        payload: Some(payload),
    }
}

#[derive(Default)]
struct ObservedRelay {
    relay: InMemorySyncRelay,
    fetches: Vec<(SyncScope, u64)>,
    pushes: Vec<SyncWrite>,
    on_next_push: Option<SyncWrite>,
}

impl MemorySyncTransport for ObservedRelay {
    fn fetch_envelopes(
        &mut self,
        scope: &SyncScope,
        since_revision: u64,
    ) -> Result<Vec<SyncUpdate>, SyncError> {
        self.fetches.push((scope.clone(), since_revision));
        self.relay.fetch_envelopes(scope, since_revision)
    }

    fn push_envelope(&mut self, write: SyncWrite) -> Result<PushOutcome, SyncError> {
        if let Some(rival) = self.on_next_push.take() {
            assert!(matches!(
                self.relay.push_envelope(rival)?,
                PushOutcome::Applied
            ));
        }
        self.pushes.push(write.clone());
        self.relay.push_envelope(write)
    }
}

#[test]
fn outbound_filters_private_layers_paths_secrets_and_unapproved_projects() {
    use MemoryLayer::{DeviceLocal, EphemeralSession, ProjectShared, UserGlobal};

    let secret = "sk-abcdefghijklmnopqrstuvwxyz01234567";
    let entries = [
        envelope("portable", UserGlobal, None, "origin", "portable body"),
        envelope("device", DeviceLocal, None, "origin", "machine only"),
        envelope("ephemeral", EphemeralSession, None, "origin", "guest only"),
        envelope(
            "path",
            UserGlobal,
            None,
            "origin",
            "open /home/alex/private",
        ),
        envelope("secret", UserGlobal, None, "origin", secret),
        envelope(secret, UserGlobal, None, "origin", "secret in entry id"),
        envelope("project", ProjectShared, Some("team-c"), "origin", "body"),
    ];
    let account = account_engine("sender");
    let planned = account.plan_outbound(&entries);
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].entry_id, "portable");
    assert_eq!(planned[0].device_id, "sender");
    assert!(account_engine(secret).plan_outbound(&entries).is_empty());

    let project = MemorySyncEngine::new(
        SyncScope::Project("team-c".into()),
        policy(),
        "sender",
        SyncRuntimeMode::Online,
        SyncAccess::ReadWrite,
    );
    assert!(project.plan_outbound(&entries).is_empty());
}

#[test]
fn explicit_offline_makes_zero_transport_calls() {
    let device = Device::new(MemoryScope::User);
    device.add("local", "retained locally");
    let mut engine = MemorySyncEngine::new(
        SyncScope::Account,
        policy(),
        "sender",
        SyncRuntimeMode::Offline,
        SyncAccess::ReadWrite,
    );
    let mut relay = ObservedRelay::default();
    let report = engine
        .sync_once(
            &mut relay,
            Some(&device.memory),
            ConflictResolution::KeepLocal,
        )
        .unwrap();
    assert_eq!((report.fetched, report.pushed), (0, 0));
    assert!(relay.fetches.is_empty());
    assert!(relay.pushes.is_empty());
    assert_eq!(device.body("local"), "retained locally");
}

#[test]
fn environment_offline_overrides_online_mode() {
    const CHILD_FLAG: &str = "KIANA_SYNC_ENGINE_OFFLINE_TEST_CHILD";
    if std::env::var_os(CHILD_FLAG).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                test_name!("environment_offline_overrides_online_mode"),
            ])
            .env(CHILD_FLAG, "1")
            .env("KIANA_OFFLINE", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "{stdout}\n{stderr}");
        return;
    }

    let mut engine = account_engine("sender");
    let mut relay = ObservedRelay::default();
    engine
        .sync_once(&mut relay, None, ConflictResolution::KeepRemote)
        .unwrap();
    assert!(relay.fetches.is_empty());
    assert!(relay.pushes.is_empty());
}

#[test]
fn two_account_devices_sync_incrementally_with_independent_entry_revisions() {
    let desktop = Device::new(MemoryScope::User);
    let laptop = Device::new(MemoryScope::User);
    let mut desktop_engine = account_engine("desktop");
    let mut laptop_engine = account_engine("laptop");
    let mut relay = ObservedRelay::default();
    let resolve = ConflictResolution::KeepRemote;

    desktop.add("first", "first device content");
    let pushed = desktop_engine
        .sync_once(&mut relay, Some(&desktop.memory), resolve)
        .unwrap();
    assert_eq!(pushed.pushed, 1);
    let pulled = laptop_engine
        .sync_once(&mut relay, Some(&laptop.memory), resolve)
        .unwrap();
    assert_eq!((pulled.fetched, pulled.applied, pulled.pushed), (1, 1, 0));
    assert_eq!(laptop.body("first"), "first device content");

    desktop.add("second", "second device content");
    desktop_engine
        .sync_once(&mut relay, Some(&desktop.memory), resolve)
        .unwrap();
    let second_pull = laptop_engine
        .sync_once(&mut relay, Some(&laptop.memory), resolve)
        .unwrap();
    assert_eq!((second_pull.fetched, second_pull.applied), (1, 1));
    assert_eq!(laptop.body("second"), "second device content");
    assert_eq!(
        relay.fetches.last(),
        Some(&(SyncScope::Account, pulled.cursor))
    );
    assert!(second_pull.cursor > pulled.cursor);
    assert!(
        relay
            .pushes
            .iter()
            .all(|write| write.envelope.revision == 1)
    );

    let unchanged = laptop_engine
        .sync_once(&mut relay, Some(&laptop.memory), resolve)
        .unwrap();
    assert_eq!(
        (unchanged.fetched, unchanged.applied, unchanged.pushed),
        (0, 0, 0)
    );
    let audit = second_pull.to_json();
    let parsed: serde_json::Value = serde_json::from_str(&audit).unwrap();
    assert_eq!(parsed["pushed"].as_u64(), Some(0));
    assert!(!audit.contains("second device content"));
}

#[test]
fn inbound_sync_obeys_the_memory_gate_and_audits_the_retry() {
    let source = Device::new(MemoryScope::User);
    let receiver = Device::new(MemoryScope::User);
    let blocked = MemoryService::new(receiver.store().clone(), Arc::new(DenyAllGate::default()));
    let mut sender = account_engine("source");
    let mut recipient = account_engine("receiver");
    let mut relay = InMemorySyncRelay::default();
    let resolve = ConflictResolution::KeepRemote;
    source.add("rule", "body stays out of the audit log");
    sender
        .sync_once(&mut relay, Some(&source.memory), resolve)
        .unwrap();

    let error = recipient
        .sync_once(&mut relay, Some(&blocked), resolve)
        .unwrap_err();
    assert!(matches!(
        error,
        SyncError::Store(MemoryError::PermissionDenied { .. })
    ));
    assert!(receiver.store().list_entries().unwrap().is_empty());
    let retried = recipient
        .sync_once(&mut relay, Some(&receiver.memory), resolve)
        .unwrap();
    assert_eq!(retried.applied, 1);

    let audit_path = &receiver.store().paths().audit_path;
    let audit = read_audit(audit_path).unwrap();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0].outcome, "rejected");
    assert_eq!(audit[1].outcome, "applied");
    assert_eq!(audit[1].revision, Some(1));
    for record in audit {
        assert_eq!(record.source, "sync");
        assert_eq!(record.op, "add");
        assert_eq!(record.entry.as_deref(), Some("rule"));
    }
    assert!(
        !std::fs::read_to_string(audit_path)
            .unwrap()
            .contains("body stays out")
    );
}

#[test]
fn inbound_sync_isolates_an_occupied_topic_path() {
    let source = Device::new(MemoryScope::User);
    let receiver = Device::new(MemoryScope::User);
    let occupied = receiver.store().paths().entry_path("a-occupied");
    std::fs::create_dir(&occupied).unwrap();
    source.add("a-occupied", "cannot replace the directory");
    source.add("b-healthy", "eligible for the same sync round");
    let mut relay = InMemorySyncRelay::default();
    let resolve = ConflictResolution::KeepRemote;
    account_engine("sender")
        .sync_once(&mut relay, Some(&source.memory), resolve)
        .unwrap();
    let report = account_engine("recipient")
        .sync_once(&mut relay, Some(&receiver.memory), resolve)
        .unwrap();
    assert_eq!(report.applied, 1);
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(report.conflicts[0].entry_id, "a-occupied");
    assert_eq!(
        receiver.body("b-healthy"),
        "eligible for the same sync round"
    );
    assert!(occupied.is_dir());
}

#[test]
fn outbound_sync_prefers_explicit_entry_time_over_file_mtime() {
    let source = Device::new(MemoryScope::User);
    source.add("rule", "dated rule");
    let mut entry = source.store().read_entry("rule").unwrap();
    entry.created_at_ms = Some(10);
    entry.updated_at_ms = Some(20);
    let path = source.store().paths().entry_path("rule");
    std::fs::write(path, entry.to_file_bytes()).unwrap();

    let mut relay = ObservedRelay::default();
    account_engine("source")
        .sync_once(
            &mut relay,
            Some(&source.memory),
            ConflictResolution::KeepRemote,
        )
        .unwrap();
    assert_eq!(relay.pushes[0].envelope.updated_at_ms, 20);
}

#[test]
fn applying_a_remote_edit_records_the_base_for_the_next_pull() {
    let source = Device::new(MemoryScope::User);
    let receiver = Device::new(MemoryScope::User);
    let mut sender = account_engine("source");
    let mut recipient = account_engine("receiver");
    let mut relay = InMemorySyncRelay::default();
    let resolve = ConflictResolution::KeepLocal;
    source.add("rule", "initial remote content");
    for (index, expected) in ["initial remote content", "first update", "second update"]
        .into_iter()
        .enumerate()
    {
        if index != 0 {
            source.replace("rule", expected, 1_800_000_000);
        }
        sender
            .sync_once(&mut relay, Some(&source.memory), resolve)
            .unwrap();
        let report = recipient
            .sync_once(&mut relay, Some(&receiver.memory), resolve)
            .unwrap();
        assert_eq!((report.applied, report.pushed), (1, 0), "{expected}");
        assert!(report.conflicts.is_empty(), "{expected}");
        assert_eq!(receiver.body("rule"), expected);
    }
}

#[test]
fn restarting_keeps_the_base_for_an_unchanged_local_entry() {
    let source = Device::new(MemoryScope::User);
    let receiver = Device::new(MemoryScope::User);
    let mut sender = account_engine("source");
    let mut relay = ObservedRelay::default();
    let resolve = ConflictResolution::KeepLocal;
    source.add("rule", "initial revision");
    sender
        .sync_once(&mut relay, Some(&source.memory), resolve)
        .unwrap();
    account_engine("receiver")
        .sync_once(&mut relay, Some(&receiver.memory), resolve)
        .unwrap();

    source.replace("rule", "next remote revision", 1_800_000_000);
    sender
        .sync_once(&mut relay, Some(&source.memory), resolve)
        .unwrap();
    let reopened = MemoryStore::open_existing(
        receiver.store().paths().clone(),
        receiver.store().config().clone(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        reopened.read_entry("rule").unwrap().body,
        "initial revision"
    );
    let reopened = MemoryService::trusted(reopened);
    let report = account_engine("receiver")
        .sync_once(&mut relay, Some(&reopened), resolve)
        .unwrap();
    assert_eq!((report.applied, report.pushed), (1, 0));
    assert!(report.conflicts.is_empty());
    assert_eq!(
        reopened.store().read_entry("rule").unwrap().body,
        "next remote revision"
    );
    assert_eq!(relay.fetches.last(), Some(&(SyncScope::Account, 0)));
    assert_eq!(relay.pushes.len(), 2);
}

#[test]
fn readonly_views_respect_sharing_and_keep_the_project_store_unchanged() {
    let source = Device::new(MemoryScope::Project);
    let guest_device = Device::new(MemoryScope::Project);
    source.add("shared", "team-a memory");
    guest_device.add("guest-only", "local context");
    let scope = SyncScope::Project("team-a".into());
    let mut source_engine = MemorySyncEngine::new(
        scope.clone(),
        policy(),
        "source",
        SyncRuntimeMode::Online,
        SyncAccess::ReadWrite,
    );
    let mut relay = ObservedRelay::default();
    let resolve = ConflictResolution::KeepRemote;
    source_engine
        .sync_once(&mut relay, Some(&source.memory), resolve)
        .unwrap();

    for (scope, sharing, expected_visible) in [
        (scope.clone(), policy(), 1),
        (SyncScope::Project("team-b".into()), policy(), 0),
        (scope, MemorySharingPolicy::default(), 0),
    ] {
        let mut guest = MemorySyncEngine::new(
            scope,
            sharing,
            "guest",
            SyncRuntimeMode::EphemeralReadOnly,
            SyncAccess::ReadWrite,
        );
        let report = guest
            .sync_once(&mut relay, Some(&guest_device.memory), resolve)
            .unwrap();
        assert_eq!(guest.read_only_view().count(), expected_visible);
        assert_eq!(report.pushed, 0);
        assert!(guest_device.store().read_entry("shared").is_err());
    }
    assert_eq!(relay.fetches.len(), 3);
    assert_eq!(relay.pushes.len(), 1);
    assert_eq!(guest_device.body("guest-only"), "local context");
}

#[test]
fn durable_tombstone_wins_against_local_changes_and_old_or_rebased_packets() {
    let a = Device::new(MemoryScope::User);
    let b = Device::new(MemoryScope::User);
    let mut a_engine = account_engine("device-a");
    let mut b_engine = account_engine("device-b");
    let mut relay = InMemorySyncRelay::default();
    let resolve = ConflictResolution::KeepLocal;
    a.add("forgotten", "body that must disappear");
    a_engine
        .sync_once(&mut relay, Some(&a.memory), resolve)
        .unwrap();
    b_engine
        .sync_once(&mut relay, Some(&b.memory), resolve)
        .unwrap();
    let old = relay
        .fetch_envelopes(&SyncScope::Account, 0)
        .unwrap()
        .remove(0);

    b.replace("forgotten", "late local edit", 1_990_000_000);
    a.memory
        .forget(
            "forgotten",
            "user requested deletion",
            42,
            WriteSource::User,
        )
        .unwrap();
    a_engine
        .sync_once(&mut relay, Some(&a.memory), resolve)
        .unwrap();
    b_engine
        .sync_once(&mut relay, Some(&b.memory), resolve)
        .unwrap();
    assert!(b.store().read_entry("forgotten").is_err());
    let tombstone = relay
        .fetch_envelopes(&SyncScope::Account, 0)
        .unwrap()
        .remove(0);
    assert!(tombstone.envelope.tombstone);
    assert!(tombstone.envelope.payload.is_none());
    assert_eq!(
        tombstone.envelope.content_sha256,
        old.envelope.content_sha256
    );

    let mut forged = old.envelope.clone();
    forged.revision = tombstone.envelope.revision + 1;
    for (expected_revision, incoming) in [
        (0, old.envelope.clone()),
        (tombstone.envelope.revision, forged),
    ] {
        let result = relay.push_envelope(SyncWrite {
            expected_revision,
            envelope: incoming,
        });
        assert!(!matches!(result, Ok(PushOutcome::Applied)));
    }
    let records = read_tombstones(&b.store().paths().tombstone_path).unwrap();
    assert!(records.iter().any(|record| record.entry_id == "forgotten"));

    let mut restarted = account_engine("device-b");
    let mut replay = InMemorySyncRelay::default();
    replay
        .push_envelope(SyncWrite {
            expected_revision: 0,
            envelope: old.envelope,
        })
        .unwrap();
    restarted
        .sync_once(&mut replay, Some(&b.memory), resolve)
        .unwrap();
    assert!(b.store().read_entry("forgotten").is_err());
}

#[test]
fn remote_forget_never_pushes_cascading_descendants_from_the_stale_snapshot() {
    let source = Device::new(MemoryScope::User);
    let receiver = Device::new(MemoryScope::User);
    let mut sender = account_engine("source");
    let mut recipient = account_engine("receiver");
    let mut relay = ObservedRelay::default();
    let resolve = ConflictResolution::KeepLocal;
    source.add("m-parent", "shared parent");
    sender
        .sync_once(&mut relay, Some(&source.memory), resolve)
        .unwrap();
    recipient
        .sync_once(&mut relay, Some(&receiver.memory), resolve)
        .unwrap();
    let derived = |id| MemoryEntryDraft {
        derived_from: vec!["m-parent".into()],
        ..draft(id, "private descendant")
    };
    receiver
        .memory
        .apply(
            WriteBatch::new()
                .add(derived("a-descendant"))
                .add(derived("z-descendant")),
            WriteSource::User,
        )
        .unwrap();
    source
        .memory
        .forget("m-parent", "user requested deletion", 42, WriteSource::User)
        .unwrap();
    sender
        .sync_once(&mut relay, Some(&source.memory), resolve)
        .unwrap();

    let previous_pushes = relay.pushes.len();
    recipient
        .sync_once(&mut relay, Some(&receiver.memory), resolve)
        .unwrap();
    assert!(receiver.store().list_entries().unwrap().is_empty());
    assert!(
        relay.pushes[previous_pushes..]
            .iter()
            .all(|write| write.envelope.tombstone)
    );
    let records = read_tombstones(&receiver.store().paths().tombstone_path).unwrap();
    assert_eq!(records.len(), 3);
}

#[test]
fn concurrent_revisions_resolve_with_all_strategies() {
    use ConflictResolution::{KeepLocal, KeepRemote, MergePreferNewer};

    for (resolve, right_is_newer, winner) in [
        (KeepLocal, false, "right edit"),
        (KeepRemote, true, "left edit"),
        (MergePreferNewer, true, "right edit"),
        (MergePreferNewer, false, "left edit"),
    ] {
        let left = Device::new(MemoryScope::User);
        let right = Device::new(MemoryScope::User);
        let mut left_engine = account_engine("left");
        let mut right_engine = account_engine("right");
        let mut relay = InMemorySyncRelay::default();
        left.add("rule", "common base");
        left_engine
            .sync_once(&mut relay, Some(&left.memory), KeepLocal)
            .unwrap();
        right_engine
            .sync_once(&mut relay, Some(&right.memory), KeepLocal)
            .unwrap();
        left.replace("rule", "left edit", 1_800_000_000);
        let right_updated_at = if right_is_newer {
            1_900_000_000
        } else {
            1_700_000_000
        };
        right.replace("rule", "right edit", right_updated_at);

        left_engine
            .sync_once(&mut relay, Some(&left.memory), KeepLocal)
            .unwrap();
        let report = right_engine
            .sync_once(&mut relay, Some(&right.memory), resolve)
            .unwrap();
        assert_eq!(report.conflicts.len(), 1, "{resolve:?}");
        assert_eq!(right.body("rule"), winner, "{resolve:?}");
        left_engine
            .sync_once(&mut relay, Some(&left.memory), KeepLocal)
            .unwrap();
        assert_eq!(left.body("rule"), winner, "{resolve:?}");
        let current = relay
            .fetch_envelopes(&SyncScope::Account, 0)
            .unwrap()
            .remove(0);
        let expected_revision = if winner == "right edit" { 3 } else { 2 };
        assert_eq!(current.envelope.revision, expected_revision, "{resolve:?}");
        assert!(!report.to_json().contains("right edit"));
    }
}

#[test]
fn push_cas_race_reports_a_conflict_and_retries_without_losing_the_local_edit() {
    let device = Device::new(MemoryScope::User);
    device.add("rule", "local edition");
    let mut local = account_engine("local");
    let mut relay = ObservedRelay {
        on_next_push: Some(SyncWrite {
            expected_revision: 0,
            envelope: envelope(
                "rule",
                MemoryLayer::UserGlobal,
                None,
                "rival",
                "rival edition",
            ),
        }),
        ..ObservedRelay::default()
    };
    let resolve = ConflictResolution::KeepLocal;
    let first = local
        .sync_once(&mut relay, Some(&device.memory), resolve)
        .unwrap();
    assert!(!first.conflicts.is_empty());
    assert_eq!(device.body("rule"), "local edition");
    local
        .sync_once(&mut relay, Some(&device.memory), resolve)
        .unwrap();
    let committed = relay
        .relay
        .fetch_envelopes(&SyncScope::Account, 0)
        .unwrap()
        .remove(0);
    assert_eq!(committed.envelope.revision, 2);
    assert!(
        committed
            .envelope
            .payload
            .unwrap()
            .contains("local edition")
    );
}

#[test]
fn proposals_require_primary_approval_to_enter_the_store_or_relay() {
    let owner = Device::new(MemoryScope::User);
    let mut primary = account_engine("owner");
    let mut guest = MemorySyncEngine::new(
        SyncScope::Account,
        policy(),
        "visitor",
        SyncRuntimeMode::Online,
        SyncAccess::ProposeOnly,
    );
    let mut queue = ProposalQueue::default();
    let mut relay = ObservedRelay::default();
    let resolve = ConflictResolution::KeepRemote;
    let candidate = |id, body| envelope(id, MemoryLayer::UserGlobal, None, "visitor", body);
    let approved = guest
        .propose(&mut queue, &candidate("approved", "guest proposal"))
        .unwrap();
    let rejected = guest
        .propose(&mut queue, &candidate("rejected", "discard this"))
        .unwrap();
    assert_ne!(approved, rejected);
    assert_eq!(queue.pending().count(), 2);
    assert!(
        guest
            .approve_proposal(&mut queue, approved, &owner.memory)
            .is_err()
    );
    assert!(guest.reject_proposal(&mut queue, rejected).is_err());
    guest
        .sync_once(&mut relay, Some(&owner.memory), resolve)
        .unwrap();
    assert_eq!(queue.pending().count(), 2);
    assert!(owner.store().list_entries().unwrap().is_empty());
    assert!(relay.pushes.is_empty());

    let blocked = MemoryService::new(owner.store().clone(), Arc::new(DenyAllGate::default()));
    assert!(matches!(
        primary.approve_proposal(&mut queue, approved, &blocked),
        Err(SyncError::Store(MemoryError::PermissionDenied { .. }))
    ));
    assert_eq!(queue.pending().count(), 2);
    assert!(owner.store().list_entries().unwrap().is_empty());

    primary
        .approve_proposal(&mut queue, approved, &owner.memory)
        .unwrap();
    primary.reject_proposal(&mut queue, rejected).unwrap();
    assert_eq!(owner.body("approved"), "guest proposal");
    assert!(owner.store().read_entry("rejected").is_err());
    assert_eq!(queue.pending().count(), 0);
    let audit = read_audit(&owner.store().paths().audit_path).unwrap();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0].outcome, "rejected");
    assert_eq!(audit[1].outcome, "applied");
    assert!(audit.iter().all(|record| record.source == "sync"));
    assert!(
        primary
            .approve_proposal(&mut queue, rejected, &owner.memory)
            .is_err()
    );
    assert!(relay.pushes.is_empty());
    primary
        .sync_once(&mut relay, Some(&owner.memory), resolve)
        .unwrap();
    assert_eq!(relay.pushes.len(), 1);
    assert_eq!(relay.pushes[0].envelope.entry_id, "approved");
}

#[test]
fn approval_preserves_an_edit_made_after_the_visitor_view() {
    let owner = Device::new(MemoryScope::User);
    owner.add("rule", "original view");
    let mut primary = account_engine("owner");
    let mut guest = MemorySyncEngine::new(
        SyncScope::Account,
        policy(),
        "visitor",
        SyncRuntimeMode::EphemeralReadOnly,
        SyncAccess::ProposeOnly,
    );
    let mut relay = InMemorySyncRelay::default();
    let resolve = ConflictResolution::KeepRemote;
    primary
        .sync_once(&mut relay, Some(&owner.memory), resolve)
        .unwrap();
    guest.sync_once(&mut relay, None, resolve).unwrap();
    let mut candidate = envelope(
        "rule",
        MemoryLayer::UserGlobal,
        None,
        "visitor",
        "visitor edit",
    );
    candidate.revision = 2;
    let mut queue = ProposalQueue::default();
    let id = guest.propose(&mut queue, &candidate).unwrap();

    owner.replace("rule", "owner changed the entry", 1_800_000_000);
    assert!(
        primary
            .approve_proposal(&mut queue, id, &owner.memory)
            .is_err()
    );
    assert_eq!(owner.body("rule"), "owner changed the entry");
    assert_eq!(queue.pending().count(), 1);
}
