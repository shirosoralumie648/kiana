//! Action pickers share filtering, keyboard navigation and hit testing.
//! Every mutation is revalidated by the component that owns the resource.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Rewind,
    Restore,
    Login,
    Logout,
    Remove,
    Key,
    Trust,
}

impl Panel {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Trust => "选择项目信任范围  ·  信任后可执行项目扩展",
            Self::Login => "登录渠道",
            Self::Logout => "退出渠道",
            Self::Remove => "移除凭据",
            Self::Key => "输入 API 密钥  ·  内容隐藏",
            Self::Rewind => "回退到问题之前  ·  最近的在前",
            Self::Restore => "选择回退范围  ·  保留手动修改",
        }
    }
}

impl Ui {
    pub(super) fn open_panel(&mut self, panel: Panel, rows: Vec<Choice>) {
        self.pick(Picker::Panel(panel));
        self.picker_rows = rows;
    }

    pub(super) async fn panel_item(&mut self, rpc: &mut Rpc, panel: Panel) -> Result<(), String> {
        let id = self
            .choices()
            .get(self.selected)
            .ok_or("没有匹配项。按 Esc 返回。")?
            .id
            .clone();
        if id == "cancel" && matches!(panel, Panel::Remove | Panel::Trust) {
            self.close_picker();
            return Ok(());
        }
        match panel {
            Panel::Trust => self.trust_choice(rpc, &id).await,
            Panel::Login | Panel::Logout => self.provider_choice(panel == Panel::Logout, &id),
            Panel::Remove => self.logout_provider().await,
            Panel::Key => Ok(()),
            Panel::Rewind => self.choose_point(rpc, &id).await,
            Panel::Restore => self.restore_point(rpc, &id).await,
        }
    }
}
