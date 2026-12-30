//! 连接生命周期、帧调度、取消、心跳和断线清理。

use crate::errors::Failure;
use crate::exec::{self, Control};
use crate::frame::{self, CANCEL, ERROR, Frame, PING, REQUEST, RESULT};
use crate::output::{Output, StreamKind};
use crate::{FileHandle, Job, Server, sys};

mod control_frames;
use serde_json::json;
use std::collections::HashMap;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// 心跳线程发送 `PING` 的间隔（5 秒）。客户端也按同样的节奏发 ping；daemon 不解析收到的
/// `PING` 帧，但读到的字节会刷新 `Seen` 记录的活跃时间。
pub(super) const PING_INTERVAL: Duration = Duration::from_secs(5);
/// 静默上限（毫秒）：超过这段时间没有从 stdin 收到任何字节，就认为客户端已失联，
/// 杀掉所有命令进程组并退出（见 `serve` 中的心跳线程）。
pub(super) const SILENCE_LIMIT_MS: u64 = 30_000;
/// Threads for file operations; commands run on their own threads.
/// 固定 16 个 worker 处理文件操作；`exec`/`pty`/`watch` 不经过这个池，而是各开专用线程
/// （调度规则见 `serve_frames` 与 docs/wiki/reference/control-protocol-v3.md 的 Scheduling 一节）。
pub(super) const WORKERS: usize = 16;
/// Replies with larger payloads queue behind command output instead of going first.
/// 阈值只看 payload 字节数（不含 JSON）。`exec`/`pty` 的终局帧不受大小影响，总是走 bulk
/// 队列，以保证排在它们自己的输出事件之后（见 `respond`）。
pub(super) const CONTROL_PAYLOAD: usize = 64 * 1024;

pub(super) const MAX_ACTIVE_REQUESTS: usize = 64;
const OUTPUT_DRAIN_GRACE: Duration = Duration::from_secs(2);

pub(super) struct RequestSlot {
    server: Arc<Server>,
    id: u32,
    pub(super) control: Arc<Control>,
}

impl Drop for RequestSlot {
    fn drop(&mut self) {
        self.server
            .controls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}

impl Server {
    pub(super) fn new(
        output: Output,
        resume_session: Option<String>,
        silence_ms: u64,
        keepalive_grace_ms: Option<u64>,
    ) -> Arc<Self> {
        Arc::new(Self {
            output: Arc::new(output),
            tmpdir: sys::tmpdir(),
            handles: Mutex::new(HashMap::new()),
            next_handle: AtomicU64::new(1),
            controls: Mutex::new(HashMap::new()),
            groups: Default::default(),
            terminals: Default::default(),
            #[cfg(unix)]
            bash_sessions: Default::default(),
            started: Instant::now(),
            resume_session,
            silence_ms,
            keepalive_grace_ms,
        })
    }

    pub(super) fn control(&self, id: u32) -> Option<Arc<Control>> {
        self.controls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&id)
            .cloned()
    }

    pub(super) fn register_request(self: &Arc<Self>, id: u32) -> Result<RequestSlot, Failure> {
        let mut controls = self
            .controls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if controls.contains_key(&id) {
            return Err(Failure::new(
                "EBUSY",
                format!(
                    "Duplicate active request id {id}. Use a new id or wait for the original request to finish."
                ),
            ));
        }
        if controls.len() >= MAX_ACTIVE_REQUESTS {
            return Err(Failure::new(
                "EBUSY",
                format!(
                    "Too many concurrent requests (active limit: {MAX_ACTIVE_REQUESTS}). Wait for an active request to finish before retrying."
                ),
            ));
        }
        let control = Arc::new(Control::default());
        controls.insert(id, control.clone());
        Ok(RequestSlot {
            server: self.clone(),
            id,
            control,
        })
    }
}

/// 进程内的单调毫秒计数，仅用于测量心跳静默时间。
pub(super) fn now_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub(super) fn begin_shutdown(server: &Server, on_start: impl FnOnce(usize)) {
    server.output.close();
    for control in server
        .controls
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .values()
    {
        control.cancel(false);
    }
    server
        .groups
        .shutdown(exec::DEFAULT_TERMINATION_GRACE, on_start);
}

