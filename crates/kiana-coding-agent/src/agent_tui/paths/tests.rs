use super::*;
use kiana_ai::providers::faux::faux_provider;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use tokio::task::LocalSet;

fn launch_for(cwd: &str) -> Launch {
    Launch {
        cwd: cwd.to_owned(),
        work: false,
        local_project: true,
        messages: Vec::new(),
        images: Vec::new(),
        benchmark: false,
        inline: false,
    }
}

async fn test_ui(root: &std::path::Path) -> (Ui, AgentSession) {
    let cwd = root.join("ws");
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&agent_dir).unwrap();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let settings = SettingsManager::in_memory(Default::default());
    settings.set_project_trusted(true);
    let faux = faux_provider();
    let mut runtime_options = CreateModelRuntimeOptions::with_credentials(std::sync::Arc::new(
        AuthStorage::in_memory(Default::default()),
    ));
    runtime_options.refresh_on_create = Some(false);
    let model_runtime = ModelRuntime::create(runtime_options).await.unwrap();
    model_runtime
        .register_native_provider(faux.provider.clone())
        .unwrap();
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_str.clone()),
        agent_dir: Some(agent_dir.to_string_lossy().into_owned()),
        model: None,
        model_runtime: Some(model_runtime),
        session_manager: Some(SessionManager::in_memory(&cwd_str, None, None).unwrap()),
        settings_manager: Some(settings),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        skip_default_model_discovery: true,
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    let ui = Ui::new(session.clone(), launch_for(&cwd_str), false);
    (ui, session)
}

#[test]
fn bash_token_only_completes_path_arguments_at_end() {
    assert_eq!(bash_token(&Editor::new("cat src/ma")), Some("src/ma"));
    assert_eq!(bash_token(&Editor::new("cat ")), None);
    assert_eq!(bash_token(&Editor::new("git")), None);
    assert_eq!(bash_token(&Editor::new("./scr")), Some("./scr"));
    let mut moved = Editor::new("cat src/ma");
    moved.key("\x1b[D");
    assert_eq!(bash_token(&moved), None);
}

#[test]
fn shell_word_quotes_paths_with_spaces() {
    assert_eq!(shell_word("src/main.rs"), "src/main.rs");
    assert_eq!(shell_word("my file.txt"), "'my file.txt'");
    assert_eq!(shell_word("it's.txt"), "'it'\\''s.txt'");
}

#[test]
fn next_deadline_polls_while_scanning_and_wakes_for_pending() {
    let index = Index::new(Path::new("/"));
    let mut paths = Paths::default();
    paths.index = Some(Arc::clone(&index));
    paths.query = Some("foo".to_owned());
    paths.kind = Some(Kind::Reference);
    let now = Instant::now();
    assert_eq!(
        paths.next_deadline(now),
        Some(now + Duration::from_millis(50))
    );
    index
        .finished
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(paths.next_deadline(now), None);
    let mut busy = paths;
    busy.pending = None;
    busy.since = Some(now);
    assert_eq!(
        busy.next_deadline(now),
        Some(now + Duration::from_millis(70))
    );
}

#[test]
fn active_while_scanning_shows_menu_before_results() {
    let index = Index::new(Path::new("/"));
    let mut paths = Paths::default();
    paths.index = Some(index);
    paths.query = Some("foo".to_owned());
    paths.kind = Some(Kind::Reference);
    let editor = Editor::new("@foo");
    assert!(paths.active(&editor, Kind::Reference));
    assert!(paths.status().is_some());
}

