//! 退出码矩阵（spec §3.4）的端到端 seam 测试：RPC 的 EOF / 扩展 shutdownHandler /
//! SIGTERM / SIGHUP，以及 print 模式的同组信号语义。
//!
//! 这些测试只使用各生产单元冻结的 seam，不新增任何 hook：
//!
//! - RPC：`RpcServer::run_with_input`（stdin EOF -> 0）、`rebind_session` 捕获
//!   `ExtensionBindings::shutdown_handler` 后 `check_shutdown_requested`（-> 0）、
//!   `RunSignal::{Term,Hup}` 的纯映射与 `shutdown_for_signal`（143/129 + flush 规则）。
//! - print：`print_signal_exit_code` / `print_signal_skips_flush` 与
//!   `run_print_mode_signal_for_test`（同一组退出码 143/129、dispose 恰好一次、stdout 零字节）。
//!   注意 print 的 flush 规则与 RPC 不同：TS `print-mode.ts` 的两条信号路径都不调用
//!   `flushRawStdout`（spec §2.3.2、§4.7），只有 RPC 的 SIGHUP 才 flush（spec §2.6.9）。
//!
//! 所有 `run_*_mode` / `run_with_input` future 都是 `!Send`，因此在
//! `tokio::task::LocalSet` 里驱动。真实 OS 信号在子进程里验证，仅 `cfg(unix)`：
//! 2 条 JSON 中途信号用例直接在进程内起子进程运行，不依赖 `KIANA_BIN`；需要编译好的
//! `kiana` 二进制的 5 条信号用例保留 `#[ignore]`，由 `.github/workflows/gate-check.yml`
//! 的 `sdk-real-binary` 任务设置 `KIANA_BIN` 运行。
//!
//! TS 对应：`shutdown()` 的 `process.exit(143/129)` 分支，见 `rpc-mode.ts`
//! `registerSignalHandlers` 与 `print-mode.ts` 的同一逻辑。Rust 侧不调用
//! `process::exit`，退出码通过返回值表达，便于断言 dispose/flush 的顺序。

#![allow(clippy::arc_with_non_send_sync)]

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use kiana_ext_api::types::{ForkOptions, NewSessionOptions, SwitchSessionOptions};
use kiana_ext_api::{BoxFuture, LocalBoxFuture};
use kiana_server::rpc_mode::{AgentSessionFacade, RpcServer, RpcSessionHost, RunSignal};
use kiana_server::{
    PrintModeOptions, PrintRuntimeHost, PrintSession, PrintSignal, RawStdout,
    print_signal_exit_code, print_signal_skips_flush, run_print_mode_signal_for_test,
};
use kiana_session::agent_session::{
    AgentSession, AgentSessionEventListener, AgentSessionUnsubscribe, ExtensionBindings,
};
use kiana_session::agent_session_runtime::{ForkSessionResult, SessionReplacementResult};

// ============================================================================
// 共享夹具
// ============================================================================

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 在 `LocalSet` 上驱动 `!Send` future（与生产调用方一致）。
fn run<F: Future>(future: F) -> F::Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(tokio::task::LocalSet::new().run_until(future))
}

/// mock 宿主与 stdout 共享的事件序列，用于断言 “dispose 在返回退出码之前”。
#[derive(Clone, Default)]
struct OrderLog(Arc<Mutex<Vec<String>>>);

impl OrderLog {
    fn push(&self, event: &str) {
        lock(&self.0).push(event.to_string());
    }

    fn events(&self) -> Vec<String> {
        lock(&self.0).clone()
    }
}

/// 记录写入的 [`RawStdout`] 替身（不触进程级 stdout）。
struct CaptureStdout {
    writes: Mutex<Vec<String>>,
    flush_calls: AtomicUsize,
    wait_calls: AtomicUsize,
    take_overs: AtomicUsize,
    order: OrderLog,
}

impl CaptureStdout {
    fn new(order: OrderLog) -> Self {
        Self {
            writes: Mutex::new(Vec::new()),
            flush_calls: AtomicUsize::new(0),
            wait_calls: AtomicUsize::new(0),
            take_overs: AtomicUsize::new(0),
            order,
        }
    }

    fn writes(&self) -> Vec<String> {
        lock(&self.writes).clone()
    }

    fn flush_calls(&self) -> usize {
        self.flush_calls.load(Ordering::SeqCst)
    }

