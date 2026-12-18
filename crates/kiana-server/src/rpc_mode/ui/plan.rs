//! Dedicated plan decisions on the structured in-process channel.
use super::*;
use kiana_ext_api::ui::PLAN_APPROVAL_REQUIRES_UI;

impl RpcUiContext {
    pub(super) fn plan_dialog(
        &self,
        request: PlanApprovalRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<PlanApprovalChoice, String>> {
        // Only an in-process terminal can display the corresponding session
        // snapshot. A worker or a public RPC peer cannot attest to this plan.
        let Some(send) = self.send_dialog.as_ref().filter(|_| !self.worker) else {
            return Box::pin(async { Err(PLAN_APPROVAL_REQUIRES_UI.into()) });
        };
        Box::pin(async move {
            let answer = self
                .wait_for_dialog(
                    opts,
                    None,
                    |id| {
                        send(&json!({
                            "type":"extension_ui_request","id":id,"method":"plan_approval",
                            "strict":request.strict, "defaultChoice":request.default_choice
                        }))
                    },
                    parse_string_response,
                )
                .await;
            // Selection is explicit. The session still checks the revision,
            // expiry and previous permission mode before applying it.
            Ok(match answer.as_deref() {
                Some("accept_manual") => PlanApprovalChoice::AcceptManual,
                Some("accept_auto") if !request.strict => PlanApprovalChoice::AcceptAuto,
                _ => PlanApprovalChoice::KeepPlanning,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PlanApprovalChoice::{AcceptManual, KeepPlanning};

    fn request() -> PlanApprovalRequest {
        PlanApprovalRequest {
            strict: true,
            default_choice: KeepPlanning,
        }
    }

    #[tokio::test]
    async fn public_and_worker_transports_cannot_approve_the_foreground_plan() {
        for worker in [false, true] {
            let mut ui = RpcUiContext::new(
                Arc::new(|_| panic!("unexpected generic dialog")),
                Default::default(),
                None,
            );
            if worker {
                ui.send_dialog = Some(Arc::new(|_| {
                    panic!("worker must not receive this decision")
                }));
                ui = ui.worker();
            }
            assert_eq!(
                ui.plan_approval(request(), None).await.unwrap_err(),
                PLAN_APPROVAL_REQUIRES_UI
            );
        }
    }

    #[tokio::test]
    async fn non_strict_preselection_never_approves_without_a_choice() {
        let (sender, mut messages) = tokio::sync::mpsc::unbounded_channel();
        let ui = RpcUiContext::new(
            Arc::new(|_| false),
            Default::default(),
            Some(Arc::new(move |packet| sender.send(packet.clone()).is_ok())),
        );
        for (response, expected) in [
            (
                json!({"cancelled":true,"value":"accept_auto"}),
                KeepPlanning,
            ),
            (json!({}), KeepPlanning),
            (
                json!({"value":"accept_auto"}),
                PlanApprovalChoice::AcceptAuto,
            ),
        ] {
            let mut decision = ui.plan_approval(
                PlanApprovalRequest {
                    strict: false,
                    default_choice: PlanApprovalChoice::AcceptAuto,
                },
                None,
            );
            assert!(futures::poll!(&mut decision).is_pending());
            let packet = messages.try_recv().unwrap();
            assert_eq!(packet["defaultChoice"], "accept_auto");
            let id = packet["id"].as_str().unwrap();
            lock(&ui.pending)
                .remove(id)
                .unwrap()
                .send(response)
                .unwrap();
            assert_eq!(decision.await.unwrap(), expected);
        }
    }

    #[tokio::test]
    async fn strict_approval_only_accepts_an_explicit_manual_choice() {
        let (sender, mut messages) = tokio::sync::mpsc::unbounded_channel();
        let ui = RpcUiContext::new(
            Arc::new(|_| false),
            Default::default(),
            Some(Arc::new(move |packet| sender.send(packet.clone()).is_ok())),
        );
        for (reply, expected) in [
            (json!({"value":"accept_manual"}), AcceptManual),
            (json!({"value":"accept_auto"}), KeepPlanning),
            (
                json!({"value":"accept_manual","cancelled":true}),
                KeepPlanning,
            ),
            (json!({"confirmed":true}), KeepPlanning),
        ] {
            let mut decision = ui.plan_approval(request(), None);
            assert!(futures::poll!(&mut decision).is_pending());
            let packet = messages.try_recv().unwrap();
            assert_eq!(packet["method"], "plan_approval");
            assert_eq!(packet["strict"], true);
            let id = packet["id"].as_str().unwrap();
            lock(&ui.pending).remove(id).unwrap().send(reply).unwrap();
            assert_eq!(decision.await.unwrap(), expected);
            assert!(lock(&ui.pending).is_empty());
        }
    }
}
