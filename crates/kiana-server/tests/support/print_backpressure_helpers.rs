/// 构造一个立即完成一次 assistant 消息的真实 [`kiana_agent_core::Agent`]。
fn backpressure_test_agent() -> kiana_agent_core::Agent {
    use kiana_ai::event_stream::AssistantMessageEventStream;
    use kiana_ai::types::{
        AssistantMessage, AssistantMessageEvent, AssistantRole, DoneReason, StopReason,
    };

    let stream_fn: kiana_agent_core::types::StreamFn = Arc::new(|_model, _context, _options| {
        Box::pin(async move {
            let message = AssistantMessage {
                role: AssistantRole::Assistant,
                stop_reason: StopReason::Stop,
                ..Default::default()
            };
            let stream = AssistantMessageEventStream::new();
            let _ = stream.push(AssistantMessageEvent::Done {
                reason: DoneReason::Stop,
                message: Box::new(message),
            });
            Ok(stream)
        })
    });
    kiana_agent_core::Agent::new(kiana_agent_core::AgentOptions {
        stream_fn: Some(stream_fn),
        ..Default::default()
    })
    .expect("construct the backpressure test agent")
}

async fn wait_until(mut predicate: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for condition"
        );
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
}