    fn take_overs(&self) -> usize {
        self.take_overs.load(Ordering::SeqCst)
    }
}

impl RawStdout for CaptureStdout {
    fn write_raw(&self, text: &str) {
        if !text.is_empty() {
            lock(&self.writes).push(text.to_string());
        }
    }

    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        self.wait_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }

    fn flush(&self) -> BoxFuture<'_, ()> {
        self.flush_calls.fetch_add(1, Ordering::SeqCst);
        self.order.push("flush");
        Box::pin(async {})
    }

    fn take_over(&self) {
        self.take_overs.fetch_add(1, Ordering::SeqCst);
    }
}

// ============================================================================
// RPC 服务端夹具
// ============================================================================

/// 只覆写服务端实际调用的三个方法（其余默认体都会委托给会 panic 的 `agent_session`）。
struct MockFacade {
    binds: AtomicUsize,
    bindings: Mutex<Option<ExtensionBindings>>,
}

impl MockFacade {
    fn new() -> Self {
        Self {
            binds: AtomicUsize::new(0),
            bindings: Mutex::new(None),
        }
    }

    fn bind_count(&self) -> usize {
        self.binds.load(Ordering::SeqCst)
    }

    fn take_bindings(&self) -> Option<ExtensionBindings> {
        lock(&self.bindings).take()
    }
}

#[async_trait(?Send)]
impl AgentSessionFacade for MockFacade {
    fn agent_session(&self) -> AgentSession {
        panic!("the exit-code test overrides every method the server calls")
    }

    async fn bind_extensions(&self, bindings: ExtensionBindings) {
        self.binds.fetch_add(1, Ordering::SeqCst);
        *lock(&self.bindings) = Some(bindings);
    }

    fn subscribe(&self, _listener: AgentSessionEventListener) -> AgentSessionUnsubscribe {
        Box::new(|| {})
    }
}

/// [`RpcSessionHost`] 的 mock：dispose 计数并写入顺序日志。
struct MockHost {
    facade: Arc<MockFacade>,
    dispose_calls: AtomicUsize,
    order: OrderLog,
}

impl MockHost {
    fn new(facade: Arc<MockFacade>, order: OrderLog) -> Self {
        Self {
            facade,
            dispose_calls: AtomicUsize::new(0),
            order,
        }
    }

    fn dispose_calls(&self) -> usize {
        self.dispose_calls.load(Ordering::SeqCst)
    }
}

#[async_trait(?Send)]
impl RpcSessionHost for MockHost {
    fn session(&self) -> Arc<dyn AgentSessionFacade> {
        Arc::clone(&self.facade) as Arc<dyn AgentSessionFacade>
    }

    fn set_rebind_session(
        &self,
        _callback: Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>,
    ) {
    }

    async fn new_session(
        &self,
        _options: Option<NewSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        Err("unused".to_string())
    }

    async fn switch_session(
        &self,
        _session_path: String,
        _options: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        Err("unused".to_string())
    }

    async fn fork(
        &self,
        _entry_id: String,
        _options: Option<ForkOptions>,
    ) -> Result<ForkSessionResult, String> {
        Err("unused".to_string())
    }

    async fn dispose(&self) {
        self.dispose_calls.fetch_add(1, Ordering::SeqCst);
        self.order.push("dispose");
    }
}

// ============================================================================
// print 模式夹具
// ============================================================================

type RebindCallback = Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>;

/// 信号路径记录会话控制调用顺序的替身（其余方法不会被调用）。
struct RecordingSession {
    order: OrderLog,
}

#[async_trait(?Send)]
impl PrintSession for RecordingSession {
    fn agent_session(&self) -> AgentSession {
        unreachable!("the print signal path only controls the session")
    }

    fn request_abort(&self) {
        self.order.push("request_abort");
    }

    fn abort_bash(&self) {
        self.order.push("abort_bash");
    }

    async fn wait_for_idle(&self) {
        self.order.push("wait_for_idle");
    }
}

/// [`PrintRuntimeHost`] 的 mock：纯信号路径调用 session 控制方法与 `dispose()`。
struct MockPrintHost {
    session: Option<Arc<dyn PrintSession>>,
    dispose_calls: AtomicUsize,
    order: OrderLog,
}

