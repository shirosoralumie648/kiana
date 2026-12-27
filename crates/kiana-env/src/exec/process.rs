use super::stdin::InputPipe;
use super::{
    Control, ExecRequest, Groups, Message, OUTPUT_QUEUE, ProcessChild, ProcessStatus, RunningGroup,
};
use crate::errors::{Failure, check_working_directory, diagnostic_value};
use crate::output::Output;
use crate::sys;
use std::io::Write;
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

struct Pipes {
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    stderr: ChildStderr,
}

#[expect(
    clippy::disallowed_methods,
    reason = "kiana-env 不依赖 kiana-core；exec 子进程需保留 program 参数与平台扩展语义"
)]
fn prepare_command(
    request: &ExecRequest,
    program: &str,
    args: &[String],
    piped_stdin: bool,
) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(&request.cwd)
        .stdin(if piped_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    sys::configure(&mut command, args, &request.env, request.inherit_env);
    command
}

fn spawn(
    request: &ExecRequest,
    program: &str,
    args: &[String],
    piped_stdin: bool,
) -> std::io::Result<(Pipes, ProcessChild)> {
    let mut command = prepare_command(request, program, args, piped_stdin);
    #[cfg(unix)]
    let mut child = sys::spawn(&mut command)?;
    #[cfg(windows)]
    let (mut child, job) = sys::spawn(&mut command)?;
    let pipes = Pipes {
        stdin: child.stdin.take(),
        stdout: child.stdout.take().expect("piped stdout"),
        stderr: child.stderr.take().expect("piped stderr"),
    };
    #[cfg(unix)]
    let process = ProcessChild::unix(child);
    #[cfg(windows)]
    let process = ProcessChild::windows(child.id(), job, move || child.wait());
    Ok((pipes, process))
}

/// Blocking sends transfer backpressure to both child pipes, even with an output window.
fn spawn_reader(
    stream: usize,
    pipe: impl sys::Pipe + Send + 'static,
    sender: SyncSender<Message>,
    stop: Arc<AtomicBool>,
    output: Option<Arc<Output>>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        sys::read_pipe(pipe, &stop, |bytes| {
            if sender.send(Message::Data(stream, bytes.to_vec())).is_err() {
                return false;
            }
            if let Some(output) = &output {
                output.wait_for_room(&stop);
            }
            true
        });
        let _ = sender.send(Message::Eof(stream));
    })
}

pub(super) struct RunningProcess {
    pub(super) receiver: Receiver<Message>,
    pub(super) exited: ProcessStatus,
    pub(super) deadline: Option<Instant>,
    pub(super) group: RunningGroup,
    workers: PipeWorkers,
}

struct PipeWorkers {
    stop: Arc<AtomicBool>,
    stdin: Option<Arc<InputPipe>>,
    threads: Vec<JoinHandle<()>>,
}

impl Drop for PipeWorkers {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(stdin) = &self.stdin {
            stdin.stop();
        }
        #[cfg(windows)]
        for worker in self.threads.drain(..) {
            sys::join_pipe_thread(worker);
        }
    }
}

impl RunningProcess {
    pub(super) fn finish(self) {
        self.group.finish();
        // Dropping the receiver wakes bounded producers even if the queue is full.
        drop(self.receiver);
        drop(self.workers);
    }
}

