//! Browser sign-in belongs to this panel, not to an active model turn.
//! Accept callbacks only for its live one-shot request. Never put the
//! redirect (which may contain a code) in the editor, RPC events or history.
use super::*;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub(super) struct Login {
    cancel: CancellationToken,
    receiver: mpsc::UnboundedReceiver<host::RedirectRequest>,
    request: Option<host::RedirectRequest>,
}
impl Drop for Login {
    fn drop(&mut self) {
        self.cancel.cancel()
    }
}

impl Login {
    pub(super) fn start() -> (Self, Action) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let action = Action::Login {
            sender,
            cancel: cancel.clone(),
        };
        (
            Self {
                cancel,
                receiver,
                request: None,
            },
            action,
        )
    }
    pub(super) fn poll(&mut self) -> bool {
        if let Ok(r) = self.receiver.try_recv() {
            self.request = Some(r);
            return true;
        }
        if let Some(host::RedirectRequest::Redirect { signal, .. }) = &self.request
            && signal.is_cancelled()
        {
            self.request = None;
            return true;
        }
        false
    }
    pub(super) fn details(&self) -> Vec<String> {
        if let Some(host::RedirectRequest::Redirect { url, .. }) = &self.request {
            vec![
                "请在浏览器完成登录。远程终端可粘贴重定向后的完整网址，内容不会回显。Esc 取消。"
                    .into(),
                url.clone(),
            ]
        } else {
            vec!["正在连接授权服务器…  Esc 取消".into()]
        }
    }
    pub(super) fn key(
        &mut self,
        key: &str,
        input: &mut account::Account,
        notice: &mut String,
    ) -> Result<(), String> {
        if matches_key(key, "escape") || matches_key(key, "ctrl+c") {
            self.cancel.cancel();
            input.key = None;
            return Ok(());
        }
        if self.request.is_none() {
            return Ok(());
        }
        if matches_key(key, "enter") {
            let secret = input.key.take().ok_or("请先粘贴回调地址。")?;
            if let Some(host::RedirectRequest::Redirect { signal, reply, .. }) = self.request.take()
                && !signal.is_cancelled()
            {
                let _ = reply.send(Some(secret.into_inner()));
            }
        } else {
            input
                .update_key(key)
                .map_err(|_| "回调地址格式不正确，已清空。")?;
            if input.key.is_some() {
                *notice = "已收到回调地址 · Enter 提交 · Ctrl+U 清空".into()
            }
        }
        Ok(())
    }
}