pub(super) fn wait_for_shutdown(server: &Server, writer_finished: impl Fn() -> bool) {
    let started = Instant::now();
    while started.elapsed() < OUTPUT_DRAIN_GRACE
        && (!server.groups.is_empty() || !writer_finished())
    {
        thread::sleep(Duration::from_millis(10));
    }
}

/// A signal, a broken output pipe, or a silent client can leave the input thread blocked in read.
#[expect(
    clippy::disallowed_methods,
    reason = "signal/断线/静默客户端后输入线程可能阻塞在 read，必须直接终止进程而不是等待"
)]
fn shutdown_process(server: &Server, code: i32, on_start: impl FnOnce(usize)) -> ! {
    begin_shutdown(server, on_start);
    wait_for_shutdown(server, || server.output.is_idle());
    std::process::exit(code);
}

fn report_shutdown(details: serde_json::Value) {
    let _ = writeln!(io::stderr().lock(), "{details}");
}

#[cfg(unix)]
pub(super) fn shutdown_on_signal(server: &Server, result: io::Result<&'static str>) -> ! {
    shutdown_process(server, i32::from(result.is_err()), |groups| {
        report_shutdown(match result {
            Ok(signal) => json!({
                "event": "shutdown", "reason": "signal", "signal": signal,
                "active_process_groups": groups,
            }),
            Err(error) => json!({
                "event": "shutdown", "reason": "signal_wait_failed", "error": error.to_string(),
                "active_process_groups": groups,
            }),
        });
    });
}

fn heartbeat(server: &Server, last_seen: &AtomicU64) {
    let mut last_ping = Instant::now();
    loop {
        thread::sleep(PING_INTERVAL.min(Duration::from_millis(server.silence_ms)));
        let elapsed_ms = now_ms().saturating_sub(last_seen.load(Ordering::Relaxed));
        if elapsed_ms >= server.silence_ms {
            shutdown_process(server, 0, |groups| {
                report_shutdown(json!({
                    "event": "shutdown", "reason": "heartbeat_timeout", "elapsed_ms": elapsed_ms,
                    "limit_ms": server.silence_ms, "active_process_groups": groups,
                }));
            });
        }
        if last_ping.elapsed() >= PING_INTERVAL {
            server.output.control(Frame::new(PING, 0, json!({})));
            last_ping = Instant::now();
        }
    }
}

/// Stdin that records when bytes last arrived, so a large frame arriving slowly counts as a live client.
///
/// 心跳线程无法直接知道读线程何时收到客户端数据，因此每次 `read` 返回正数字节数时更新
/// 共享的 `last_seen`（进程内单调毫秒计数）。一个大帧分多次到达时每一段都会刷新，所以“慢但持续”
/// 的传输不会被误判为失联。
pub(super) struct Seen<R> {
    /// 被包装的输入源，实际是 `io::stdin().lock()`。
    pub(super) inner: R,
    /// 最近一次读到字节时的单调毫秒计数，与心跳线程共享。
    pub(super) last_seen: Arc<AtomicU64>,
}

impl<R: Read> Read for Seen<R> {
    /// 转发一次读，并在读到字节时刷新活跃时间；EOF（0 字节）和错误不刷新。
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        if read > 0 {
            self.last_seen.store(now_ms(), Ordering::Relaxed);
        }
        Ok(read)
    }
}

