//! 验证普通用户回合的 IDE 上下文更新时序。

use crate::common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, run, settings_from_json,
};
use kiana_session::agent_session::PromptOptions;
use kiana_session::integrations::ide::{
    IdeConnectionInfo, IdeDiffOutcome, IdeDiffRequest, IdeIntegration, IdeIntegrationError,
    IdeSelectionState, IdeStatus,
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

struct ContextIde {
    calls: Mutex<Vec<bool>>,
    result: Result<bool, IdeIntegrationError>,
    on_update: Option<Box<dyn Fn() + Send + Sync>>,
    pending: Option<Notify>,
}

impl ContextIde {
    fn new(result: Result<bool, IdeIntegrationError>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            result,
            on_update: None,
            pending: None,
        }
    }
}

#[async_trait]
impl IdeIntegration for ContextIde {
    async fn send_turn_context_update(
        &self,
        trust: bool,
        cancel: &CancellationToken,
    ) -> Result<bool, IdeIntegrationError> {
        self.calls.lock().unwrap().push(trust);
        if let Some(on_update) = &self.on_update {
            on_update();
        }
        if let Some(pending) = &self.pending {
            pending.notify_one();
            cancel.cancelled().await;
            return Err(IdeIntegrationError::Cancelled);
        }
        self.result.clone()
    }

    async fn status(&self) -> IdeStatus {
        IdeStatus::default()
    }

    async fn connect(
        &self,
        _: &CancellationToken,
    ) -> Result<IdeConnectionInfo, IdeIntegrationError> {
        unreachable!()
    }

    async fn disconnect(&self) -> Result<bool, IdeIntegrationError> {
        unreachable!()
    }

    async fn reconnect(
        &self,
        _: &CancellationToken,
    ) -> Result<IdeConnectionInfo, IdeIntegrationError> {
        unreachable!()
    }

    async fn request(
        &self,
        _: &str,
        _: Value,
        _: &CancellationToken,
    ) -> Result<Value, IdeIntegrationError> {
        unreachable!()
    }

    async fn open_diff(
        &self,
        _: IdeDiffRequest,
        _: &CancellationToken,
    ) -> Result<IdeDiffOutcome, IdeIntegrationError> {
        unreachable!()
    }

    async fn selection_state(&self) -> IdeSelectionState {
        IdeSelectionState::default()
    }
}

async fn setup(settings: Value) -> Harness {
    let harness = create_harness(HarnessOptions {
        settings: Some(settings_from_json(settings)),
        ..Default::default()
    })
    .await;
    harness.set_responses(vec![faux_text_response("Done")]);
    harness
}

async fn submit(harness: &Harness) {
    harness
        .session
        .prompt("Hello".into(), PromptOptions::default())
        .await
        .unwrap();
    assert_eq!(harness.get_pending_response_count(), 0);
}

fn hook_settings(command: &str) -> Value {
    json!({"hooks": {"UserPromptSubmit": [{"hooks": [
        {"type": "command", "command": command}
    ]}]}})
}

fn blocked_hook_command() -> &'static str {
    #[cfg(windows)]
    {
        "echo Blocked by submit hook 1>&2 & exit /b 2"
    }
    #[cfg(not(windows))]
    {
        "echo 'Blocked by submit hook' >&2; exit 2"
    }
}

fn marker_hook_command() -> &'static str {
    #[cfg(windows)]
    {
        ">submit-hook.txt <nul set /p =done& exit /b 0"
    }
    #[cfg(not(windows))]
    {
        "printf done > submit-hook.txt"
    }
}