impl MockPrintHost {
    fn new(order: OrderLog) -> Self {
        Self {
            session: Some(Arc::new(RecordingSession {
                order: order.clone(),
            })),
            dispose_calls: AtomicUsize::new(0),
            order,
        }
    }

    fn dispose_calls(&self) -> usize {
        self.dispose_calls.load(Ordering::SeqCst)
    }
}

#[async_trait(?Send)]
impl PrintRuntimeHost for MockPrintHost {
    fn session(&self) -> Arc<dyn PrintSession> {
        self.session
            .clone()
            .expect("the print signal path reads the session")
    }

    fn set_rebind_session(&self, _callback: RebindCallback) {}

    async fn new_session(
        &self,
        _options: Option<NewSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        Err("unused".to_string())
    }

    async fn fork(
        &self,
        _entry_id: String,
        _options: Option<ForkOptions>,
    ) -> Result<ForkSessionResult, String> {
        Err("unused".to_string())
    }

    async fn switch_session(
        &self,
        _session_path: String,
        _options: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        Err("unused".to_string())
    }

    async fn dispose(&self) {
        self.dispose_calls.fetch_add(1, Ordering::SeqCst);
        self.order.push("dispose");
    }
}

// ============================================================================
// RPC：stdin EOF -> 0
// ============================================================================

/// spec §3.4：RPC stdin `end` -> 0；dispose 恰好一次，随后 flush，再返回退出码。
#[test]
fn rpc_stdin_eof_exits_with_zero() {
    run(async {
        let order = OrderLog::default();
        let facade = Arc::new(MockFacade::new());
        let host = Arc::new(MockHost::new(Arc::clone(&facade), order.clone()));
        let io = Arc::new(CaptureStdout::new(order.clone()));
        let server = RpcServer::new(
            Arc::clone(&host) as Arc<dyn RpcSessionHost>,
            Arc::clone(&io) as Arc<dyn RawStdout>,
        );

        let empty: &[u8] = &[];
        let code = Arc::clone(&server).run_with_input(empty).await;
        order.push("returned");

        assert_eq!(code, 0);
        assert_eq!(
            facade.bind_count(),
            1,
            "rebindSession binds extensions once"
        );
        assert_eq!(host.dispose_calls(), 1, "dispose runs exactly once");
        assert_eq!(io.flush_calls(), 1, "EOF shutdown flushes stdout");
        assert!(io.writes().is_empty(), "no protocol records on empty stdin");
        assert_eq!(
            io.take_overs(),
            0,
            "the server never takes over stdout itself"
        );
        // dispose 在 flush 之前，二者都在退出码返回之前。
        assert_eq!(order.events(), vec!["dispose", "flush", "returned"]);
    });
}

// ============================================================================
// RPC：扩展 shutdownHandler -> 0
// ============================================================================

/// spec §3.4：扩展请求关停（`shutdownHandler`）-> 0；经 `agent_settled`/命令结束检查后生效。
#[test]
fn rpc_extension_shutdown_handler_exits_with_zero() {
    run(async {
        let order = OrderLog::default();
        let facade = Arc::new(MockFacade::new());
        let host = Arc::new(MockHost::new(Arc::clone(&facade), order.clone()));
        let io = Arc::new(CaptureStdout::new(order.clone()));
        let server = RpcServer::new(
            Arc::clone(&host) as Arc<dyn RpcSessionHost>,
            Arc::clone(&io) as Arc<dyn RawStdout>,
        );

        // 未请求关停时什么都不做。
        assert_eq!(server.check_shutdown_requested().await, None);
        assert_eq!(host.dispose_calls(), 0);

        // `rebindSession()` 把扩展绑定交出去；捕获其中的 shutdownHandler。
        server.rebind_session().await;
        let bindings = facade.take_bindings().expect("bindExtensions was called");
        let shutdown_handler = bindings
            .shutdown_handler
            .expect("RPC mode installs a shutdown handler");
        shutdown_handler();

        let code = server.check_shutdown_requested().await;
        order.push("returned");

        assert_eq!(code, Some(0));
        assert_eq!(host.dispose_calls(), 1, "dispose runs exactly once");
        assert_eq!(io.flush_calls(), 1, "extension shutdown is not SIGTERM");
        assert!(io.writes().is_empty());
        assert_eq!(order.events(), vec!["dispose", "flush", "returned"]);
    });
}