/// 启动固定 `WORKERS` 个文件操作 worker，返回任务发送端。
///
/// 所有 worker 通过 `Mutex<Receiver<Job>>` 竞争取任务：同一时刻只有一个 worker 持锁阻塞在
/// `recv`，取到任务后释放锁再执行，因此最多可以有 `WORKERS` 个任务同时运行。
/// 发送端被丢弃后（`serve_frames` 结束），`recv` 返回 `Err`，空闲 worker 退出；已入队的
/// 任务仍会先被处理，但 `serve` 不 join worker，进程结束时它们可能还在运行。
fn start_workers() -> Sender<Job> {
    let (jobs, queue) = mpsc::channel::<Job>();
    let queue = Arc::new(Mutex::new(queue));
    for _ in 0..WORKERS {
        let queue: Arc<Mutex<Receiver<Job>>> = queue.clone();
        thread::spawn(move || {
            loop {
                let job = queue
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .recv();
                match job {
                    Ok(job) => job(),
                    Err(_) => return,
                }
            }
        });
    }
    jobs
}

/// 执行一个已登记的请求、注销它的取消状态，并发送终局帧（RESULT 或 ERROR）。
///
/// 排队规则：
/// - `exec`/`pty` 的终局帧必须排在它们已经产生的 bulk 输出事件之后，所以走 `Output::bulk`；
///   错误帧也一样，保证客户端先看到输出再看到结束。
/// - `watch` 的事件本身走 control 队列，终局帧是空对象或错误，留在 control 队列即可保持先后。
/// - 其他请求的回复通常走 control 队列；payload 大于 `CONTROL_PAYLOAD`（64 KiB）时改走
///   bulk，避免一个大文件读取结果把 ping 和小回复堵在它后面。
///
/// 控制块一直可查，直到终局帧占据队列容量且即将对写线程可见。
fn respond(slot: RequestSlot, request: Frame, attachment: u64) {
    let id = slot.id;
    let is_exec = matches!(
        request.json["op"].as_str(),
        Some("exec" | "pty" | "sessionExec")
    );
    let reply = guarded_reply(id, || {
        slot.server
            .dispatch(id, &request.json, request.payload, &slot.control)
    });
    let output = slot.server.output.clone();
    let bulk = is_exec || reply.payload.len() > CONTROL_PAYLOAD;
    output.reply(reply, bulk, attachment, move || drop(slot));
}

pub(super) fn guarded_reply(
    id: u32,
    dispatch: impl FnOnce() -> Result<(serde_json::Value, Vec<u8>), Failure>,
) -> Frame {
    match catch_unwind(AssertUnwindSafe(dispatch)) {
        Ok(Ok((json, payload))) => Frame::with_payload(RESULT, id, json, payload),
        Ok(Err(failure)) => Frame::new(ERROR, id, failure.to_json()),
        Err(_) => Frame::new(
            ERROR,
            id,
            Failure::new("unknown", "request handler panicked").to_json(),
        ),
    }
}

/// Queue `job` behind the handle's earlier chunk writes; one pool job drains the queue.
///
/// 保证同一文件句柄上的 `writeChunk` 按请求到达读线程的顺序执行，且同一时刻只有一个写；
/// 不同文件句柄互不影响。若队列原本空闲，这里才向 worker 池投递一个 drain 任务；drain
/// 任务会把队列取空，最后在锁内把 `running` 置回 `false` 再退出，因此不会丢唤醒，也不会
/// 每个 chunk 都占用一个池任务。
///
/// 只覆盖 `writeChunk`：`pread`、`fstat`、`close` 等不经过这个队列，可以与写并发发生。
fn run_in_order(jobs: &Sender<Job>, handle: Arc<FileHandle>, job: Job) {
    let mut serial = handle
        .serial
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    serial.jobs.push_back(job);
    if serial.running {
        return;
    }
    serial.running = true;
    // 先释放队列锁再投递：通道是无界的（mpsc::channel），send 不会阻塞；先释放可以避免
    // worker 拿到 drain 任务后先等这把锁。
    drop(serial);
    let _ = jobs.send(Box::new(move || {
        loop {
            // 取任务与“队列空则复位 running”必须在同一把锁内完成，否则新任务可能看到
            // running=true 而无人再取，造成永久挂起。
            let next = {
                let mut serial = handle
                    .serial
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let next = serial.jobs.pop_front();
                if next.is_none() {
                    serial.running = false;
                }
                next
            };
            match next {
                Some(job) => job(),
                None => return,
            }
        }
    }));
}