#[tokio::test]
async fn disconnected_is_silent() {
    run(async {
        let harness = setup(json!({})).await;
        let ide = Arc::new(ContextIde::new(Ok(false)));
        harness.session.set_ide_runtime(Some(ide.clone()));
        submit(&harness).await;
        assert_eq!(ide.calls.lock().unwrap().len(), 1);
        assert!(harness.events_of_type("hook_notification").is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn enabled_sends_once_with_current_trust() {
    run(async {
        let harness = setup(json!({"ide": {"contextSharing": {"enabled": true}}})).await;
        let ide = Arc::new(ContextIde::new(Ok(true)));
        harness.session.set_ide_runtime(Some(ide.clone()));
        harness.settings_manager.set_project_trusted(false);
        assert!(!harness.settings_manager.is_project_trusted());
        submit(&harness).await;
        assert_eq!(*ide.calls.lock().unwrap(), [false]);

        harness.settings_manager.set_project_trusted(true);
        assert!(harness.settings_manager.is_project_trusted());
        harness.set_responses(vec![faux_text_response("Done")]);
        submit(&harness).await;
        assert_eq!(*ide.calls.lock().unwrap(), [false, true]);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn disabled_skips_the_runtime() {
    run(async {
        let harness = setup(json!({"ide": {"contextSharing": {"enabled": false}}})).await;
        let ide = Arc::new(ContextIde::new(Ok(true)));
        harness.session.set_ide_runtime(Some(ide.clone()));
        submit(&harness).await;
        assert!(ide.calls.lock().unwrap().is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn blocked_hook_prevents_context_update() {
    run(async {
        let harness = setup(hook_settings(blocked_hook_command())).await;
        let ide = Arc::new(ContextIde::new(Ok(true)));
        harness.session.set_ide_runtime(Some(ide.clone()));
        let error = harness
            .session
            .prompt("Blocked".into(), PromptOptions::default())
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("Blocked by submit hook"),
            "{error}"
        );
        assert!(ide.calls.lock().unwrap().is_empty());
        assert_eq!(harness.get_pending_response_count(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn context_update_runs_between_submit_hook_and_model() {
    run(async {
        let harness = setup(hook_settings(marker_hook_command())).await;
        let marker = harness.temp_dir.path().join("submit-hook.txt");
        let faux = harness.faux.clone();
        let mut ide = ContextIde::new(Ok(true));
        ide.on_update = Some(Box::new(move || {
            assert_eq!(std::fs::read_to_string(&marker).unwrap(), "done");
            assert_eq!(faux.get_pending_response_count(), 1);
        }));
        let ide = Arc::new(ide);
        harness.session.set_ide_runtime(Some(ide.clone()));
        submit(&harness).await;
        assert_eq!(ide.calls.lock().unwrap().len(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn context_update_errors_do_not_block_the_model() {
    run(async {
        let harness = setup(json!({})).await;
        for error in [
            IdeIntegrationError::Transport("Disconnected peer".into()),
            IdeIntegrationError::Protocol("Invalid response".into()),
            IdeIntegrationError::TimedOut { timeout_ms: 50 },
        ] {
            let ide = Arc::new(ContextIde::new(Err(error)));
            harness.session.set_ide_runtime(Some(ide.clone()));
            harness.set_responses(vec![faux_text_response("Done")]);
            submit(&harness).await;
            assert_eq!(ide.calls.lock().unwrap().len(), 1);
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn each_user_turn_sends_one_update() {
    run(async {
        let harness = setup(json!({})).await;
        let ide = Arc::new(ContextIde::new(Ok(true)));
        harness.session.set_ide_runtime(Some(ide.clone()));
        for count in 1..=3 {
            harness.set_responses(vec![faux_text_response("Done")]);
            submit(&harness).await;
            assert_eq!(ide.calls.lock().unwrap().len(), count);
        }
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn abort_during_context_update_skips_model_and_allows_next_turn() {
    run(async {
        let harness = setup(json!({})).await;
        let mut ide = ContextIde::new(Ok(true));
        ide.pending = Some(Notify::new());
        let ide = Arc::new(ide);
        harness.session.set_ide_runtime(Some(ide.clone()));
        let message_count = harness.session.message_count();
        let (result, ()) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(
                harness
                    .session
                    .prompt("Cancel".into(), PromptOptions::default()),
                async {
                    ide.pending.as_ref().unwrap().notified().await;
                    assert!(harness.session.is_streaming());
                    harness.session.abort().await;
                }
            )
        })
        .await
        .expect("cancel did not finish");
        assert_eq!(
            result.unwrap_err().to_string(),
            "Prompt submission was cancelled"
        );
        assert_eq!(harness.get_pending_response_count(), 1);
        assert_eq!(harness.session.message_count(), message_count);
        assert!(harness.session.is_idle());

        let ide = Arc::new(ContextIde::new(Ok(true)));
        harness.session.set_ide_runtime(Some(ide.clone()));
        submit(&harness).await;
        assert_eq!(ide.calls.lock().unwrap().len(), 1);
        harness.cleanup();
    })
    .await;
}

/// A prompt submitted during IDE preparation must not be stranded if that turn is cancelled.
#[tokio::test]
async fn late_prompt_during_cancelled_ide_update_is_not_stranded() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({}))),
            ..Default::default()
        })
        .await;
        let mut ide = ContextIde::new(Ok(true));
        ide.pending = Some(Notify::new());
        let ide = Arc::new(ide);
        harness.session.set_ide_runtime(Some(ide.clone()));

        let first_session = harness.session.clone();
        let first = tokio::task::spawn_local(async move {
            first_session
                .prompt("first".into(), PromptOptions::default())
                .await
        });
        tokio::time::timeout(
            Duration::from_secs(10),
            ide.pending.as_ref().unwrap().notified(),
        )
        .await
        .expect("first IDE update did not start");
        assert!(harness.session.is_streaming());

        let mut late = Box::pin(harness.session.prompt(
            "late".into(),
            PromptOptions {
                streaming_behavior: Some(kiana_ext_api::events::StreamingBehavior::Steer),
                ..Default::default()
            },
        ));
        assert!(matches!(
            futures::poll!(&mut late),
            std::task::Poll::Pending
        ));
        assert_eq!(harness.session.pending_message_count(), 0);
        harness.session.request_abort();
        let first_result = tokio::time::timeout(Duration::from_secs(10), first)
            .await
            .expect("first prompt did not finish")
            .unwrap();
        assert_eq!(
            first_result.unwrap_err().to_string(),
            "Prompt submission was cancelled"
        );

        let (late_result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(late, async {
                ide.pending.as_ref().unwrap().notified().await;
                assert_eq!(harness.session.pending_message_count(), 0);
                harness.session.request_abort();
            })
        })
        .await
        .expect("late prompt did not enter and exit IDE preparation");
        assert_eq!(
            late_result.unwrap_err().to_string(),
            "Prompt submission was cancelled"
        );
        assert_eq!(ide.calls.lock().unwrap().len(), 2);
        assert_eq!(harness.session.pending_message_count(), 0);
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}