// ============================================================================
// RPC：纯映射与 shutdown_for_signal
// ============================================================================

/// 纯映射：SIGTERM -> 143（跳过 flush），SIGHUP -> 129（flush）。
#[test]
fn run_signal_mapping_matches_the_exit_code_matrix() {
    assert_eq!(RunSignal::Term.exit_code(), 143);
    assert_eq!(RunSignal::Hup.exit_code(), 129);
    assert!(RunSignal::Term.skips_flush());
    assert!(!RunSignal::Hup.skips_flush());
}

/// `shutdown_for_signal`：退出码、flush 次数、dispose 顺序与次数。
#[test]
fn shutdown_for_signal_matches_the_exit_code_matrix() {
    run(async {
        for (signal, expected_code, expected_flushes) in [
            (RunSignal::Term, 143i32, 0usize),
            (RunSignal::Hup, 129i32, 1usize),
        ] {
            let order = OrderLog::default();
            let facade = Arc::new(MockFacade::new());
            let host = Arc::new(MockHost::new(facade, order.clone()));
            let io = Arc::new(CaptureStdout::new(order.clone()));
            let server = RpcServer::new(
                Arc::clone(&host) as Arc<dyn RpcSessionHost>,
                Arc::clone(&io) as Arc<dyn RawStdout>,
            );

            let code = server.shutdown_for_signal(Some(signal)).await;
            order.push("returned");

            assert_eq!(code, expected_code);
            assert_eq!(code, signal.exit_code());
            assert_eq!(host.dispose_calls(), 1, "dispose runs exactly once");
            assert_eq!(io.flush_calls(), expected_flushes);
            assert!(io.writes().is_empty());
            let mut expected = vec!["dispose"];
            if expected_flushes == 1 {
                expected.push("flush");
            }
            expected.push("returned");
            assert_eq!(order.events(), expected);
        }
    });
}

/// 重入关停模拟 TS 的 `process.exit(exitCode)`：第二个信号保持自己的退出码，
/// 不重复 dispose，也不 flush（第一个 SIGTERM 已跳过 flush）。
#[test]
fn reentrant_signal_shutdown_keeps_its_own_exit_code_without_second_dispose() {
    run(async {
        let order = OrderLog::default();
        let facade = Arc::new(MockFacade::new());
        let host = Arc::new(MockHost::new(facade, order.clone()));
        let io = Arc::new(CaptureStdout::new(order.clone()));
        let server = RpcServer::new(
            Arc::clone(&host) as Arc<dyn RpcSessionHost>,
            Arc::clone(&io) as Arc<dyn RawStdout>,
        );

        assert_eq!(server.shutdown_for_signal(Some(RunSignal::Term)).await, 143);
        assert_eq!(server.shutdown_for_signal(Some(RunSignal::Hup)).await, 129);
        assert_eq!(host.dispose_calls(), 1);
        assert_eq!(io.flush_calls(), 0);
        assert_eq!(order.events(), vec!["dispose"]);
    });
}

// ============================================================================
// print：同一退出码矩阵
// ============================================================================

/// print 的纯映射与 `run_print_mode_signal_for_test`：退出码与 RPC 相同（143/129/130），
/// 但 flush 规则不同——TS `print-mode.ts` 的 handler 只做 kill -> dispose ->
/// `process.exit(129|143)`，信号路径都**不** flush（spec §2.3.2、§4.7）。
#[test]
fn print_signal_seams_match_the_ts_exit_code_matrix() {
    run(async {
        for (signal, expected_code, expected_flushes) in [
            (PrintSignal::Term, 143i32, 0usize),
            (PrintSignal::Hup, 129i32, 0usize),
            (PrintSignal::Int, 130i32, 0usize),
        ] {
            let order = OrderLog::default();
            let host = Arc::new(MockPrintHost::new(order.clone()));
            let io = Arc::new(CaptureStdout::new(order.clone()));

            let code = run_print_mode_signal_for_test(
                Arc::clone(&host) as Arc<dyn PrintRuntimeHost>,
                PrintModeOptions::default(),
                Arc::clone(&io) as Arc<dyn RawStdout>,
                signal,
            )
            .await;
            order.push("returned");

            assert_eq!(code, print_signal_exit_code(signal));
            assert_eq!(code, expected_code);
            assert!(
                print_signal_skips_flush(signal),
                "TS print-mode.ts never flushes on a signal"
            );
            assert_eq!(host.dispose_calls(), 1, "dispose runs exactly once");
            assert_eq!(io.flush_calls(), expected_flushes);
            assert!(io.writes().is_empty(), "signal path writes no stdout bytes");
            // 回归（review finding，major）：SIGHUP 不得 flush——TS 的 handler 只做
            // kill -> dispose -> process.exit(129)，等待中的 raw stdout 写入直接丢弃。
            // 修复前 HUP 会多一条 "flush"（且 flushRawStdout 的错误可能把 129 变成 1）。
            assert_eq!(
                order.events(),
                vec![
                    "request_abort",
                    "abort_bash",
                    "wait_for_idle",
                    "dispose",
                    "returned"
                ]
            );
        }
    });
}

