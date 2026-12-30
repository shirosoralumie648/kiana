//! Keep the full command and approval details on the opted-in in-process
//! channel. The public RPC select title only has a truncated preview.
use super::*;
use kiana_ext_api::ui::{
    APPROVAL_PROMPT_CANCELLED_REASON, APPROVAL_UI_UNAVAILABLE_REASON, PermissionScopeKind,
};

impl RpcUiContext {
    pub(super) fn permission_dialog(
        &self,
        request: PermissionCardRequest,
        opts: Option<ExtensionUIDialogOptions>,
        local_edit_id: Option<String>,
    ) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
        let Some(send) = self.send_dialog.as_ref() else {
            return request.present_via_select(self, opts);
        };
        Box::pin(async move {
            let session = !self.worker
                && !request.dangerous
                && request
                    .always_scopes
                    .contains(&PermissionScopeKind::Session);
            let read_dir = !self.worker
                && !request.dangerous
                && request
                    .read_directory
                    .as_deref()
                    .is_some_and(|d| !d.is_empty());
            let read_dir_value = request.read_directory.clone();
            let read_mentioned = request.read_mentioned;
            let project = !self.worker
                && !request.dangerous
                && request.always_scopes.len() == 2
                && request
                    .always_scopes
                    .contains(&PermissionScopeKind::Project);
            let choice = self
                .wait_for_dialog(
                    opts,
                    PermissionCardChoice::Reject {
                        reason: Some(APPROVAL_UI_UNAVAILABLE_REASON.to_owned()),
                    },
                    |id| {
                        let mut packet = json!({
                            "type":"extension_ui_request", "method":"permission_card", "id":id,
                            "worker":self.worker, "allowSession":session,
                            "allowProject":project,
                            "toolName":request.tool_name, "builtin":request.builtin,
                            "args":request.args, "cwd":request.cwd,
                            "decisionReason":request.decision_reason, "dangerous":request.dangerous,
                            "readDirectory":read_dir_value, "readMentioned":read_mentioned,
                        });
                        if !self.worker
                            && request.builtin
                            && request.tool_name == "edit"
                            && let Some(id) = local_edit_id.as_deref()
                            && !id.is_empty()
                        {
                            packet["localEditPreviewId"] = json!(id);
                        }
                        send(&packet)
                    },
                    move |response| scoped_decision(response, session, project, read_dir),
                )
                .await;
            Some(choice)
        })
    }
}

fn scoped_decision(
    response: &Value,
    session: bool,
    project: bool,
    read_dir: bool,
) -> PermissionCardChoice {
    if response.get("reason").is_none() {
        match parse_string_response(response).as_deref() {
            Some("Allow read directory") if read_dir => {
                return PermissionCardChoice::AllowReadDirectory;
            }
            Some("Allow session") if session => {
                return match response.get("prefix") {
                    None => PermissionCardChoice::AllowAlways(PermissionScopeKind::Session),
                    Some(Value::String(prefix)) if !prefix.is_empty() && prefix.len() <= 160 => {
                        PermissionCardChoice::AllowSessionPrefix(prefix.clone())
                    }
                    _ => PermissionCardChoice::Reject { reason: None },
                };
            }
            Some("Allow project") if project && response.get("prefix").is_none() => {
                return PermissionCardChoice::AllowAlways(PermissionScopeKind::Project);
            }
            _ => {}
        }
    }
    decision(response)
}

