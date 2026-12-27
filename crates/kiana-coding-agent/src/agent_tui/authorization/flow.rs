//! The terminal event loop is the only reader of stdin. OAuth events cross
//! this channel, never the chat, session history, RPC, or the editor's undo stack.
use kiana_ai::auth::types::{
    AuthError, AuthEvent, AuthInteraction, AuthPrompt, AuthPromptRequest, AuthType,
};
use kiana_ai::utils::abort::AbortScope;
use kiana_config::models::runtime::{ModelRuntime, ModelRuntimeError};
use kiana_config::settings::CredentialsStoreMode;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::{
    cli::provider_login,
    ephemeral::{SecretString, clear_credential},
};

pub(super) enum Update {
    Event(AuthEvent),
    Prompt(AuthPrompt, oneshot::Sender<SecretString>),
}

struct Interaction {
    tx: mpsc::Sender<Update>,
    signal: AbortScope,
}

fn cancelled() -> AuthError {
    AuthError::new("Login cancelled")
}

#[async_trait::async_trait]
impl AuthInteraction for Interaction {
    fn signal(&self) -> &AbortScope {
        &self.signal
    }

    fn notify(&self, event: &AuthEvent) {
        // 进度通知可丢，队列满不取消登录；只有接收端关闭才中止。
        if let Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) =
            self.tx.try_send(Update::Event(event.clone()))
        {
            self.signal.abort();
        }
    }

    async fn prompt(&self, request: AuthPromptRequest) -> Result<String, AuthError> {
        let (send, receive) = oneshot::channel();
        let local = request.signal.as_ref().unwrap_or(&self.signal);
        self.tx
            .send(Update::Prompt(request.prompt, send))
            .await
            .map_err(|_| cancelled())?;
        tokio::select! {
            biased;
            _=self.signal.cancelled()=>Err(cancelled()),
            _=local.cancelled()=>Err(cancelled()),
            response=receive=>response.map(SecretString::into_inner).map_err(|_|cancelled()),
        }
    }
}

pub(in crate::agent_tui) struct Flow {
    signal: AbortScope,
    pub(super) rx: mpsc::Receiver<Update>,
    pub(super) task: JoinHandle<Result<String, &'static str>>,
    pub(super) answer: Option<oneshot::Sender<SecretString>>,
    pub(super) url: String,
    pub(super) code: String,
    pub(super) message: String,
    pub(super) offset: usize,
    pub(super) max_offset: usize,
    pub(super) allow_empty: bool,
}

impl Drop for Flow {
    fn drop(&mut self) {
        // Stop callback listeners and any outstanding prompt. Leave the
        // credential store in charge of completing an already started write.
        self.signal.abort();
    }
}

impl Flow {
    pub(super) fn start(
        runtime: ModelRuntime,
        provider: String,
        mode: CredentialsStoreMode,
    ) -> Self {
        let signal = AbortScope::new();
        let (tx, rx) = mpsc::channel(8);
        let interaction = Interaction {
            tx,
            signal: signal.clone(),
        };
        let task = tokio::spawn(async move {
            let saved = runtime
                .login(
                    &provider,
                    AuthType::OAuth,
                    &interaction,
                    provider_login::options(mode),
                )
                .await
                .map_err(|e| match e {
                    ModelRuntimeError::CredentialSync(_) => {
                        "已保存授权，会话刷新失败。请用 /model refresh 重试。"
                    }
                    _ => "账号授权未完成，请重新登录或改用 API 密钥。",
                })?;
            let result = provider_login::signed_in(&saved);
            clear_credential(saved);
            if runtime.get_provider_auth_status(&provider).source
                == Some(kiana_config::models::composer::AuthStatusSource::Runtime)
            {
                runtime
                    .remove_runtime_api_key(&provider, Default::default())
                    .await
                    .map_err(|_| "已保存授权，但本会话仍在使用原密钥。请重新启动。")?;
            }
            Ok(result)
        });
        Self {
            signal,
            rx,
            task,
            answer: None,
            url: String::new(),
            code: String::new(),
            message: "正在准备授权…".into(),
            offset: 0,
            max_offset: 0,
            allow_empty: false,
        }
    }

    pub(super) fn expired_prompt(&self) -> bool {
        self.answer.as_ref().is_some_and(oneshot::Sender::is_closed)
    }

    pub(super) fn submit(&mut self, value: SecretString) -> Result<(), String> {
        let Some(sender) = self.answer.take() else {
            return Err("正在等待渠道确认。".into());
        };
        self.message = "正在验证授权…".into();
        sender
            .send(value)
            .map_err(|_| "本次授权输入已结束。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn finishing_the_browser_flow_cancels_only_its_own_pending_prompt() {
        let (tx, mut rx) = mpsc::channel(8);
        let ui = Interaction {
            tx,
            signal: AbortScope::new(),
        };
        let child = AbortScope::new();
        let pending = ui.prompt(AuthPromptRequest::with_signal(
            AuthPrompt::ManualCode {
                message: "callback".into(),
                placeholder: None,
            },
            child.clone(),
        ));
        tokio::pin!(pending);
        let prompt = tokio::select! {
            event=rx.recv()=>event.unwrap(),
            _=&mut pending=>panic!("login did not wait for input"),
        };
        let Update::Prompt(_, reply) = prompt else {
            panic!("expected prompt")
        };
        child.abort();
        assert!(pending.await.is_err());
        assert!(reply.is_closed());
        assert!(!ui.signal.is_aborted());
    }
}
