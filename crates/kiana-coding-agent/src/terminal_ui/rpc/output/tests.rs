use super::super::{send_request, serve_external};
use super::*;
use futures::FutureExt;
use std::{io, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader, duplex};

fn pair() -> (Output, Packets) {
    channel(true, CancellationToken::new(), CancellationToken::new())
}

#[tokio::test]
async fn slow_terminal_backpressures_the_writer_then_delivers_every_frame_in_order() {
    let (writer, mut packets) = pair();
    let count = MAX_FRAMES * 2;
    let produce = async {
        for i in 0..count {
            writer.write_raw(&format!("{i}\n"));
            writer.wait_for_backpressure().await;
        }
        writer.flush().await;
    };
    tokio::pin!(produce);
    assert!(produce.as_mut().now_or_never().is_none());
    assert_eq!(packets.receiver.len(), SOFT_FRAMES);
    let consume = async {
        for i in 0..count {
            assert_eq!(packets.recv().await.unwrap(), json!(i));
            assert!(packets.receiver.len() < SOFT_FRAMES);
        }
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(produce, consume)
    })
    .await
    .expect("writer and terminal should finish when consumption resumes");
    assert!(!writer.overload.is_cancelled());
    assert_eq!(writer.progress.borrow().bytes, 0);
}

#[tokio::test]
async fn a_large_frame_can_cross_the_soft_byte_limit_and_resume() {
    let (writer, mut packets) = pair();
    let frame = format!("\"{}\"", "x".repeat(MAX_LINE_BYTES - 2));
    writer.write_raw(&frame);
    let mut wait = writer.wait_for_backpressure();
    assert!(wait.as_mut().now_or_never().is_none());
    assert_eq!(writer.progress.borrow().bytes, MAX_LINE_BYTES);
    writer.write_raw(r#"{"type":"response","id":1}"#);
    assert_eq!(
        packets.try_recv().unwrap().unwrap().as_str().unwrap().len(),
        MAX_LINE_BYTES - 2
    );
    // A later response does not hold the first writer hostage.
    assert!(wait.now_or_never().is_some());
    assert!(writer.flush().now_or_never().is_none());
    assert_eq!(packets.try_recv().unwrap().unwrap()["id"], 1);
    assert!(writer.flush().now_or_never().is_some());
}

#[tokio::test]
async fn approvals_and_interrupts_can_be_sent_while_the_producer_waits() {
    let (writer, mut packets) = pair();
    writer.write_raw(r#"{"type":"extension_ui_request","id":"approval"}"#);
    writer.write_raw(&"0\n".repeat(SOFT_FRAMES));
    let mut wait = writer.wait_for_backpressure();
    assert!(wait.as_mut().now_or_never().is_none());
    assert_eq!(packets.try_recv().unwrap().unwrap()["id"], "approval");
    writer.write_raw(r#"{"type":"response","id":"turn"}"#);
    let (mut input, reader) = duplex(1024);
    let mut reader = BufReader::new(reader).lines();
    for command in [
        json!({"type":"extension_ui_response","id":"approval","cancelled":true}),
        json!({"type":"abort"}),
    ] {
        send_request(&mut input, &packets.input_closed, &command)
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        assert_eq!(kiana_json::parse_native(&line).unwrap(), command);
    }
    assert!(wait.as_mut().now_or_never().is_none());
    for _ in 0..SOFT_FRAMES {
        assert_eq!(packets.try_recv().unwrap().unwrap(), 0);
    }
    assert!(wait.now_or_never().is_some());
    drop(writer);
    assert!(!packets.is_closed());
    assert!(packets.subscribe_wake().has_changed().unwrap());
    assert_eq!(packets.recv().await.unwrap()["id"], "turn");
    assert!(packets.is_closed());
}

#[tokio::test]
async fn disconnect_or_stop_releases_pressure_and_flush_without_a_read() {
    for disconnect in [true, false] {
        let (writer, packets) = pair();
        writer.write_raw(&"1\n".repeat(SOFT_FRAMES));
        let mut pressure = writer.wait_for_backpressure();
        let mut flush = writer.flush();
        assert!(pressure.as_mut().now_or_never().is_none());
        assert!(flush.as_mut().now_or_never().is_none());
        if disconnect {
            drop(packets);
        } else {
            writer.stop.cancel();
        }
        assert!(pressure.now_or_never().is_some());
        assert!(flush.now_or_never().is_some());
    }
}

#[tokio::test]
async fn a_synchronous_overrun_fails_even_a_blocked_client_and_never_resumes_writing() {
    let (writer, mut packets) = pair();
    writer.write_raw(&"1\n".repeat(MAX_FRAMES));
    assert!(!writer.overload.is_cancelled());
    let client = serve_external(&writer.overload, std::future::pending());
    tokio::pin!(client);
    assert!(client.as_mut().now_or_never().is_none());
    writer.write_raw("2\n");
    let error = client.now_or_never().unwrap().unwrap_err();
    assert!(error.to_string().contains("输出积压"));
    assert!(packets.recv().await.is_none());
    assert!(packets.input_closed.is_cancelled());
    assert!(packets.try_recv().is_err());
    let pending = packets.receiver.try_recv().unwrap();
    assert_eq!(packets.decode(&pending), 1);
    writer.write_raw("3\n");
    assert_eq!(packets.receiver.len(), MAX_FRAMES - 1);
    assert_eq!(writer.progress.borrow().bytes, MAX_FRAMES - 1);
}

#[tokio::test]
async fn bytes_alone_bound_a_burst_before_the_record_limit() {
    let (writer, packets) = pair();
    let line = "1".repeat(MAX_LINE_BYTES);
    for _ in 0..MAX_BYTES / MAX_LINE_BYTES {
        writer.write_raw(&line);
    }
    assert!(!writer.overload.is_cancelled());
    writer.write_raw("0");
    assert!(writer.overload.is_cancelled());
    assert_eq!(packets.receiver.len(), MAX_BYTES / MAX_LINE_BYTES);
    assert_eq!(writer.progress.borrow().bytes, MAX_BYTES);
}

#[tokio::test]
async fn oversized_input_writes_nothing_and_shutdown_releases_a_partial_write() {
    let (writer, mut packets) = pair();
    let (mut input, mut reader) = duplex(8);
    let too_big = Value::String("x".repeat(MAX_LINE_BYTES - 1));
    let rejected = send_request(&mut input, &packets.input_closed, &too_big);
    assert_eq!(
        rejected.now_or_never().unwrap().unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(reader.read_u8().now_or_never().is_none());
    let closed = packets.input_closed.clone();
    let request = json!({"type":"get_commands"});
    let sending = send_request(&mut input, &closed, &request);
    tokio::pin!(sending);
    assert!(sending.as_mut().now_or_never().is_none());
    writer.write_raw("42");
    let mut flush = writer.flush();
    assert!(flush.as_mut().now_or_never().is_none());
    assert_eq!(
        sending.now_or_never().unwrap().unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(packets.recv().await.unwrap(), 42);
    assert!(flush.now_or_never().is_some());
}
