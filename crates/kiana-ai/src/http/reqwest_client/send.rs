//! Native transport submission and response lifetime.

use super::{
    ABORTED_MESSAGE, ByteStream, Client, HttpError, HttpRequest, HttpResponse, Policy,
    ProviderResponse, ReqwestHttpClient, ResponseByteStream, TransportErrorKind, content_codings,
    decoded_body, map_reqwest_error, response_headers,
};
use std::{pin::Pin, time::Duration};
use tokio_util::sync::CancellationToken;

impl ReqwestHttpClient {
    pub(super) async fn send(
        &self,
        request: HttpRequest,
        signal: Option<&CancellationToken>,
        model: bool,
    ) -> Result<HttpResponse, HttpError> {
        // 阶段 1：装配。非法 method / URL / header 都在这里返回，尚未发生网络 IO。
        let managed = model && crate::http::current_model_dispatch().is_some();
        let client = if managed {
            let managed = self.managed.as_ref().ok_or_else(|| {
                HttpError::model_blocked("自定义 HTTP 客户端不支持后台请求收尾控制")
            })?;
            managed
                .client
                .get_or_init(|| {
                    Self::build_client(
                        Client::builder()
                            .redirect(Policy::none())
                            .retry(reqwest::retry::never()),
                        managed.read_timeout,
                    )
                })
                .as_ref()
                .map_err(Clone::clone)?
        } else {
            &self.client
        };
        let (builder, url) = Self::build_request(client, &request)?;
        // deadline 只计算一次：等响应头与后续读 body 共用同一截止时刻，使整条请求受
        // 同一个超时约束（模块文档有 Node 实测依据）。
        let deadline = request
            .timeout_ms
            .map(|timeout_ms| tokio::time::Instant::now() + Duration::from_millis(timeout_ms));
        let send = async {
            let wire = async move { builder.send().await };
            let attempt = async {
                let (result, receipt) = if managed {
                    crate::http::dispatch_model_attempt(wire, signal).await?
                } else {
                    (wire.await, None)
                };
                result
                    .map(|response| (response, receipt))
                    .map_err(|error| map_reqwest_error(error, Some(&url)))
            };
            // 第一段：等响应头。超时信号覆盖整条请求（见模块文档），body 由下面的流继续受
            // 同一 deadline 约束。
            match deadline {
                Some(deadline) => match tokio::time::timeout_at(deadline, attempt).await {
                    Ok(result) => result,
                    Err(_) => Err(HttpError::at_url(TransportErrorKind::Timeout, Some(&url))),
                },
                None => attempt.await,
            }
        };
        // `biased` 让取消优先，与 `AbortSignal.any([signal, timeout])` 中调用方 signal 的
        // 优先地位一致。
        let (response, receipt) = match signal {
            Some(signal) => tokio::select! {
                biased;
                _ = signal.cancelled() => return Err(HttpError::new(ABORTED_MESSAGE)),
                result = send => result?,
            },
            None => send.await?,
        };

        // 阶段 3：响应头已到。先固化状态码与头；非 2xx 不判错（provider 要读错误体）。
        let status = response.status().as_u16();
        if status == 407 {
            return Err(HttpError::at_url(
                TransportErrorKind::ProxyAuthentication,
                Some(response.url()),
            )
            .with_response_status(Some(status)));
        }
        let headers = response_headers(response.headers());
        // `fetch` 只在“有 body 的响应”上解压：HEAD/CONNECT 与 101/204/205/304 不装饰。
        let decodable = request.method != "HEAD"
            && request.method != "CONNECT"
            && !matches!(status, 101 | 204 | 205 | 304);
        // 编码个数超限在这里直接失败（错误发生在头阶段，不会产出 `HttpResponse`）；
        // 未知编码则得到空列表，body 原样透传。
        let codings = if decodable {
            content_codings(response.headers())?
        } else {
            Vec::new()
        };
        // 阶段 4：body。超时 sleep 与取消 future 与响应流一起存进结构体，每次 poll 先
        // 检查它们；`cancelled_owned` 取得 token 所有权，才能跨出本函数的借用生命周期。
        let inner: ByteStream = Box::pin(ResponseByteStream {
            endpoint: response.url().origin().ascii_serialization(),
            inner: Box::pin(response.bytes_stream()),
            status,
            sleep: deadline.map(|instant| Box::pin(tokio::time::sleep_until(instant))),
            cancelled: signal.map(|token| {
                let future: Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
                    Box::pin(token.clone().cancelled_owned());
                future
            }),
            armed: true,
            failed: false,
        });
        let body = decoded_body(inner, codings, status);
        let body = match receipt {
            Some(receipt) => receipt.track_body(body),
            None => body,
        };
        Ok(HttpResponse {
            response: ProviderResponse { status, headers },
            body,
        })
    }
}
