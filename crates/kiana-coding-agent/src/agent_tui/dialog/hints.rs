//! 审批卡底部那行按键提示。
use super::*;

impl Dialog {
    pub(super) fn hint(&self, w: usize) -> &'static str {
        if self.scope.project {
            return if self.feedback {
                "Enter 拒绝并发送理由   Esc 返回"
            } else if self.count() == 1 {
                "3 拒绝并说明   Esc 稍后处理"
            } else {
                "Enter 确认   ←→ 切换请求   Esc 稍后处理"
            };
        }
        if self.scope.editing {
            return "Enter 保存前缀   Tab 返回   Esc 拒绝";
        }
        if self.scope.network {
            return if self.feedback {
                "Enter 拒绝并发送理由   Tab 返回选择   Esc 直接拒绝"
            } else {
                "1/Y 仅这一次   2 本会话   3 本项目   4/N 拒绝   Enter 确认"
            };
        }
        match (self.feedback, self.action.is_some(), self.multi(), w) {
            (true, _, _, 0..=29) => "Enter 拒绝   Tab 返回",
            (true, _, _, _) => "Enter 拒绝并发送理由   Tab 返回选择   Esc 直接拒绝",
            (_, _, _, 0..=19) => "Enter 确认  Esc",
            (_, _, _, 0..=29) => "Enter 确认  Esc 取消",
            (_, true, _, 68..) => "1/Y 选中   3/N 说明   Tab 填写拒绝理由   Enter 确认   Esc 拒绝",
            (_, true, _, _) => "1/Y 选中   3/N 说明   Enter 确认   Esc 拒绝",
            (_, _, true, _) => "↑↓ 选择   空格 多选   Enter 确认   Esc 取消",
            _ => "↑↓ 选择   Enter 确认   Esc 取消",
        }
    }

    pub(super) fn display_hint(&self, width: usize) -> String {
        if self.locale != Locale::English
            || self.action.is_none()
            || self.scope.project
            || self.scope.editing
            || self.scope.network
        {
            return self.hint(width).into();
        }
        let keys = if self.feedback {
            [
                "native.approval.reason_keys",
                "native.approval.reason_keys_short",
                "native.approval.reason_keys_compact",
            ]
        } else {
            [
                "native.approval.shortcut",
                "native.approval.shortcut_short",
                "native.approval.shortcut_compact",
            ]
        };
        keys.into_iter()
            .map(|key| self.locale.text(key))
            .find(|text| visible_width(text) <= width)
            .unwrap_or_else(|| "Enter  Esc".to_owned())
    }
}