#[test]
fn paths_status_goes_through_the_index() {
    let index = Index::new(Path::new("/"));
    let mut paths = Paths::default();
    paths.index = Some(Arc::clone(&index));
    assert_eq!(paths.status().as_deref(), Some("还在找…"));
    index.scanned.store(3, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(paths.status().as_deref(), Some("还在找… 已找到 3 个路径"));
    index
        .finished
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(paths.status(), None);
}

#[test]
fn visibility_changes_when_scan_finishes_without_new_paths() {
    let index = Index::new(Path::new("/"));
    let mut paths = Paths::default();
    paths.index = Some(Arc::clone(&index));
    paths.query = Some("foo".to_owned());
    paths.kind = Some(Kind::Reference);
    let editor = Editor::new("@foo");
    let before = paths.visibility(&editor, Kind::Reference);
    index
        .finished
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_ne!(before, paths.visibility(&editor, Kind::Reference));
}

#[tokio::test(flavor = "current_thread")]
async fn poll_paths_refreshes_items_while_the_scan_is_still_running() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (mut ui, session) = test_ui(dir.path()).await;
            let index = Index::new(Path::new(&ui.cwd));
            index.push(vec!["src/needle.rs".to_owned()]);
            ui.draft = Editor::new("@needle");
            ui.paths.query = Some("needle".to_owned());
            ui.paths.kind = Some(Kind::Reference);
            ui.paths.index = Some(index.clone());
            ui.paths.searched = 0;
            ui.paths.since = None;

            assert!(!ui.poll_paths().await);
            let pending = ui.paths.pending.as_ref().expect("扫描中应发起搜索");
            tokio::time::timeout(Duration::from_secs(10), async {
                while !pending.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("搜索没有在 10 秒内完成");
            assert!(ui.poll_paths().await);
            assert_eq!(
                ui.paths.items.first().map(|c| c.label.as_str()),
                Some("src/needle.rs")
            );
            assert_eq!(ui.paths.searched, 1);

            index
                .finished
                .store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(ui.poll_paths().await);
            assert!(!ui.poll_paths().await);
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn poll_paths_returns_true_when_the_scan_finishes_with_no_results() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (mut ui, session) = test_ui(dir.path()).await;
            let index = Index::new(Path::new(&ui.cwd));
            ui.draft = Editor::new("@missing");
            ui.paths.query = Some("missing".to_owned());
            ui.paths.kind = Some(Kind::Reference);
            ui.paths.index = Some(index.clone());
            ui.paths.searched = 0;
            ui.paths.since = None;

            assert!(!ui.poll_paths().await);
            index
                .finished
                .store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(ui.poll_paths().await);
            assert!(ui.paths.items.is_empty());
            assert!(!ui.poll_paths().await);
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn poll_paths_takes_a_finished_pending_result_and_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (mut ui, session) = test_ui(dir.path()).await;
            let index = Index::new(Path::new(&ui.cwd));
            index.push(vec!["src/needle.rs".to_owned()]);
            let choices = index.search("needle", Kind::Reference);
            ui.draft = Editor::new("@needle");
            ui.paths.query = Some("needle".to_owned());
            ui.paths.kind = Some(Kind::Reference);
            ui.paths.index = Some(index.clone());
            ui.paths.searched = 0;
            ui.paths.since = None;
            ui.paths.pending = Some(tokio::task::spawn(async move {
                ResultSet {
                    query: "needle".to_owned(),
                    kind: Kind::Reference,
                    index,
                    choices,
                    scanned: 1,
                }
            }));
            let now = Instant::now();
            assert_eq!(
                ui.paths.next_deadline(now),
                Some(now + Duration::from_millis(25))
            );
            tokio::time::timeout(Duration::from_secs(10), async {
                while !ui
                    .paths
                    .pending
                    .as_ref()
                    .is_some_and(|job| job.is_finished())
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("pending 没有在 10 秒内完成");
            assert!(ui.poll_paths().await);
            assert!(ui.paths.pending.is_none());
            assert_eq!(
                ui.paths.items.first().map(|c| c.label.as_str()),
                Some("src/needle.rs")
            );
            session.dispose();
        })
        .await;
}

#[test]
fn dropping_paths_cancels_its_index() {
    let dir = tempfile::tempdir().unwrap();
    let index = Index::spawn(dir.path());
    let mut paths = Paths::default();
    paths.index = Some(index.clone());
    drop(paths);
    assert!(index.wait_until_finished(Duration::from_secs(10)));
    assert!(index.is_finished());
}
