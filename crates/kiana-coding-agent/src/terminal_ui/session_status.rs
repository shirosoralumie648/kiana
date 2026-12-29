//! Publish the combined lifecycle of the two views sharing a terminal.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ViewStatus {
    Idle,
    Done,
    Starting,
    Draft,
    Working,
    Waiting,
}

impl ViewStatus {
    pub(super) fn new(waiting: bool, working: bool, draft: bool, history: bool) -> Self {
        if waiting {
            Self::Waiting
        } else if working {
            Self::Working
        } else if draft {
            Self::Draft
        } else if history {
            Self::Done
        } else {
            Self::Idle
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Done => "done",
            Self::Starting => "starting",
            Self::Draft => "draft",
            Self::Working => "working",
            Self::Waiting => "waiting",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Snapshot {
    status: ViewStatus,
    minutes: u64,
    title: String,
}

pub(super) struct SessionStatus {
    path: PathBuf,
    views: [Option<Snapshot>; 2],
    published: Option<Snapshot>,
}

impl SessionStatus {
    pub(super) fn from_env() -> Option<Self> {
        let path = std::env::var_os("KIANA_TERMINAL_STATUS")?.into();
        Some(Self {
            path,
            views: [None, None],
            published: None,
        })
    }

    pub(super) fn update(
        &mut self,
        tab: usize,
        status: ViewStatus,
        minutes: u64,
        title: Option<&str>,
    ) {
        let title = title.unwrap_or_default();
        if self.views[tab].as_ref().is_none_or(|previous| {
            previous.status != status || previous.minutes != minutes || previous.title != title
        }) {
            self.views[tab] = Some(Snapshot {
                status,
                minutes,
                title: title.into(),
            });
        }
        self.publish();
    }

    pub(super) fn begin_submission(&mut self, tab: usize) -> bool {
        let Some(view) = &mut self.views[tab] else {
            return false;
        };
        if !matches!(view.status, ViewStatus::Idle | ViewStatus::Done) {
            return false;
        }
        view.status = ViewStatus::Working;
        self.publish();
        true
    }

    pub(super) fn clear(&mut self, tab: usize) {
        self.views[tab] = None;
        self.publish();
    }

    fn publish(&mut self) {
        let Some(combined) = self.views.iter().flatten().max_by_key(|view| view.status) else {
            return;
        };
        if self.published.as_ref() == Some(combined) {
            return;
        }
        match write_status(&self.path, combined) {
            Ok(()) => self.published = Some(combined.clone()),
            Err(error) => kiana_config::logging::log(
                kiana_config::logging::LogLevel::Debug,
                "kiana::terminal",
                &format!("状态写入失败：{error}"),
            ),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn write_status(path: &Path, snapshot: &Snapshot) -> std::io::Result<()> {
    kiana_server::daemon::terminal_session::update_status(
        path,
        snapshot.status.label(),
        snapshot.minutes,
        &snapshot.title,
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn write_status(_path: &Path, _snapshot: &Snapshot) -> std::io::Result<()> {
    Ok(())
}
