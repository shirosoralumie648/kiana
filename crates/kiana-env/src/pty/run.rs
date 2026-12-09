#[cfg(unix)]
use super::unix as platform;
#[cfg(windows)]
use super::windows as platform;
use super::{INPUT_QUEUE, Input, PtyRequest, Terminal, Terminals, default_term};
use crate::errors::{Failure, check_working_directory, diagnostic_value};
use crate::exec::{
    Control, ExitDrain, Groups, Message, OUTPUT_QUEUE, PROCESS_POLL, ProcessChild, ProcessStatus,
    RunningGroup, Termination,
};
use crate::frame::{EVENT, Frame};
use crate::output::Output;
use crate::sys;
use serde_json::{Value, json};
use std::fs::File;
use std::io;
#[cfg(windows)]
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

#[cfg(unix)]
type Stream = Arc<File>;
#[cfg(windows)]
type Stream = File;

struct Streams {
    reader: Stream,
    writer: Stream,
}

#[cfg(unix)]
fn spawn(
    request: &PtyRequest,
    program: &str,
    input: SyncSender<Input>,
) -> io::Result<((Terminal, Streams), ProcessChild)> {
    let (master, child) = platform::spawn(request, program)?;
    let master = Arc::new(master);
    let terminal = Terminal {
        input,
        master: master.clone(),
        pid: child.id(),
    };
    let child = ProcessChild::unix_terminal(child, master.clone());
    let streams = Streams {
        reader: master.clone(),
        writer: master,
    };
    Ok(((terminal, streams), child))
}

#[cfg(windows)]
fn spawn(
    request: &PtyRequest,
    program: &str,
    input: SyncSender<Input>,
) -> io::Result<((Terminal, Streams), ProcessChild)> {
    let spawned = platform::spawn(request, program)?;
    let terminal = Terminal {
        input,
        console: spawned.terminal,
    };
    let streams = Streams {
        reader: spawned.output,
        writer: spawned.input,
    };
    let mut child = spawned.child;
    let child = ProcessChild::windows(child.id(), spawned.job, move || child.wait());
    Ok(((terminal, streams), child))
}

/// On panic as well as normal exit, remove the registered terminal only
/// after its worker-owned pipes have been released.
struct Registration<'a> {
    id: u32,
    terminals: &'a Terminals,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.terminals
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}

