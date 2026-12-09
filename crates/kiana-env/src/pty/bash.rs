use super::{
    DEFAULT_INPUT_WAIT_MS, INPUT_QUEUE, Input, PtyRequest, Terminals, queue_input, run, unix,
};
use crate::errors::Failure;
use crate::exec::{Groups, ProcessChild, ProcessStatus, RunningGroup};
use kiana_env::bash_session::BashTransport;
use std::fs::File;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub(crate) struct BashInput {
    sender: SyncSender<Input>,
    budget: Arc<AtomicUsize>,
}

impl BashInput {
    pub(crate) fn write(&self, bytes: &[u8]) -> Result<(), Failure> {
        queue_input(
            &self.sender,
            &self.budget,
            bytes.to_vec(),
            DEFAULT_INPUT_WAIT_MS,
        )
    }
}

pub(crate) struct BashTerminal {
    master: Arc<File>,
    pub(crate) input: Arc<BashInput>,
    stop: Arc<AtomicBool>,
    writer: Option<JoinHandle<()>>,
}

impl BashTerminal {
    pub(crate) fn spawn(
        id: u32,
        request: PtyRequest,
        program: String,
        groups: &Groups,
        terminals: &Terminals,
    ) -> Result<(Self, RunningGroup, ProcessStatus), Failure> {
        let (sender, inputs) = mpsc::sync_channel(INPUT_QUEUE);
        let input = Arc::new(BashInput {
            sender,
            budget: terminals.input_bytes.clone(),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, startup) = mpsc::sync_channel(1);
        let writer = {
            let groups = groups.clone();
            let stop = stop.clone();
            thread::Builder::new()
                .spawn(move || {
                    // The Linux parent-death signal follows the spawning thread.
                    // Launch Bash on its lifetime input worker, not the sessionOpen worker.
                    let (wakeup, _wakes) = mpsc::sync_channel(1);
                    let result =
                        groups.start((id, "bashSession"), &wakeup, &program, &request.cwd, || {
                            let (master, child) = unix::spawn(&request, &program)?;
                            let master = Arc::new(master);
                            let child = ProcessChild::unix_terminal(child, master.clone());
                            Ok((master, child))
                        });
                    let master = result.as_ref().ok().map(|(master, _, _)| master.clone());
                    if ready.send(result).is_ok()
                        && let Some(master) = master
                    {
                        run::write_input(master, inputs, &stop);
                    }
                })
                .map_err(|error| {
                    Failure::new(
                        "spawn_error",
                        format!("Could not start the Bash PTY input worker: {error}"),
                    )
                })?
        };
        let (master, group, status) = startup.recv().map_err(|_| {
            Failure::new(
                "spawn_error",
                "The Bash PTY worker ended before signaling readiness",
            )
        })??;
        Ok((
            Self {
                master,
                input,
                stop,
                writer: Some(writer),
            },
            group,
            status,
        ))
    }
}

impl BashTransport for BashTerminal {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.input.write(bytes).map_err(|failure| {
            let kind = if failure.code == "EAGAIN" {
                io::ErrorKind::WouldBlock
            } else {
                io::ErrorKind::BrokenPipe
            };
            io::Error::new(kind, failure.message)
        })
    }

    fn read(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        unix::read_once(&self.master, buffer, timeout)
    }
}

impl Drop for BashTerminal {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}