/// 读帧主循环：唯一读线程按到达顺序分发请求，直到 stdin 干净结束（返回 `Ok`）或帧错误
/// （返回 `Err`）。
///
/// 调度规则（对应 docs/wiki/reference/control-protocol-v3.md 的 Scheduling 一节）：
/// - `ptyWrite`/`ptyResize`/`ptyForeground` 在读线程内同步处理：必须按到达顺序生效，
///   丢进多线程池可能让两次写互换；它们不登记 `Control`，因此不可取消。
/// - `exec`/`watch`/`pty` 各开一个 16 MiB 栈的专用线程：任务可能长期运行，而 `watch`
///   会递归扫描目录树；它们不能占用文件操作 worker。
/// - 其余操作交给 `WORKERS` 个 worker；`writeChunk` 额外按句柄串行（`run_in_order`）。
///
/// 对上面未单独处理的 REQUEST，取消状态在调度前登记，保证紧跟 REQUEST 的 CANCEL 不会丢；
/// 专用线程创建失败时会注销登记并向客户端回 `spawn_error`。`read_frame` 在长度前缀未读满时
/// 返回 `None`，因此客户端只写了 1–3 字节长度头就关闭连接，也会被当作干净结束。
pub(super) fn serve_frames(
    server: &Arc<Server>,
    input: &mut impl Read,
    attachment: u64,
) -> io::Result<()> {
    // 文件操作 worker 池的生命周期与本次连接相同；返回时 jobs 被丢弃，空闲 worker 退出。
    let jobs = start_workers();
    while let Some(request) = frame::read_frame(input)? {
        let op = request.json["op"].as_str().unwrap_or_default();
        match request.kind {
            REQUEST
                if matches!(
                    op,
                    "ptyWrite"
                        | "ptyResize"
                        | "ptyForeground"
                        | "execWrite"
                        | "signal"
                        | "resume"
                        | "sessionWrite"
                        | "sessionInterrupt"
                ) =>
            {
                control_frames::request(server, request);
            }
            REQUEST => {
                let id = request.id;
                // Registered before the request runs, so a cancel right behind it is not lost.
                // 每个连接限制活动请求数量，重复 id 的请求不能覆盖已有的取消状态。
                let slot = match server.register_request(id) {
                    Ok(slot) => slot,
                    Err(failure) => {
                        server
                            .output
                            .control(Frame::new(ERROR, id, failure.to_json()));
                        continue;
                    }
                };
                if matches!(op, "exec" | "pty") {
                    slot.control.enable_signals();
                }
                if op == "exec" && crate::dispatch::flag(&request.json, "pipeStdin") {
                    slot.control.enable_stdin();
                }
                let kind = match op {
                    "exec" | "sessionExec" => Some(StreamKind::Exec),
                    "pty" => Some(StreamKind::Pty),
                    "watch" => Some(StreamKind::Watch),
                    _ => None,
                };
                if let Some(kind) = kind {
                    server.output.register(id, kind, attachment);
                }
                // Commands and watchers last; they get their own threads (watchers recurse through trees).
                // 三者统一使用 16 MiB 栈；现有说明指出 watch 会递归遍历目录树。spawn 失败时
                // 操作尚未开始，注销控制块并回一个 ERROR，避免客户端永远等这个 id。
                if matches!(
                    op,
                    "exec" | "watch" | "pty" | "sessionOpen" | "sessionExec" | "sessionClose"
                ) {
                    let spawned = thread::Builder::new()
                        .stack_size(16 * 1024 * 1024)
                        .spawn(move || respond(slot, request, attachment));
                    if let Err(error) = spawned {
                        let failure = Failure::new(
                            "spawn_error",
                            format!(
                                "Cannot start a worker for request {id}: {error}. Check process and memory limits on the remote host before retrying."
                            ),
                        );
                        server.output.reply(
                            Frame::new(ERROR, id, failure.to_json()),
                            true,
                            attachment,
                            || {},
                        );
                    }
                } else {
                    // 提前解析 writeChunk 的句柄：有效时把任务放进该句柄的串行队列；句柄无效
                    // 或解析失败时为 None，直接进并发池，由 dispatch 返回对应的 EBADF/EINVAL。
                    let serial = match request.json["op"].as_str() {
                        Some("writeChunk") => server.file(&request.json).ok(),
                        _ => None,
                    };
                    let job: Job = Box::new(move || respond(slot, request, attachment));
                    match serial {
                        Some(handle) => run_in_order(&jobs, handle, job),
                        None => {
                            let _ = jobs.send(job);
                        }
                    }
                }
            }
            CANCEL => control_frames::cancel(server, request),
            // RESULT/ERROR/EVENT/PING 以及对端发来的未知类型都不需要处理；PING 的字节
            // 已经在读帧时刷新了 Seen 的活跃时间。
            _ => {}
        }
    }
    Ok(())
}

