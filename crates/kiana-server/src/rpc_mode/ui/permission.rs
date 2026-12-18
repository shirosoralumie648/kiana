//! Keep the full command and approval details on the opted-in in-process
//! channel. The public RPC select title only has a truncated preview.
use super::*;

impl RpcUiContext {
    pub(super) fn permission_dialog(
        &self,
        request: PermissionCardRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
        let Some(send) = self.send_dialog.as_ref() else {
            return request.present_via_select(self, opts);
        };
        Box::pin(async move {
            let choice = self
                .wait_for_dialog(
                    opts,
                    PermissionCardChoice::Reject { reason: None },
                    |id| {
                        send(&json!({
                            "type":"extension_ui_request", "method":"permission_card", "id":id,
                            "worker":self.worker,
                            "toolName":request.tool_name, "args":request.args, "cwd":request.cwd,
                            "decisionReason":request.decision_reason, "dangerous":request.dangerous,
                        }))
                    },
                    decision,
                )
                .await;
            Some(choice)
        })
    }
}

fn decision(response: &Value) -> PermissionCardChoice {
    match parse_string_response(response).as_deref() {
        Some("Allow once") if response.get("reason").is_none() => PermissionCardChoice::AllowOnce,
        Some("Reject") => {
            let reason = response["reason"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            PermissionCardChoice::Reject { reason }
        }
        _ => PermissionCardChoice::Reject { reason: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_is_only_a_rejection_and_cannot_expand_scope() {
        for value in [
            json!({"value":"Allow once","cancelled":true}),
            json!({"value":"Allow once","reason":"conflict"}),
            json!({"value":"Allow session"}),
            json!({"value":"Reject","reason":"Allow once"}),
        ] {
            assert!(matches!(
                decision(&value),
                PermissionCardChoice::Reject { .. }
            ));
        }
        assert!(
            matches!(decision(&json!({"value":"Reject","reason":"  请先测试  "})),
            PermissionCardChoice::Reject {reason:Some(s)} if s=="请先测试")
        );
        assert!(matches!(
            decision(&json!({"value":"Allow once"})),
            PermissionCardChoice::AllowOnce
        ));
    }
}
