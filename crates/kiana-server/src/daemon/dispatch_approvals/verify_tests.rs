use super::*;

#[test]
fn fresh_owner_lookup_binds_the_entire_instance_and_fails_closed() {
    let card = WorkApproval {
        request_id: "same".into(),
        instance_id: Some("one".into()),
        ticket_id: "ticket".into(),
        project: "project".into(),
        work_id: 1,
        run_id: "run".into(),
        tool: "read".into(),
        summary: "A".into(),
        reason: "review".into(),
        expires_at: 100,
        allow_once: true,
        allow_ticket: false,
    };
    assert_eq!(
        classify_presence(&card, Some(Some(card.clone())), 99),
        ApprovalPresence::Pending
    );
    assert_eq!(
        classify_presence(&card, None, 99),
        ApprovalPresence::NotPending
    );
    assert_eq!(
        classify_presence(&card, Some(None), 99),
        ApprovalPresence::Unknown
    );
    assert_eq!(
        classify_presence(&card, Some(Some(card.clone())), 100),
        ApprovalPresence::NotPending
    );
    let mut replaced = card.clone();
    replaced.instance_id = Some("two".into());
    assert_eq!(
        classify_presence(&card, Some(Some(replaced)), 99),
        ApprovalPresence::NotPending
    );
    let mut changed = card.clone();
    changed.summary = "B".into();
    assert_eq!(
        classify_presence(&card, Some(Some(changed)), 99),
        ApprovalPresence::NotPending
    );
}

#[tokio::test]
async fn verify_http_requires_bearer_and_uses_owner_reply() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    let (queue, _decisions) = mpsc::channel(1);
    let (verify, mut requests) = mpsc::channel(1);
    let mut server = DaemonServer::new(
        EventFeed::new(),
        DaemonConfig {
            auth_token: Some("secret".into()),
            ..Default::default()
        },
    );
    server.dispatch = Some(Gateway {
        cards: Default::default(),
        queue,
        verify,
    });
    let card = WorkApproval {
        request_id: "request".into(),
        instance_id: Some("instance".into()),
        ticket_id: "ticket".into(),
        project: "project".into(),
        work_id: 1,
        run_id: "run".into(),
        tool: "read".into(),
        summary: "A".into(),
        reason: "review".into(),
        expires_at: now_ms() + 60_000,
        allow_once: true,
        allow_ticket: false,
    };
    let body = kiana_json::stringify_native(&json!(card));
    async fn post(server: DaemonServer, body: &str, bearer: &str) -> String {
        let (mut client, stream) = duplex(16 * 1024);
        let address = SocketAddr::from(([127, 0, 0, 1], 8123));
        tokio::spawn(async move {
            server
                .serve_test_connection_io(stream, address)
                .await
                .unwrap();
        });
        let wire = format!(
            "POST /verify HTTP/1.1\r\nHost: 127.0.0.1:8123\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        client.write_all(wire.as_bytes()).await.unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        response
    }
    let denied = post(server.clone(), &body, "wrong").await;
    assert!(denied.starts_with("HTTP/1.1 403 "));
    let error: Value = serde_json::from_str(denied.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(error["error"]["code"], "E_TOKEN_INVALID");
    assert!(requests.try_recv().is_err());
    let receive = async {
        let (received, reply) = requests.recv().await.unwrap();
        assert_eq!(received, card);
        reply.send(ApprovalPresence::Unknown).unwrap();
    };
    let (response, ()) = tokio::join!(post(server, &body, "secret"), receive);
    assert!(response.starts_with("HTTP/1.1 200 "));
    let result: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(result["state"], "unknown");
}