/// 运行一个连接的服务循环，函数返回即连接结束。
///
/// 启动顺序：
/// 1. 向 stdout 打印握手行 `KIANA-ENV <token>` 并 flush；这是客户端同步点，之后 stdout 专用于帧。
/// 2. 建 `Output` 与唯一写线程（1 MiB `BufWriter`）；所有帧只经它写 stdout。
/// 3. 启动心跳线程（每 5 秒 ping，静默超时则清理并退出）。
/// 4. 用 1 MiB `BufReader` 包住 stdin，并用 `Seen` 记录活跃时间。
/// 5. 输入结束后关闭子进程登记，回收子进程和已入队的帧，最后按输入结果决定退出码。
pub(super) fn handshake(writer: &mut impl Write, token: &str) -> io::Result<()> {
    writeln!(writer, "KIANA-ENV {token}")?;
    writer.flush()
}

pub(super) fn serve(token: &str, silence_ms: u64) -> io::Result<()> {
    #[cfg(unix)]
    let signals = crate::signals::TerminationSignals::block()?;
    let server = Server::new(Output::default(), None, silence_ms, None);
    #[cfg(unix)]
    {
        let server = server.clone();
        signals.listen(move |result| shutdown_on_signal(&server, result))?;
    }
    {
        // 握手行必须先于任何帧出现在 stdout。锁在块内，flush 后立即释放，随后 stdout 交给
        // Output 写线程独占；SSH 启动脚本在这之前打印的内容由客户端负责丢弃。
        handshake(&mut io::stdout().lock(), token)?;
    }
    let writer = {
        let server = server.clone();
        thread::Builder::new()
            .name("kiana-env-stdout".into())
            .spawn(move || {
                let result = server
                    .output
                    .run(&mut BufWriter::with_capacity(1 << 20, io::stdout().lock()));
                if let Err(error) = result {
                    let _ = writeln!(io::stderr().lock(), "kiana-env: stdout: {error}");
                    shutdown_process(&server, 1, |_| {});
                }
            })?
    };
    let last_seen = Arc::new(AtomicU64::new(now_ms()));
    {
        // 心跳线程：每 5 秒投递一个 id=0 的 PING（让客户端知道 daemon 活着），并检查 stdin
        // 最近一次读到字节的时间。静默超过 30 秒说明客户端已失联（例如手机断网），
        // 杀掉所有命令进程组后直接退出，避免远端留下长时间运行的任务。检查每 5 秒一次，
        // 所以实际退出通常在静默 30 秒后的下一次检查（约 35 秒内，线程调度可能更久）。
        let last_seen = last_seen.clone();
        let server = server.clone();
        thread::spawn(move || heartbeat(&server, &last_seen));
    }
    // stdin 用 1 MiB 缓冲；Seen 在每次读到字节时刷新 last_seen，供心跳线程判断。
    let mut input = BufReader::with_capacity(
        1 << 20,
        Seen {
            inner: io::stdin().lock(),
            last_seen,
        },
    );
    let result = serve_frames(&server, &mut input, 1);
    begin_shutdown(&server, |_| {});
    wait_for_shutdown(&server, || writer.is_finished());
    if writer.is_finished() {
        let _ = writer.join();
    }
    result
}
