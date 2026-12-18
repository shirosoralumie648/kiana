//! This listener lives only while its owning terminal is open. The owner
//! link never enters the navigation history, PM context or a team record.
use super::*;

pub(super) struct Browser {
    pub url: String,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Ui {
    pub(super) async fn web(&mut self, args: &str) -> Result<()> {
        if args == "stop" {
            self.close_web().await;
            if self.page == Page::Browser {
                self.previous();
            }
            self.message = "网页已关闭，团队仍由终端调度。".into();
            return Ok(());
        }
        if !args.is_empty() {
            return Err("使用 /web 打开网页入口，或 /web stop 关闭。".into());
        }
        if self.browser.as_ref().is_some_and(|b| b.task.is_finished()) {
            self.close_web().await;
        }
        if self.browser.is_none() {
            let (send, receive) = tokio::sync::oneshot::channel();
            let stop = CancellationToken::new();
            let guard = stop.clone().drop_guard();
            let shutdown = stop.clone();
            let client = self.client.clone();
            let task = tokio::task::spawn_local(async move {
                client
                    .serve_companion(
                        |url| {
                            let _ = send.send(url);
                        },
                        shutdown,
                    )
                    .await
            });
            let url = receive
                .await
                .map_err(|_| "无法打开本机网页，请检查本机回环地址能否监听。")?;
            guard.disarm();
            self.browser = Some(Browser { url, stop, task });
        }
        if self.page != Page::Browser {
            self.go(Page::Browser);
        }
        Ok(())
    }

    pub(super) async fn close_web(&mut self) {
        self.back.retain(|(p, _)| *p != Page::Browser);
        if let Some(mut browser) = self.browser.take() {
            browser.stop.cancel();
            let _ = (&mut browser.task).await;
        }
    }

    pub(super) async fn copy_web_link(&mut self) -> Result<()> {
        let browser = self.browser.as_ref().ok_or("网页未开启。")?;
        kiana_core::clipboard::copy_to_clipboard(&browser.url)
            .await
            .map_err(|_| "没有可用的剪贴板，请选择并复制完整链接。")?;
        self.message = "本机访问链接已复制。请勿分享。".into();
        Ok(())
    }
}