// ============================================================================
// 真实 OS 信号（子进程）
// ============================================================================

/// 需要编译好的 `kiana` 二进制的 5 条用例保留 `#[ignore]`，由 `.github/workflows/gate-check.yml`
/// 的 `sdk-real-binary` 任务设置 `KIANA_BIN=/path/to/kiana` 运行。断言 TS 的
/// `process.exit(143/129)` 语义（信号 -> 主动退出码，而不是被信号杀死）。
/// 两条 JSON 中途信号用例不依赖 `KIANA_BIN`，默认运行。
#[cfg(unix)]
mod real_os_signals {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::AtomicBool;
    use std::sync::{Condvar, mpsc};
    use std::time::{Duration, Instant};

    use kiana_server::{
        PrintErrorSink, PrintOutputMode, run_print_mode_with_host_and_signal_handlers,
    };
    use kiana_session::AgentSessionEvent;
    use kiana_session::agent_session::{AgentSessionError, PromptOptions};

    use super::*;

    const READY_TIMEOUT: Duration = Duration::from_secs(10);
    const FIXTURE_MODEL: &str = "fixture-model";

    fn kiana_binary() -> std::path::PathBuf {
        std::env::var_os("KIANA_BIN")
            .map(std::path::PathBuf::from)
            .expect(
                "set KIANA_BIN to the compiled `kiana` binary (gate-check.yml sdk-real-binary \
                 sets it) to run this ignored signal test",
            )
    }

    /// 本机假模型服务：记录收到的请求，并可在收到请求后挂起不回应，证明 CLI 已进入模型调用。
    struct MockProvider {
        port: u16,
        served: Arc<AtomicUsize>,
        hold: Arc<(Mutex<bool>, Condvar)>,
        stop: Arc<AtomicBool>,
        accept: Option<std::thread::JoinHandle<()>>,
    }

    impl MockProvider {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock provider");
            listener
                .set_nonblocking(true)
                .expect("nonblocking mock provider");
            let port = listener.local_addr().expect("mock provider address").port();
            let served = Arc::new(AtomicUsize::new(0));
            let hold = Arc::new((Mutex::new(false), Condvar::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let accept = {
                let served = Arc::clone(&served);
                let hold = Arc::clone(&hold);
                let stop = Arc::clone(&stop);
                std::thread::spawn(move || {
                    let mut handlers = Vec::new();
                    while !stop.load(Ordering::SeqCst) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                let served = Arc::clone(&served);
                                let hold = Arc::clone(&hold);
                                handlers.push(std::thread::spawn(move || {
                                    handle_mock_connection(stream, &served, &hold);
                                }));
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            Err(_) => break,
                        }
                    }
                    for handler in handlers {
                        let _ = handler.join();
                    }
                })
            };
            Self {
                port,
                served,
                hold,
                stop,
                accept: Some(accept),
            }
        }

        fn base_url(&self) -> String {
            format!("http://127.0.0.1:{}/v1", self.port)
        }

        fn request_count(&self) -> usize {
            self.served.load(Ordering::SeqCst)
        }

        fn hold(&self) {
            let (held, ready) = &*self.hold;
            *held.lock().unwrap_or_else(|p| p.into_inner()) = true;
            ready.notify_all();
        }