struct Workers {
    queue: Option<Receiver<Message>>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Workers {
    fn start(
        streams: Streams,
        sender: SyncSender<Message>,
        queue: Receiver<Message>,
        inputs: Receiver<Input>,
        output: Arc<Output>,
    ) -> Self {
        let mut workers = Self {
            stop: Arc::new(AtomicBool::new(false)),
            queue: Some(queue),
            threads: Vec::new(),
        };
        let stop = workers.stop.clone();
        workers.threads.push(thread::spawn(move || {
            read_output(streams.reader, &stop, |bytes| {
                if sender.send(Message::Data(0, bytes.to_vec())).is_err() {
                    return false;
                }
                output.wait_for_room(&stop);
                true
            });
            let _ = sender.send(Message::Eof(0));
        }));
        let stop = workers.stop.clone();
        workers.threads.push(thread::spawn(move || {
            write_input(streams.writer, inputs, &stop)
        }));
        workers
    }

    fn queue(&self) -> &Receiver<Message> {
        self.queue.as_ref().expect("PTY workers are still running")
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        drop(self.queue.take());
        for worker in self.threads.drain(..) {
            #[cfg(unix)]
            let _ = worker.join();
            #[cfg(windows)]
            sys::join_pipe_thread(worker);
        }
    }
}

fn read_output(pipe: Stream, stop: &AtomicBool, on_data: impl FnMut(&[u8]) -> bool) {
    #[cfg(unix)]
    super::unix::read(&pipe, stop, on_data);
    #[cfg(windows)]
    sys::read_pipe(pipe, stop, on_data);
}

pub(super) fn write_input(pipe: Stream, inputs: Receiver<Input>, stop: &AtomicBool) {
    #[cfg(windows)]
    let mut pipe = pipe;
    while !stop.load(Ordering::SeqCst) {
        match inputs.recv_timeout(PROCESS_POLL) {
            Ok(input) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                #[cfg(unix)]
                let written = super::unix::write_all(&pipe, &input.bytes, stop);
                #[cfg(windows)]
                let written = pipe.write_all(&input.bytes).is_ok();
                if !written {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

pub fn run(
    id: u32,
    mut request: PtyRequest,
    output: &Arc<Output>,
    control: &Control,
    groups: &Groups,
    terminals: &Terminals,
) -> Result<Value, Failure> {
    let (sender, queue) = mpsc::sync_channel(OUTPUT_QUEUE);
    control.attach(sender.clone());
    if control.aborted.load(Ordering::SeqCst) {
        return Err(Failure::new("aborted", "aborted"));
    }
    check_working_directory(&request.cwd)?;
    default_term(
        &mut request.env,
        request.inherit_env,
        std::env::var_os("TERM").as_deref(),
    );
    let default_program;
    let program = match &request.argv {
        Some(argv) => &argv[0],
        None => {
            default_program = platform::default_program(&request.env);
            &default_program
        }
    };

    let (input, inputs) = mpsc::sync_channel(INPUT_QUEUE);
    let ((terminal, streams), group, exited) =
        groups.start((id, "pty"), &sender, program, &request.cwd, || {
            spawn(&request, program, input)
        })?;
    control.bind_group(&group);
    terminals
        .handles
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(id, Arc::new(terminal));
    let registered = Registration { id, terminals };
    let workers = Workers::start(streams, sender, queue, inputs, output.clone());
    output.control(Frame::new(
        EVENT,
        id,
        json!({ "kind": "started", "pid": group.pid }),
    ));
    let result = collect_output(id, &request, output, control, &group, &exited, workers.queue()).map_err(
        |mut failure| {
            if failure.code == "spawn_error" {
                failure.message = format!(
                    "Could not determine the exit state of terminal program {} in {}. {}. Check the remote host's process logs.",
                    diagnostic_value(program), diagnostic_value(&request.cwd), failure.message
                );
            }
            failure
        },
    );
    if result
        .as_ref()
        .is_err_and(|failure| failure.code == "spawn_error")
    {
        group.kill();
    }
    group.finish();
    drop(workers);
    drop(registered);
    result
}

fn collect_output(
    id: u32,
    request: &PtyRequest,
    output: &Output,
    control: &Control,
    group: &RunningGroup,
    exited: &ProcessStatus,
    queue: &Receiver<Message>,
) -> Result<Value, Failure> {
    let mut ended = false;
    let mut status = None;
    let mut drain: Option<ExitDrain> = None;
    let mut aborted = false;
    let mut timed_out = false;
    let deadline = request.timeout.map(|timeout| Instant::now() + timeout);
    let mut termination = Termination::new(request.grace);
    loop {
        let now = Instant::now();
        aborted |= control.aborted.load(Ordering::SeqCst);
        timed_out |= deadline.is_some_and(|deadline| now >= deadline);
        termination.update(group, control, timed_out, now);
        if status.is_none()
            && let Some((at, observation)) = exited.get()
        {
            if observation.is_ok() {
                drain = Some(ExitDrain::new(at));
            }
            status = Some(observation);
        }
        if status.as_ref().is_some_and(Result::is_err) || (status.is_some() && ended) {
            break;
        }
        let wait = [
            drain.as_ref().map(|drain| drain.remaining(now)),
            termination
                .remaining(group, now)
                .filter(|remaining| !remaining.is_zero()),
            deadline
                .filter(|_| !timed_out)
                .map(|deadline| deadline.saturating_duration_since(now)),
        ]
        .into_iter()
        .flatten()
        .fold(PROCESS_POLL, std::cmp::min);
        if wait.is_zero() {
            break;
        }

        match queue.recv_timeout(wait) {
            Ok(Message::Data(_, bytes)) => {
                output.bulk_with_abort(
                    Frame::with_payload(EVENT, id, json!({ "kind": "output" }), bytes),
                    None,
                    || {
                        control.is_cancelled()
                            || deadline.is_some_and(|deadline| Instant::now() >= deadline)
                            || exited.drain_expired()
                    },
                );
                if let Some(drain) = &mut drain {
                    drain.touch();
                }
            }
            Ok(Message::Eof(_)) => ended = true,
            Ok(Message::Wake | Message::Cancel | Message::Kill)
            | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if timed_out {
        return Err(Failure::new(
            "timeout",
            format!(
                "Terminal command timed out after {}ms",
                request.timeout.unwrap_or_default().as_millis()
            ),
        ));
    }
    if aborted {
        return Err(Failure::new("aborted", "aborted"));
    }
    match status {
        Some(Ok(status)) => Ok(json!({ "exitCode": sys::exit_code(status) })),
        Some(Err(error)) => Err(Failure::new("spawn_error", error)),
        None => Err(Failure::new(
            "spawn_error",
            "process did not report its exit",
        )),
    }
}
