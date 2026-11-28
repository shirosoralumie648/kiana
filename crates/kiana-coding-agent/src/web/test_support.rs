//! Web 单测共用的脚本化单跳传输。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;

use super::http::{
    RedirectUrlCheck, WebFetchResponse, WebHttpRequest, WebHttpResponse, WebTransport,
    WebTransportError, follow_fetch_redirects,
};

type Outcome = Result<WebHttpResponse, WebTransportError>;

#[derive(Default)]
pub(crate) struct ScriptedTransport {
    responses: Mutex<VecDeque<Outcome>>,
    requests: Mutex<Vec<WebHttpRequest>>,
    delay: Duration,
}

impl ScriptedTransport {
    pub(crate) fn new(responses: Vec<Outcome>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(responses.into()),
            ..Self::default()
        })
    }

    pub(crate) fn delayed(delay: Duration) -> Self {
        Self {
            delay,
            ..Self::default()
        }
    }

    pub(crate) fn requests(&self) -> Vec<WebHttpRequest> {
        self.requests.lock().expect("scripted requests").clone()
    }
}

#[async_trait]
impl WebTransport for ScriptedTransport {
    async fn execute(&self, request: WebHttpRequest) -> Outcome {
        let outcome = {
            let mut responses = self.responses.lock().expect("scripted responses");
            // 并行抓取时，优先按显式的响应 URL 匹配脚本。
            let matched = responses.iter().position(
                |response| matches!(response, Ok(response) if response.final_url == request.url),
            );
            self.requests
                .lock()
                .expect("scripted requests")
                .push(request);
            matched
                .and_then(|index| responses.remove(index))
                .or_else(|| responses.pop_front())
        };
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        outcome.expect("scripted response")
    }

    async fn execute_for_fetch(
        &self,
        request: WebHttpRequest,
        redirect_url_check: Option<&RedirectUrlCheck>,
    ) -> Result<WebFetchResponse, WebTransportError> {
        follow_fetch_redirects(request, redirect_url_check, |hop| self.execute(hop)).await
    }
}

pub(crate) fn response(url: &str, content_type: &str, body: impl AsRef<[u8]>) -> WebHttpResponse {
    WebHttpResponse {
        status: 200,
        headers: vec![("content-type".to_string(), content_type.to_string())],
        body: body.as_ref().to_vec(),
        final_url: url.to_string(),
    }
}

pub(crate) fn redirect(from: &str, status: u16, location: &str) -> WebHttpResponse {
    WebHttpResponse {
        status,
        headers: vec![("location".to_string(), location.to_string())],
        body: Vec::new(),
        final_url: from.to_string(),
    }
}
