use super::*;
use serde_json::json;

fn output_frame(kind: u8, id: u32) -> Frame {
    Frame::with_payload(kind, id, json!({}), vec![0u8; 4])
}

#[cfg(unix)]
#[test]
fn replay_reports_evicted_frames_and_queues_live_output_after_replay() {
    let output = Output::detachable();
    assert_eq!(output.attach(), 1);
    output.register(7, StreamKind::Exec, 1);
    for _ in 0..5 {
        output.bulk(
            Frame::with_payload(
                frame::EVENT,
                7,
                json!({"kind": "output"}),
                vec![b'a'; 1024 * 1024],
            ),
            None,
        );
    }
    output.disconnect();
    assert_eq!(output.attach(), 2);
    output.resume(8, 0).unwrap();
    output.reply(
        Frame::new(frame::RESULT, 7, json!({"exitCode": 3})),
        true,
        1,
        || {},
    );
    output.close();
    let mut written = Vec::new();
    output.run(&mut written).unwrap();
    let mut wire = written.as_slice();
    let reply = frame::read_frame(&mut wire).unwrap().unwrap();
    assert_eq!(reply.id, 8);
    assert_eq!(
        reply.json,
        json!({"oldestSeq": 3, "throughSeq": 5, "truncated": true})
    );
    for seq in 3..=6 {
        let frame = frame::read_frame(&mut wire).unwrap().unwrap();
        assert_eq!(frame.id, 7);
        assert_eq!(frame.json["seq"], seq);
        if seq == 6 {
            assert_eq!(frame.json["exitCode"], 3);
        }
    }
    assert!(frame::read_frame(&mut wire).unwrap().is_none());
}

#[test]
fn oversized_frames_cannot_break_the_stdout_writer() {
    let output = Output::default();
    let counter = Arc::new(AtomicUsize::new(0));
    output.bulk(
        Frame::with_payload(frame::EVENT, 1, json!({}), vec![0; frame::MAX_FRAME]),
        Some(counter.clone()),
    );
    output.control(Frame::new(
        frame::RESULT,
        2,
        json!({ "large": "x".repeat(frame::MAX_FRAME) }),
    ));
    output.control(Frame::new(frame::PING, 0, json!({})));
    output.bulk(output_frame(frame::EVENT, 3), Some(counter.clone()));
    output.close();
    let mut written = Vec::new();
    output.run(&mut written).unwrap();
    let mut wire = written.as_slice();
    let error = frame::read_frame(&mut wire).unwrap().unwrap();
    assert_eq!((error.kind, error.id), (frame::ERROR, 2));
    assert_eq!(error.json["code"], "E2BIG");
    assert_eq!(
        frame::read_frame(&mut wire).unwrap().unwrap().kind,
        frame::PING
    );
    assert_eq!(frame::read_frame(&mut wire).unwrap().unwrap().id, 3);
    assert!(wire.is_empty());
    assert_eq!(counter.load(Ordering::SeqCst), 0);
}

#[test]
fn invalid_data_from_stdout_is_a_transport_error() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::InvalidData))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let output = Output::default();
    let counter = Arc::new(AtomicUsize::new(0));
    for id in 1..=2 {
        output.bulk(output_frame(frame::EVENT, id), Some(counter.clone()));
    }
    assert_eq!(
        output.run(&mut Broken).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(counter.load(Ordering::SeqCst), 0);
    assert!(output.is_idle());
}

#[test]
fn control_frames_go_before_queued_bulk_output() {
    let output = Output::default();
    output.bulk(output_frame(frame::EVENT, 1), None);
    output.bulk(output_frame(frame::EVENT, 2), None);
    // A result queued behind a long bulk stream still goes first.
    output.control(Frame::new(frame::RESULT, 3, json!({ "ok": true })));
    let mut written = Vec::new();
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| output.run(&mut written).unwrap());
        // Wait until the writer drained the queues, then stop it.
        for _ in 0..100 {
            if output
                .queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .bulk
                .frames
                .is_empty()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(50));
        output.close();
        writer.join().unwrap();
    });
    let mut reader = written.as_slice();
    let first = crate::frame::read_frame(&mut reader).unwrap().unwrap();
    assert_eq!((first.kind, first.id), (frame::RESULT, 3));
}

#[test]
fn wait_for_room_returns_once_the_bulk_bytes_are_written() {
    let output = Output::default();
    // A bulk frame larger than the 4 MiB limit blocks senders until the writer finishes it.
    let big = Frame::with_payload(frame::EVENT, 1, json!({}), vec![0u8; BULK_LIMIT + 1]);
    output.bulk(big, None);
    let stop = AtomicBool::new(false);
    let waiting = std::thread::scope(|scope| {
        let ready = scope.spawn(|| {
            output.wait_for_room(&stop);
            true
        });
        // The writer finishes the frame, then room is available.
        let writer = scope.spawn(|| {
            let mut written = Vec::new();
            output.run(&mut written).unwrap()
        });
        std::thread::sleep(Duration::from_millis(200));
        output.close();
        let ready = ready.join().unwrap();
        writer.join().unwrap();
        ready
    });
    assert!(waiting);
}

#[test]
fn wait_for_room_stops_when_the_flag_is_set() {
    let output = Output::default();
    output.bulk(
        Frame::with_payload(frame::EVENT, 1, json!({}), vec![0u8; BULK_LIMIT + 1]),
        None,
    );
    let stop = AtomicBool::new(true);
    let started = std::time::Instant::now();
    output.wait_for_room(&stop);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn close_wakes_a_waiting_writer() {
    let output = Output::default();
    let mut written = Vec::new();
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| output.run(&mut written).unwrap());
        std::thread::sleep(Duration::from_millis(50));
        output.close();
        writer.join().unwrap();
    });
    assert!(written.is_empty());
}

#[test]
fn run_drains_control_and_bulk_in_order_and_decrements_unsent() {
    let output = Output::default();
    let counter = Arc::new(AtomicUsize::new(0));
    output.bulk(output_frame(frame::EVENT, 1), Some(counter.clone()));
    output.bulk(output_frame(frame::EVENT, 2), Some(counter.clone()));
    output.control(Frame::new(frame::RESULT, 9, json!({})));
    assert_eq!(counter.load(Ordering::SeqCst), 2);
    let mut written = Vec::new();
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| output.run(&mut written).unwrap());
        // Wait until everything queued was written, then close.
        for _ in 0..100 {
            if counter.load(Ordering::SeqCst) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        output.close();
        writer.join().unwrap();
    });
    assert_eq!(counter.load(Ordering::SeqCst), 0);
    let mut reader = written.as_slice();
    let mut ids = Vec::new();
    while let Ok(Some(next)) = crate::frame::read_frame(&mut reader) {
        ids.push(next.id);
    }
    assert_eq!(ids, [9, 1, 2], "control first, then bulk in order");
}