fn decision(response: &Value) -> PermissionCardChoice {
    if response.get("unavailable").and_then(Value::as_bool) == Some(true) {
        return PermissionCardChoice::Reject {
            reason: Some(APPROVAL_UI_UNAVAILABLE_REASON.to_owned()),
        };
    }
    if response.get("cancelled").and_then(Value::as_bool) == Some(true) {
        return PermissionCardChoice::Reject {
            reason: Some(APPROVAL_PROMPT_CANCELLED_REASON.to_owned()),
        };
    }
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
    use kiana_ext_api::ui::{
        APPROVAL_PROMPT_CANCELLED_REASON, APPROVAL_UI_UNAVAILABLE_REASON, PermissionScopeKind,
    };

    #[tokio::test]
    async fn edit_preview_id_is_private_and_never_taken_from_the_tool_arguments() {
        for (worker, builtin, local_id, expected) in [
            (false, true, Some("live"), Some("live")),
            (false, true, None, None),
            (false, false, Some("live"), None),
            (true, true, Some("live"), None),
        ] {
            let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();
            let ui = RpcUiContext::new(
                Arc::new(|_| panic!("unexpected legacy select")),
                Default::default(),
                Some(Arc::new(move |packet| sender.send(packet.clone()).is_ok())),
            );
            let ui = if worker { ui.worker() } else { ui };
            let request = PermissionCardRequest {
                tool_name: "edit".into(),
                builtin,
                args: json!({"path":"notes.md","localEditPreviewId":"forged"}),
                cwd: "/work".into(),
                decision_reason: "Edit requires confirmation".into(),
                dangerous: false,
                always_scopes: vec![],
                read_directory: None,
                read_mentioned: false,
            };
            let mut prompt =
                ui.permission_card_with_edit_preview(request, local_id.map(str::to_owned));
            assert!(futures::poll!(&mut prompt).is_pending());
            let packet = received.try_recv().unwrap();
            assert_eq!(packet["localEditPreviewId"].as_str(), expected);
            assert_eq!(packet["args"]["localEditPreviewId"], "forged");
        }
    }

    #[test]
    fn session_scope_requires_a_live_offer() {
        let allow = json!({"value":"Allow session"});
        assert!(matches!(
            scoped_decision(&allow, true, false, false),
            PermissionCardChoice::AllowAlways(PermissionScopeKind::Session)
        ));
        for (value, offered) in [
            (allow, false),
            (json!({"value":"Allow session", "cancelled":true}), true),
            (json!({"value":"Allow session","reason":""}), true),
        ] {
            assert!(matches!(
                scoped_decision(&value, offered, false, false),
                PermissionCardChoice::Reject { .. }
            ));
        }
    }

    #[test]
    fn project_scope_requires_a_live_domain_card_offer() {
        let allow = json!({"value":"Allow project"});
        assert_eq!(
            scoped_decision(&allow, true, true, false),
            PermissionCardChoice::AllowAlways(PermissionScopeKind::Project)
        );
        for (value, session, project) in [
            (allow, true, false),
            (json!({"value":"Allow project","prefix":"npm"}), true, true),
            (
                json!({"value":"Allow project","cancelled":true}),
                true,
                true,
            ),
            (json!({"value":"Allow project","reason":"no"}), true, true),
        ] {
            assert!(matches!(
                scoped_decision(&value, session, project, false),
                PermissionCardChoice::Reject { .. }
            ));
        }
    }

    #[test]
    fn read_directory_and_dialog_endings_stay_distinct() {
        let dir = json!({"value":"Allow read directory"});
        assert!(matches!(
            scoped_decision(&dir, false, false, true),
            PermissionCardChoice::AllowReadDirectory
        ));
        assert!(matches!(
            scoped_decision(&dir, true, true, false),
            PermissionCardChoice::Reject { .. }
        ));
        for (response, sentinel) in [
            (
                json!({"cancelled":true,"unavailable":true}),
                APPROVAL_UI_UNAVAILABLE_REASON,
            ),
            (json!({"cancelled":true}), APPROVAL_PROMPT_CANCELLED_REASON),
        ] {
            assert!(
                matches!(decision(&response), PermissionCardChoice::Reject {reason:Some(s)} if s == sentinel)
            );
        }
        assert!(matches!(
            decision(&json!({"value":"Reject"})),
            PermissionCardChoice::Reject { reason: None }
        ));
    }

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
