use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::{
    ExtensionUIDialogOptions, ExtensionUiContext, PermissionCardChoice, PermissionCardRequest,
    PermissionScopeKind,
};
use crate::LocalBoxFuture;

/// `args` 里第一个存在的字符串字段。
pub(super) fn display_arg<'a>(args: &'a serde_json::Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| args.get(*key).and_then(serde_json::Value::as_str))
}

pub(super) fn truncate_display(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_string();
    }
    let mut truncated = value.chars().take(limit).collect::<String>();
    truncated.push('…');
    truncated
}

impl PermissionCardRequest {
    /// Present this card through a UI's selection and input dialogs.
    /// Hosts with an optional native card can retain the standard fallback.
    pub fn present_via_select(
        self,
        ui: &(impl ExtensionUiContext + ?Sized),
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
        show(ui, self, opts)
    }
}

pub(super) fn show(
    ui: &(impl ExtensionUiContext + ?Sized),
    request: PermissionCardRequest,
    opts: Option<ExtensionUIDialogOptions>,
) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
    Box::pin(async move {
        let Some(mut opts) = opts else {
            return Some(choose(ui, request, None).await);
        };
        let signal = opts
            .signal
            .as_ref()
            .map_or_else(CancellationToken::new, CancellationToken::child_token);
        let _cancel_when_closed = signal.clone().drop_guard();
        opts.signal = Some(signal.clone());
        let timeout = opts
            .timeout
            .filter(|ms| *ms > 0.0)
            .and_then(|ms| Duration::try_from_secs_f64(ms / 1000.0).ok());
        let timed_out = async {
            match timeout {
                Some(timeout) => tokio::time::sleep(timeout).await,
                None => std::future::pending().await,
            }
        };
        let choice = tokio::select! {
            biased;
            () = signal.cancelled() => cancelled(),
            () = timed_out => cancelled(),
            choice = choose(ui, request, Some(opts)) => choice,
        };
        Some(choice)
    })
}

async fn choose(
    ui: &(impl ExtensionUiContext + ?Sized),
    request: PermissionCardRequest,
    opts: Option<ExtensionUIDialogOptions>,
) -> PermissionCardChoice {
    let title = request.card_title();
    let mut options = vec!["Allow once".into()];
    if !request.always_scopes.is_empty() {
        options.push("Always allow".into());
    }
    if request.dangerous {
        options.insert(0, "Reject".into());
    } else {
        options.push("Reject".into());
    }
    match ui.select(&title, &options, opts.clone()).await.as_deref() {
        Some("Allow once") => PermissionCardChoice::AllowOnce,
        Some("Always allow") => choose_scope(ui, &request.always_scopes, opts).await,
        Some("Reject") => {
            let reason = ui
                .input("Reason for rejecting (optional)", None, opts)
                .await
                .map(|answer| answer.trim().to_owned())
                .filter(|reason| !reason.is_empty());
            PermissionCardChoice::Reject { reason }
        }
        Some(_) => reject("Unknown permission choice."),
        None => cancelled(),
    }
}

async fn choose_scope(
    ui: &(impl ExtensionUiContext + ?Sized),
    allowed: &[PermissionScopeKind],
    opts: Option<ExtensionUIDialogOptions>,
) -> PermissionCardChoice {
    let scopes = [
        (PermissionScopeKind::Session, "This session"),
        (PermissionScopeKind::Project, "This project"),
        (PermissionScopeKind::Local, "This machine (local)"),
    ];
    let labels: Vec<_> = scopes
        .iter()
        .filter(|(scope, _)| allowed.contains(scope))
        .map(|(_, label)| (*label).to_owned())
        .collect();
    if labels.is_empty() {
        return reject("No persistent approval scope is available.");
    }
    let Some(selected) = ui.select("Remember this permission?", &labels, opts).await else {
        return cancelled();
    };
    scopes
        .into_iter()
        .find(|(scope, label)| selected == *label && allowed.contains(scope))
        .map_or_else(
            || reject("Unknown permission scope."),
            |(scope, _)| PermissionCardChoice::AllowAlways(scope),
        )
}

fn reject(reason: &str) -> PermissionCardChoice {
    PermissionCardChoice::Reject {
        reason: Some(reason.into()),
    }
}

/// 没有可用的交互式 UI 时写进 `Reject.reason` 的标记，会话层据此记作审批 UI 不可用而不是用户拒绝。
pub const APPROVAL_UI_UNAVAILABLE_REASON: &str = "\0approval-ui-unavailable";
/// 用户取消审批提示时写进 `Reject.reason` 的标记，会话层据此记作提示被取消。
pub const APPROVAL_PROMPT_CANCELLED_REASON: &str = "\0approval-prompt-cancelled";

fn cancelled() -> PermissionCardChoice {
    reject(APPROVAL_PROMPT_CANCELLED_REASON)
}
