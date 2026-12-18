//! 在没有 Tokio 运行时的情况下固定投递顺序，避免靠调度速度碰撞重入窗口。

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use futures::FutureExt;
use kiana_mcp::testing::create_in_memory_transport_pair;
use serde_json::json;

// 无运行时的同步路径会排空队列。监听器里的发送只入队，两种情况都应立即返回。
fn finish<E: std::fmt::Debug>(operation: impl Future<Output = Result<(), E>>) {
    operation.now_or_never().expect("must not block").unwrap();
}

#[test]
fn replies_wait_for_every_listener_of_the_originating_message() {
    let (client, server) = create_in_memory_transport_pair().into_parts();
    finish(client.start());
    finish(server.start());
    let order = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&order);
    let responder = server.clone();
    let _first = server.on_message(move |_| {
        finish(responder.send(json!("reply one")));
        finish(responder.send(json!("reply two")));
        log.lock().unwrap().push("first".to_owned());
        Ok(())
    });
    let log = Arc::clone(&order);
    let _second = server.on_message(move |_| {
        log.lock().unwrap().push("second".to_owned());
        Ok(())
    });
    let log = Arc::clone(&order);
    let _receive = client.on_message(move |msg| {
        log.lock().unwrap().push(msg.as_str().unwrap().to_owned());
        Ok(())
    });
    finish(client.send(json!("request")));
    assert_eq!(
        *order.lock().unwrap(),
        ["first", "second", "reply one", "reply two"]
    );
}

// 对端已经在另一个线程排空队列时，仅推迟新任务的启动无法阻止它提前取走回复。
#[test]
fn a_running_drainer_parks_at_a_reply_until_the_sender_finishes_emitting() {
    const TIMEOUT: Duration = Duration::from_secs(5);
    let (client, server) = create_in_memory_transport_pair().into_parts();
    finish(client.start());
    finish(server.start());
    let (started, first_active) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    let (finished, drained) = mpsc::channel();
    let order = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&order);
    let paused = Mutex::new(paused);
    let _receive = client.on_message(move |msg| {
        if msg == "first" {
            started.send(()).unwrap();
            paused.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        } else {
            log.lock().unwrap().push(msg.as_str().unwrap().to_owned());
        }
        Ok(())
    });
    let sender = server.clone();
    let worker = std::thread::spawn(move || {
        finish(sender.send(json!("first")));
        finished.send(()).unwrap();
    });
    first_active.recv_timeout(TIMEOUT).unwrap();
    let drained = Mutex::new(drained);
    let log = Arc::clone(&order);
    let responder = server.clone();
    let _respond = server.on_message(move |_| {
        finish(responder.send(json!("reply")));
        resume.send(()).unwrap();
        drained.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        // 队首还在等待。另一线程发出的普通消息也不能越过它，即使发送方放弃等待。
        let other = responder.clone();
        let waiting =
            std::thread::spawn(move || other.send(json!("later")).now_or_never().is_none());
        assert!(waiting.join().unwrap());
        log.lock().unwrap().push("sender finished".to_owned());
        Ok(())
    });
    finish(client.send(json!("request")));
    worker.join().unwrap();
    assert_eq!(
        *order.lock().unwrap(),
        ["sender finished", "reply", "later"]
    );
}

#[test]
fn a_panicking_sender_releases_its_enqueued_reply_and_restores_normal_delivery() {
    let (client, server) = create_in_memory_transport_pair().into_parts();
    finish(client.start());
    finish(server.start());
    let (sent, received) = mpsc::channel();
    let _receive = client.on_message(move |msg| {
        sent.send((msg.clone(), std::thread::panicking())).unwrap();
        Ok(())
    });
    let responder = server.clone();
    let _respond = server.on_message(move |_| {
        finish(responder.send(json!("reply")));
        panic!("test listener stopped");
    });
    finish(client.send(json!("request")));
    finish(server.send(json!("after")));
    assert_eq!(received.try_recv().unwrap(), (json!("reply"), false));
    assert_eq!(received.try_recv().unwrap(), (json!("after"), false));
}