fn resolve_command(
    request: &ExecRequest,
) -> Result<(String, Vec<String>, Option<String>), Failure> {
    match (&request.command, &request.argv) {
        (Some(command), _) => {
            let path = request.shell_path.as_deref();
            let shell = if request.login_shell {
                sys::login_shell_config(path)?
            } else {
                sys::shell_config(path)?
            };
            check_working_directory(&request.cwd)?;
            let mut args = shell.args;
            if shell.command_on_stdin {
                if request.pipe_stdin {
                    return Err(Failure::new(
                        "ENOTSUP",
                        "this shell reads its script from stdin; use argv or a different shell for pipeStdin",
                    ));
                }
                Ok((shell.program, args, Some(command.clone())))
            } else {
                args.push(command.clone());
                Ok((shell.program, args, None))
            }
        }
        (None, Some(argv)) => match argv.split_first() {
            Some(_) if request.login_shell => {
                check_working_directory(&request.cwd)?;
                let shell = sys::login_bash_config(request.shell_path.as_deref())?;
                let mut args = shell.args;
                args.push("exec \"$@\"".to_owned());
                args.push("kiana-env".to_owned());
                args.extend(argv.iter().cloned());
                Ok((shell.program, args, None))
            }
            Some((first, rest)) => {
                check_working_directory(&request.cwd)?;
                let program = sys::resolve_program(first, &request.cwd, &request.env)
                    .map_err(|mut failure| {
                        failure.message = format!(
                            "Could not start {} in {}. {}. Check the executable path or PATH on the remote host. For a Windows batch file, use a shell command.",
                            diagnostic_value(first), diagnostic_value(&request.cwd), failure.message
                        );
                        failure
                    })?;
                Ok((program, rest.to_vec(), None))
            }
            None => Err(Failure::new(
                "spawn_error",
                "Empty argv: no program to run. Put the executable name or path first in argv.",
            )),
        },
        (None, None) => Err(Failure::new("EINVAL", "exec needs command or argv")),
    }
}

pub(super) fn command_context(request: &ExecRequest) -> String {
    let command = request
        .command
        .as_deref()
        .or_else(|| request.argv.as_ref()?.first().map(String::as_str))
        .unwrap_or("<unspecified command>");
    format!(
        "{} in {}",
        diagnostic_value(command),
        diagnostic_value(&request.cwd)
    )
}

pub(super) fn aborted_failure(request: &ExecRequest) -> Failure {
    Failure::new(
        "aborted",
        format!(
            "Execution of {} was cancelled. Retry if you still need the command to run.",
            command_context(request)
        ),
    )
}

pub(super) fn start(
    id: u32,
    request: &ExecRequest,
    output: &Arc<Output>,
    control: &Control,
    groups: &Groups,
) -> Result<RunningProcess, Failure> {
    let (sender, receiver) = mpsc::sync_channel(OUTPUT_QUEUE);
    control.attach(sender.clone());
    if control.aborted.load(Ordering::SeqCst) {
        return Err(aborted_failure(request));
    }
    let (program, args, stdin_command) = resolve_command(request)?;
    if request.pipe_stdin {
        control.enable_stdin();
    }
    let (pipes, group, exited) =
        groups.start((id, "exec"), &sender, &program, &request.cwd, || {
            spawn(
                request,
                &program,
                &args,
                stdin_command.is_some() || request.pipe_stdin,
            )
        })?;
    control.bind_group(&group);
    let deadline = request
        .timeout
        .and_then(|timeout| Instant::now().checked_add(timeout));
    let stop = Arc::new(AtomicBool::new(false));
    let gate = request.window.is_none().then(|| output.clone());
    let mut workers = PipeWorkers {
        stop: stop.clone(),
        stdin: None,
        threads: Vec::new(),
    };
    workers.threads.push(spawn_reader(
        0,
        pipes.stdout,
        sender.clone(),
        stop.clone(),
        gate.clone(),
    ));
    workers
        .threads
        .push(spawn_reader(1, pipes.stderr, sender, stop.clone(), gate));
    // Legacy WSL scripts are fed on stdin after both output readers start. A child
    // may emit output before it starts reading the rest of the script.
    if let Some(mut stdin) = pipes.stdin {
        if let Some(command) = stdin_command {
            workers.threads.push(thread::spawn(move || {
                let _ = stdin.write_all(command.as_bytes());
            }));
        } else if let Some(pipe) = control.stdin() {
            workers.stdin = Some(pipe.clone());
            let pipe = pipe.clone();
            workers
                .threads
                .push(thread::spawn(move || pipe.drain(stdin)));
        }
    }
    Ok(RunningProcess {
        receiver,
        exited,
        deadline,
        group,
        workers,
    })
}