        fn release(&self) {
            let (held, ready) = &*self.hold;
            *held.lock().unwrap_or_else(|p| p.into_inner()) = false;
            ready.notify_all();
        }
    }

    impl Drop for MockProvider {
        fn drop(&mut self) {
            self.release();
            self.stop.store(true, Ordering::SeqCst);
            if let Some(accept) = self.accept.take() {
                let _ = accept.join();
            }
        }
    }

    fn handle_mock_connection(
        mut stream: TcpStream,
        served: &AtomicUsize,
        hold: &(Mutex<bool>, Condvar),
    ) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            match stream.read(&mut chunk) {
                Ok(0) => return,
                Ok(read) => {
                    buffer.extend_from_slice(&chunk[..read]);
                    if let Some(position) = find_header_end(&buffer) {
                        break position;
                    }
                }
                Err(_) => return,
            }
        };
        let header_text = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let content_length = header_text
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let body_start = header_end + 4;
        while buffer.len() < body_start + content_length {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                Err(_) => break,
            }
        }
        served.fetch_add(1, Ordering::SeqCst);
        {
            let (held, ready) = hold;
            let held = held.lock().unwrap_or_else(|p| p.into_inner());
            let _ = ready.wait_timeout_while(held, Duration::from_secs(30), |held| *held);
        }
        let payload = "data: {\"id\":\"signal\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"fixture-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":1,\"total_tokens\":11}}\n\ndata: [DONE]\n\n";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            payload.len(),
            payload
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    }

    fn find_header_end(buffer: &[u8]) -> Option<usize> {
        buffer.windows(4).position(|window| window == b"\r\n\r\n")
    }

    struct SignalWorkspace {
        root: tempfile::TempDir,
        project: std::path::PathBuf,
    }

    impl SignalWorkspace {
        fn new(provider: &MockProvider) -> Self {
            let root = tempfile::tempdir().expect("create temp workspace");
            let project = root.path().join("project");
            std::fs::create_dir_all(&project).expect("create project dir");
            let models = serde_json::json!({
                "providers": {
                    "fixture": {
                        "api": "openai-completions",
                        "baseUrl": provider.base_url(),
                        "apiKey": "fixture-key",
                        "models": [{
                            "id": FIXTURE_MODEL,
                            "name": "Fixture Model",
                            "contextWindow": 32000,
                            "maxTokens": 1024,
                            "input": ["text"],
                            "reasoning": true,
                            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0}
                        }]
                    }
                }
            });
            std::fs::write(
                root.path().join("models.json"),
                kiana_json::stringify(&models),
            )
            .expect("write models.json");
            Self { root, project }
        }

        fn spawn(&self, args: &[&str]) -> Child {
            let mut command = Command::new(kiana_binary());
            command
                .args(args)
                .args([
                    "--provider",
                    "fixture",
                    "--model",
                    FIXTURE_MODEL,
                    "--offline",
                    "--no-mcp",
                    "--no-extensions",
                ])
                .current_dir(&self.project)
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", self.root.path())
                .env("KIANA_CODING_AGENT_DIR", self.root.path())
                .env("KIANA_OFFLINE", "1")
                .env("KIANA_SKIP_VERSION_CHECK", "1")
                .env("FORCE_COLOR", "0")
                .env("TERM", "dumb")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            command.spawn().expect("spawn the kiana binary")
        }
    }

    fn send(child: &Child, signal: libc::c_int) {
        // SAFETY: `kill(pid, signal)` 只向刚 spawn 的子进程发送标准信号。
        let result = unsafe { libc::kill(child.id() as libc::c_int, signal) };
        assert_eq!(result, 0, "kill({signal}) must succeed");
    }

    fn read_stderr(child: &mut Child) -> String {
        let mut stderr = String::new();
        if let Some(mut pipe) = child.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        stderr
    }

    /// 等 RPC 服务端应答 `get_state`：应答说明它已进入读循环（信号处理器在此之前装好）。
    fn wait_for_rpc_ready(child: &mut Child) {
        {
            let stdin = child.stdin.as_mut().expect("kiana stdin");
            stdin
                .write_all(b"{\"type\":\"get_state\",\"id\":\"ready\"}\n")
                .expect("write get_state probe");
            stdin.flush().expect("flush get_state probe");
        }
        let stdout = child.stdout.take().expect("kiana stdout");
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        let answered = serde_json::from_str::<serde_json::Value>(&line)
                            .ok()
                            .is_some_and(|value| {
                                value["id"] == "ready" && value["success"] == true
                            });
                        if answered {
                            let _ = ready_tx.send(Ok(()));
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error.to_string()));
                        break;
                    }
                }
            }
        });
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            match ready_rx.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(())) => return,
                Ok(Err(error)) => {
                    panic!("failed reading kiana stdout while waiting for get_state: {error}")
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(status) = child.try_wait().expect("try_wait kiana") {
                        panic!(
                            "kiana exited before answering get_state ({status:?}); stderr:\n{}",
                            read_stderr(child)
                        );
                    }
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        panic!(
                            "timed out waiting for get_state response; stderr:\n{}",
                            read_stderr(child)
                        );
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!(
                        "kiana stdout closed before answering get_state; stderr:\n{}",
                        read_stderr(child)
                    );
                }
            }
        }
    }

    fn wait_for_rpc_signal_exit(
        workspace: &SignalWorkspace,
        args: &[&str],
        signal: libc::c_int,
        expected: i32,
    ) {
        let mut child = workspace.spawn(args);
        wait_for_rpc_ready(&mut child);
        // `Child::wait()` closes `child.stdin` when it is still owned by the child. Keep the
        // pipe alive through wait so EOF cannot win the race against the OS signal and report 0.
        let _stdin = child.stdin.take();
        send(&child, signal);
        // `Child::wait` 会先 drop stdin：不接管写端的话，EOF 触发的 `shutdown(0)` 会抢在
        // 信号关停（正在 dispose）前面按 TS 重入语义 `process.exit(0)`（spec §2.6.9）。
        let _stdin = child.stdin.take();
        let status = child.wait().expect("wait for the kiana process");
        assert_eq!(
            status.code(),
            Some(expected),
            "kiana must exit with the TS signal exit code, not die from the signal"
        );
    }

    /// 等 print 模式把首个模型请求发到假服务；服务端挂起不应答，此时信号处理器已装好。
    fn wait_for_print_request(child: &mut Child, provider: &MockProvider, target: usize) {
        let deadline = Instant::now() + READY_TIMEOUT;
        while provider.request_count() < target {
            if let Some(status) = child.try_wait().expect("try_wait kiana") {
                panic!(
                    "kiana exited before reaching the model request ({status:?}); stderr:\n{}",
                    read_stderr(child)
                );
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                panic!(
                    "timed out waiting for the first model request; stderr:\n{}",
                    read_stderr(child)
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_print_signal_exit(
        workspace: &SignalWorkspace,
        provider: &MockProvider,
        args: &[&str],
        signal: libc::c_int,
        expected: i32,
    ) {
        provider.hold();
        let target = provider.request_count() + 1;
        let mut child = workspace.spawn(args);
        wait_for_print_request(&mut child, provider, target);
        send(&child, signal);
        let status = child.wait().expect("wait for the kiana process");
        provider.release();
        assert_eq!(
            status.code(),
            Some(expected),
            "kiana must exit with the TS signal exit code, not die from the signal"
        );
    }

    #[test]
    #[ignore = "runs in gate-check.yml sdk-real-binary with KIANA_BIN set to the compiled kiana CLI"]
    fn rpc_sigterm_exits_with_143() {
        let provider = MockProvider::start();
        let workspace = SignalWorkspace::new(&provider);
        wait_for_rpc_signal_exit(&workspace, &["--mode", "rpc"], libc::SIGTERM, 143);
    }

    #[test]
    #[ignore = "runs in gate-check.yml sdk-real-binary with KIANA_BIN set to the compiled kiana CLI"]
    fn rpc_sighup_exits_with_129() {
        let provider = MockProvider::start();
        let workspace = SignalWorkspace::new(&provider);
        wait_for_rpc_signal_exit(&workspace, &["--mode", "rpc"], libc::SIGHUP, 129);
    }

    #[test]
    #[ignore = "runs in gate-check.yml sdk-real-binary with KIANA_BIN set to the compiled kiana CLI"]
    fn print_sigterm_exits_with_143() {
        let provider = MockProvider::start();
        let workspace = SignalWorkspace::new(&provider);
        wait_for_print_signal_exit(
            &workspace,
            &provider,
            &["--print", "hi"],
            libc::SIGTERM,
            143,
        );
    }

    #[test]
    #[ignore = "runs in gate-check.yml sdk-real-binary with KIANA_BIN set to the compiled kiana CLI"]
    fn print_sighup_and_sigint_exit_codes() {
        let provider = MockProvider::start();
        let workspace = SignalWorkspace::new(&provider);
        wait_for_print_signal_exit(&workspace, &provider, &["--print", "hi"], libc::SIGHUP, 129);
        wait_for_print_signal_exit(&workspace, &provider, &["--print", "hi"], libc::SIGINT, 130);
    }

    #[test]
    #[ignore = "runs in gate-check.yml sdk-real-binary with KIANA_BIN set to the compiled kiana CLI"]
    fn print_json_signal_exit_codes() {
        let provider = MockProvider::start();
        let workspace = SignalWorkspace::new(&provider);
        let args = ["--print", "hi", "--output-format", "json"];
        wait_for_print_signal_exit(&workspace, &provider, &args, libc::SIGTERM, 143);
        wait_for_print_signal_exit(&workspace, &provider, &args, libc::SIGHUP, 129);
        wait_for_print_signal_exit(&workspace, &provider, &args, libc::SIGINT, 130);
    }
    const SIGNAL_CHILD: &str = "KIANA_WP13_SIGNAL_CHILD";

    #[derive(Default)]
    struct SignalSession(Mutex<Option<AgentSessionEventListener>>);

    #[async_trait(?Send)]
    impl PrintSession for SignalSession {
        fn messages(&self) -> Vec<kiana_agent_core::AgentMessage> {
            Vec::new()
        }

        fn agent_session(&self) -> AgentSession {
            unreachable!()
        }

        fn header_json(&self) -> serde_json::Value {
            serde_json::Value::Null
        }

        fn subscribe(&self, listener: AgentSessionEventListener) -> AgentSessionUnsubscribe {
            *lock(&self.0) = Some(listener);
            Box::new(|| {})
        }

        async fn bind_extensions(&self, _bindings: ExtensionBindings) {}

        fn request_abort(&self) {}

        fn abort_bash(&self) {}

        async fn wait_for_idle(&self) {}

        async fn prompt(
            &self,
            _text: String,
            _options: PromptOptions,
        ) -> Result<(), AgentSessionError> {
            if let Some(listener) = &*lock(&self.0) {
                listener(&AgentSessionEvent::AgentStart);
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
            panic!("signal did not arrive during the prompt");
        }
    }

    struct ChildOutput;

    impl RawStdout for ChildOutput {
        fn write_raw(&self, text: &str) {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(text.as_bytes()).unwrap();
            stdout.flush().unwrap();
        }

        fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn flush(&self) -> BoxFuture<'_, ()> {
            panic!("signal shutdown must not flush");
        }

        fn take_over(&self) {}
    }

    impl PrintErrorSink for ChildOutput {
        fn write_line(&self, text: &str) {
            eprintln!("{text}");
        }
    }

    #[test]
    fn headless_json_signal_child() {
        if std::env::var_os(SIGNAL_CHILD).is_none() {
            return;
        }
        let host = MockPrintHost {
            session: Some(Arc::new(SignalSession::default())),
            ..MockPrintHost::new(OrderLog::default())
        };
        let exit = run(run_print_mode_with_host_and_signal_handlers(
            Arc::new(host),
            PrintModeOptions {
                mode: PrintOutputMode::Json,
                initial_message: Some("active prompt".into()),
                ..Default::default()
            },
            Arc::new(ChildOutput),
            Arc::new(ChildOutput),
        ));
        panic!("signal child returned normally with {exit}");
    }

    fn assert_headless_signal(signal: libc::c_int, code: i32) {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                test_name!("headless_json_signal_child"),
                "--nocapture",
            ])
            .env(SIGNAL_CHILD, "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(
                reader.read_line(&mut line).unwrap(),
                0,
                "child exited before prompt"
            );
            if line == "{\"type\":\"agent_start\"}\n" {
                break;
            }
        }
        send(&child, signal);
        let mut tail = String::new();
        reader.read_to_string(&mut tail).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(code));
        assert!(!tail.contains("\"type\":\"result\""), "{tail}");
    }

    #[test]
    fn headless_json_sigterm_and_sigint_exit_without_result() {
        assert_headless_signal(libc::SIGTERM, 143);
        assert_headless_signal(libc::SIGINT, 130);
    }

    #[test]
    fn headless_json_sighup_exits_without_result() {
        assert_headless_signal(libc::SIGHUP, 129);
    }
}
