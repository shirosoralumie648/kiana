use kiana_interactive::workbench::operations;

#[cfg(unix)]
mod unix {
    use std::{
        fs::File,
        io::{BufRead, Read, Write},
        os::fd::{FromRawFd, RawFd},
        process::{Command, Stdio},
    };

    use super::operations::{
        capability::{TerminalCapabilityMatrix, TerminalLevel, TerminalSize},
        i18n::Locale,
    };
    use kiana_session_core::work_protocol::commands::{
        ApprovalDecide, ApprovalDecision, ApprovalGate, ApprovalState, WorkCommand,
        WorkCommandRequest,
    };
    use unicode_width::UnicodeWidthStr;

    const CHILD: &str = "WP15_PTY_CHILD";
    const CASES: usize = 20;

    #[test]
    fn pty_worker() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let mut window = std::mem::MaybeUninit::<libc::winsize>::uninit();
        // STDOUT is the PTY slave assigned by the parent.
        let status =
            unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, window.as_mut_ptr()) };
        assert_eq!(status, 0);
        let window = unsafe { window.assume_init() };
        let size = TerminalSize::new(window.ws_col, window.ws_row);
        let cap = TerminalCapabilityMatrix::from_environment(size, true, true, true, false);
        assert_eq!(cap.level(), TerminalLevel::L5);
        assert!(cap.is_remote());
        let output = cap.render_text(
            Locale::En,
            &["Work w1", "Receipt Partial · Acceptance Unverified"],
            &[],
            &[],
            &["Review approval a1"],
        );
        let mut inputs = std::io::stdin().lock().lines();
        for index in 0..CASES {
            let approval = inputs.next().unwrap().unwrap();
            let acceptance = inputs.next().unwrap().unwrap();
            let id = format!("a{index}");
            let approval_command = approval.strip_prefix("/work approvals ").unwrap();
            assert!(output.contains("/work approvals"));
            assert_eq!(approval_command, id);
            let mut gate = ApprovalGate::new(id.clone(), 100);
            let decided = gate
                .decide(
                    &ApprovalDecide {
                        approval_id: id,
                        decision_seq: 0,
                        decision: ApprovalDecision::AllowOnce,
                        scope: None,
                        reason: None,
                        idempotency_key: Some(format!("approval-{index}")),
                    },
                    1,
                )
                .unwrap();
            assert_eq!(decided.status, ApprovalState::ApprovedPendingExecution);

            let work_uid = acceptance.strip_prefix("/work acceptance ").unwrap();
            assert!(output.contains("/work acceptance"));
            assert_eq!(work_uid, format!("w{index}"));
            WorkCommandRequest {
                work_uid: work_uid.into(),
                command: WorkCommand::AcceptanceSubmit,
                expected_revision: Some(1),
                expected_owner_epoch: Some(1),
                expected_graph_rev: None,
                graph_hash: None,
                acceptance_key: None,
                expected_focus_epoch: None,
                expected_repair_generation: None,
                payload: serde_json::json!({}),
                idempotency_key: format!("acceptance-{index}"),
            }
            .validate()
            .unwrap();
        }
        let sequence = cap.osc9("Kiana", "Work has an update").unwrap();
        std::io::stdout()
            .write_all(format!("VISIBLE\n{output}\n{sequence}\nCOMPLETED {CASES}\n").as_bytes())
            .unwrap();
    }

    fn open_pty(columns: u16, rows: u16) -> (File, File) {
        let (mut master, mut slave): (RawFd, RawFd) = (-1, -1);
        let window = libc::winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // openpty gives ownership of both descriptors on success.
        let result = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                &window,
            )
        };
        assert_eq!(result, 0, "{}", std::io::Error::last_os_error());
        unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) }
    }

    #[test]
    fn ssh_tmux_terminal_has_narrow_slash_paths_and_wrapped_osc() {
        for (columns, rows) in [(40, 15), (60, 20)] {
            let (mut master, slave) = open_pty(columns, rows);
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "unix::pty_worker", "--nocapture"])
                .env(CHILD, "1")
                .env("TERM", "tmux-256color")
                // TERM supplies the probe's tmux profile. This PTY worker has no
                // real multiplexer connection or desktop terminal of its own.
                .env_remove("TMUX")
                .env_remove("STY")
                .env_remove("TERM_PROGRAM")
                .env_remove("VTE_VERSION")
                .env_remove("GHOSTTY_RESOURCES_DIR")
                .env_remove("KITTY_WINDOW_ID")
                .env_remove("KIANA_NOTIFICATIONS")
                .env("SSH_CONNECTION", "192.0.2.1 2000 192.0.2.2 22")
                .stdin(Stdio::from(slave.try_clone().unwrap()))
                .stderr(Stdio::from(slave.try_clone().unwrap()))
                .stdout(Stdio::from(slave))
                .spawn()
                .unwrap();
            for index in 0..CASES {
                write!(
                    master,
                    "/work approvals a{index}\n/work acceptance w{index}\n"
                )
                .unwrap();
            }
            let mut bytes = Vec::new();
            // Linux PTYs report EIO when the last slave descriptor closes.
            if let Err(error) = master.read_to_end(&mut bytes) {
                assert_eq!(error.raw_os_error(), Some(libc::EIO));
            }
            let output = String::from_utf8(bytes).unwrap();
            assert!(child.wait().unwrap().success(), "{output}");
            let (_, visible) = output.split_once("VISIBLE\r\n").unwrap();
            let (rendered, _) = visible
                .split_once("\x1bPtmux;\x1b\x1b]9;Kiana: Work has an update\x1b\x1b\\\x1b\\")
                .unwrap();
            assert!(
                rendered
                    .lines()
                    .all(|line| line.width() <= usize::from(columns))
            );
            assert!(rendered.contains("/work approvals"));
            assert!(rendered.contains("/work acceptance"));
            assert!(visible.contains(&format!("COMPLETED {CASES}")));
        }
    }
}
