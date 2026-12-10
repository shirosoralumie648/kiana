//! Permission request queue for the cockpit bottom slot.

use std::collections::VecDeque;
use std::rc::Rc;

use kiana_ext_api::ui::{PermissionCardChoice, PermissionScopeKind};
use kiana_tui::theme::ThemeColor;
use kiana_tui::tui::{Component, Focusable};

use crate::cockpit::bottom_pane::{
    ApprovalInput, LineAction, PaneInput, approval_hints, approval_key, direct_approval, heading,
};
use crate::render_core::approval::{ApprovalCard, ApprovalDecision, ApprovalScope};
use crate::render_core::i18n::Translator;
use crate::render_core::modal::{InputEvent, ModalArbiter, ModalKey, ModalResolution, Routed};
use crate::workbench::operations::i18n::{Locale, MessageKey};

/// 把审批决定映射成扩展 API 的选择。
fn permission_choice(decision: ApprovalDecision) -> PermissionCardChoice {
    match decision {
        ApprovalDecision::AllowOnce => PermissionCardChoice::AllowOnce,
        ApprovalDecision::AllowAlways(scope) => PermissionCardChoice::AllowAlways(match scope {
            ApprovalScope::Session => PermissionScopeKind::Session,
            ApprovalScope::Local => PermissionScopeKind::Local,
            ApprovalScope::Project => PermissionScopeKind::Project,
        }),
        ApprovalDecision::Reject { reason } => PermissionCardChoice::Reject { reason },
    }
}

/// 审批卡队列的 TUI 组件。
///
/// 所有 `permission_card` 请求共享一个对话框：卡片进入 [`ModalArbiter`]，同一时刻只有
/// 一张可见（`Approval i/N`），决定按 FIFO 顺序 resolve 到各自的 oneshot。队列清空时
/// 通过 `on_drained` 关闭这个合成对话框（关闭动作仍需延后一拍，见
/// `finish_dialog_token` 的注释）。
pub(super) struct ApprovalQueueComponent {
    arbiter: ModalArbiter,
    locale: Locale,
    reason: Option<PaneInput>,
    focused: bool,
    /// 与 arbiter 队列顺序一致的请求 token（FIFO）。
    tokens: VecDeque<u64>,
    /// 产生决定：`(请求 token, 选择)`。
    on_decision: Rc<dyn Fn(u64, PermissionCardChoice)>,
    /// 队列清空：关闭承载队列的合成对话框。
    on_drained: Rc<dyn Fn()>,
}

impl ApprovalQueueComponent {
    pub(super) fn new(
        translator: Translator,
        on_decision: Rc<dyn Fn(u64, PermissionCardChoice)>,
        on_drained: Rc<dyn Fn()>,
    ) -> Self {
        let mut arbiter = ModalArbiter::new();
        let locale = Locale::from_tag(translator.locale());
        arbiter.set_translator(translator);
        Self {
            arbiter,
            locale,
            reason: None,
            focused: false,
            tokens: VecDeque::new(),
            on_decision,
            on_drained,
        }
    }

    pub(super) fn set_translator(&mut self, translator: &Translator) {
        self.locale = Locale::from_tag(translator.locale());
        self.arbiter.set_translator(translator.clone());
        self.arbiter.set_approval_translator(translator);
    }

    pub(super) fn enqueue(&mut self, token: u64, card: ApprovalCard) {
        self.tokens.push_back(token);
        self.arbiter.enqueue_approval(card);
        debug_assert_eq!(
            self.tokens.len(),
            self.arbiter.approval_count(),
            "token queue must mirror the arbiter queue"
        );
    }

    pub(super) fn cancel(&mut self, token: u64) {
        let Some(position) = self.tokens.iter().position(|candidate| *candidate == token) else {
            return;
        };
        let _ = self.tokens.remove(position);
        self.arbiter.remove_approval_at(position);
        if position == 0 {
            self.reason = None;
        }
        if self.tokens.is_empty() {
            (self.on_drained)();
        }
    }

    /// 完成队首卡片。调用方保证 `token` 是当前活动卡片对应的 token。
    fn resolve(&mut self, token: u64, decision: ApprovalDecision) {
        let resolved = self.tokens.pop_front();
        debug_assert_eq!(resolved, Some(token), "approval decisions are FIFO");
        (self.on_decision)(token, permission_choice(decision));
        if self.tokens.is_empty() {
            (self.on_drained)();
        }
    }

    fn handle_key(&mut self, key: ModalKey) {
        let Some(token) = self.tokens.front().copied() else {
            return;
        };
        if let Routed::Modal(Some(ModalResolution::Approval(decision))) =
            self.arbiter.route_input(InputEvent::Key(key))
        {
            self.resolve(token, decision);
        }
    }

    fn resolve_directly(&mut self, decision: ApprovalDecision) {
        let Some(token) = self.tokens.front().copied() else {
            return;
        };
        if let Some(ModalResolution::Approval(decision)) = self.arbiter.resolve_active(decision) {
            self.resolve(token, decision);
        }
    }

    fn handle_reason(&mut self, action: LineAction) {
        match action {
            LineAction::Pending => {}
            LineAction::Cancel => self.reason = None,
            LineAction::Submit(reason) => {
                self.reason = None;
                self.resolve_directly(ApprovalDecision::Reject {
                    reason: Some(reason),
                });
            }
        }
    }
}

impl Focusable for ApprovalQueueComponent {
    fn focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        if let Some(input) = &mut self.reason {
            input.set_focused(focused);
        }
    }
}

impl Component for ApprovalQueueComponent {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = self
            .arbiter
            .render_for(width, super::super::screen_reader());
        if let Some(input) = &mut self.reason {
            let label = self.locale.format(MessageKey::CockpitDenyReason, &[]);
            lines.push(heading(&label, width, ThemeColor::VerifyPending));
            lines.extend(input.render(width));
        } else if let Some(card) = self.arbiter.active_approval_mut() {
            lines.extend(approval_hints(card, self.locale, width));
        }
        lines
    }

    fn handle_input(&mut self, data: &str) {
        if let Some(input) = &mut self.reason {
            let action = input.handle(data);
            self.handle_reason(action);
            return;
        }
        match approval_key(data) {
            Some(ApprovalInput::DenyWithReason) if !self.tokens.is_empty() => {
                let mut input = PaneInput::default();
                input.set_focused(self.focused);
                self.reason = Some(input);
            }
            Some(ApprovalInput::Navigate(key)) => self.handle_key(key),
            Some(input) => {
                if let Some(decision) = self
                    .arbiter
                    .active_approval_mut()
                    .and_then(|card| direct_approval(card, input))
                {
                    self.resolve_directly(decision);
                }
            }
            None => {}
        }
    }

    fn handles_input(&self) -> bool {
        true
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}
