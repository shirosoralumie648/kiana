use super::*;
use tokio::io::AsyncWriteExt;

#[cfg(unix)]
#[tokio::test]
async fn deadline_includes_descendant_holding_noisy_pipe() {
    let directory = tempfile::tempdir().unwrap();
    let child = tokio::process::Command::new("sh")
        .current_dir(directory.path())
        .args([
            "-c",
            "head -c 262144 /dev/zero; (sleep 2; touch survived) &",
        ])
        .process_group(0)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = tokio::time::Instant::now();
    let (_, timed_out, stdout, _) = capture_child(child, start + Duration::from_millis(500)).await;
    assert!(timed_out);
    assert!(stdout.starts_with('\0'));
    assert!(stdout.len() < OUTPUT_LIMIT_BYTES + 32);
    assert!(start.elapsed() < Duration::from_secs(2));
    tokio::time::sleep_until(start + Duration::from_millis(2500)).await;
    assert!(!directory.path().join("survived").exists());
}

#[tokio::test]
async fn read_pipe_bounded_caps_memory_and_marks_truncated() {
    let (mut writer, reader) = tokio::io::duplex(4096);
    let sink = Arc::new(Mutex::new(BoundedPipeCapture::default()));
    let sink_reader = Arc::clone(&sink);
    let handle = tokio::spawn(async move {
        read_pipe_bounded(Some(reader), 128, sink_reader).await;
    });
    let payload = vec![b'a'; 1024 * 64];
    writer.write_all(&payload).await.expect("write payload");
    drop(writer);

    let (capture, timed_out) = collect_bounded_pipe(
        handle,
        sink,
        tokio::time::Instant::now() + Duration::from_secs(2),
    )
    .await;
    assert!(!timed_out);
    assert_eq!(capture.bytes.len(), 128);
    assert!(capture.truncated);
    let formatted = format_bounded_output(capture);
    assert!(formatted.ends_with("\n… (truncated)"));
}

#[tokio::test]
async fn collect_bounded_pipe_enforces_deadline_and_keeps_prefix() {
    let (mut writer, reader) = tokio::io::duplex(1024);
    let sink = Arc::new(Mutex::new(BoundedPipeCapture::default()));
    let sink_reader = Arc::clone(&sink);
    let handle = tokio::spawn(async move {
        read_pipe_bounded(Some(reader), 128, sink_reader).await;
    });
    writer
        .write_all(b"partial-before-hang")
        .await
        .expect("write prefix");
    writer.flush().await.expect("flush prefix");
    // 刻意不 drop(writer)，模拟孙进程继续持有管道写端不关闭 EOF。
    let started = Instant::now();
    let (capture, timed_out) = collect_bounded_pipe(
        handle,
        sink,
        tokio::time::Instant::now() + Duration::from_millis(80),
    )
    .await;
    assert!(timed_out);
    assert!(started.elapsed() < Duration::from_secs(2));
    let formatted = format_bounded_output(capture);
    assert!(formatted.starts_with("partial-before-hang"));
    assert!(formatted.ends_with("\n… (truncated)"));
    drop(writer);
}
