//! The same local comparison and confirmation flow in Agent and Work.
//! A draft opens no child session. Every operation that spends money,
//! changes a ref, or removes a directory requires a new painted prompt.
mod project;
mod render;
use super::{Editor, clean, matches_key, mouse};
use kiana_session::work_pm_v2::terminal_compare::{Base, Comparison, Draft, Review};
pub(crate) use project::Project;
use std::{
    rc::Rc,
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;

#[derive(Default)]
pub(crate) struct Panel {
    view: Option<Box<View>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Confirm {
    Start,
    Adopt,
    Clean,
}
enum Outcome {
    Decision(Box<Review>),
    Adopted(String),
    Cleaned(usize),
    Stopped,
}

struct Edit {
    field: Option<usize>,
    text: Editor,
}

struct View {
    project: Project,
    base: Base,
    draft: Draft,
    selected: usize,
    edit: Option<Edit>,
    confirmation: Option<Confirm>,
    painted: bool,
    comparison: Option<Comparison>,
    review: Option<Rc<Review>>,
    job: Option<JoinHandle<Result<Outcome, String>>>,
    activity: &'static str,
    adopted: Option<String>,
    cleaned: bool,
    hidden: bool,
    notice: String,
    scroll: usize,
    tick: Instant,
}

impl Drop for View {
    fn drop(&mut self) {
        // Dropping a compare future cancels its unfinished Fleet members.
        // Never cancel a user-approved git merge partway through.
        if self.activity == RUNNING
            && let Some(job) = self.job.take()
        {
            job.abort();
        }
    }
}
const RUNNING: &str = "比较进行中";

impl Panel {
    pub(crate) fn visible(&self) -> bool {
        self.view.as_ref().is_some_and(|v| !v.hidden)
    }
    pub(crate) fn resume(&mut self) -> bool {
        if let Some(v) = self.view.as_mut() {
            v.hidden = false;
            return true;
        }
        false
    }
    pub(crate) async fn open(&mut self, project: Project, goal: &str) -> Result<(), String> {
        if self.resume() {
            return Ok(());
        }
        if goal.trim().is_empty() {
            return Err("请输入 /ultra 目标，例如 /ultra 修复搜索超时。".into());
        }
        let draft = Draft::new(&project.parent, goal)?;
        let base = Base::at(&project.cwd).await?;
        if base.root != project.cwd.canonicalize().map_err(|e| e.to_string())? {
            return Err("请从项目的 Git 根目录启动比较，避免扩大文件访问范围。".into());
        }
        self.view = Some(Box::new(View {
            project,
            base,
            draft,
            selected: 0,
            edit: None,
            confirmation: None,
            painted: false,
            comparison: None,
            review: None,
            job: None,
            activity: "候选草稿",
            adopted: None,
            cleaned: false,
            hidden: false,
            notice: String::new(),
            scroll: 0,
            tick: Instant::now(),
        }));
        Ok(())
    }

    pub(crate) async fn key(&mut self, key: &str) {
        let Some(view) = self.view.as_mut() else {
            return;
        };
        match view.input(key).await {
            Ok(true) => self.view = None,
            Ok(false) => {}
            Err(e) => view.notice = e,
        }
    }

    pub(crate) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let view = self.view.as_ref()?;
        view.job.as_ref()?;
        if view.hidden {
            return Some(now + Duration::from_millis(25));
        }
        Some((view.tick + Duration::from_millis(300)).min(now + Duration::from_millis(25)))
    }

    pub(crate) async fn poll(&mut self, notice: &mut String) -> bool {
        let Some(v) = self.view.as_mut() else {
            return false;
        };
        if !v.job.as_ref().is_some_and(JoinHandle::is_finished) {
            if !v.hidden && v.job.is_some() && v.tick.elapsed() >= Duration::from_millis(300) {
                v.tick = Instant::now();
                return true;
            }
            return false;
        }
        let Some(job) = v.job.take() else {
            return false;
        };
        v.scroll = 0;
        v.notice.clear();
        match job
            .await
            .unwrap_or_else(|_| Err("本地任务意外停止。请检查保留的工作树。".into()))
        {
            Ok(Outcome::Decision(review)) => {
                v.activity = "决定卡";
                v.selected = review.preferred().unwrap_or(0);
                v.review = Some(Rc::from(review));
            }
            Ok(Outcome::Adopted(id)) => {
                v.activity = "已采用";
                v.adopted = Some(id);
            }
            Ok(Outcome::Cleaned(n)) => {
                v.activity = "清理完成";
                v.notice = format!("已清理 {n} 个候选工作树。");
                v.cleaned = true;
            }
            Ok(Outcome::Stopped) => {
                v.activity = "已停止";
                v.notice = "候选已停止，工作树保留。".into();
            }
            Err(reason) => {
                v.activity = if v.review.is_some() {
                    "决定卡"
                } else {
                    "比较已停止"
                };
                v.notice = reason;
            }
        }
        if v.hidden {
            *notice = format!("Ultra-Work · {}  输入 /ultra 查看。", v.activity);
        }
        true
    }
}

impl View {
    fn edit_key(&mut self, key: &str) -> Result<(), String> {
        if matches_key(key, "escape") || matches_key(key, "ctrl+c") {
            self.edit = None;
            return Ok(());
        }
        let Some(edit) = self.edit.as_mut() else {
            return Ok(());
        };
        if !(matches_key(key, "tab") || matches_key(key, "enter")) {
            edit.text.key(key);
            return Ok(());
        }
        if edit.text.rejected {
            return Err(Editor::TOO_LONG.into());
        }
        let text = edit.text.text.clone();
        if let Some(i) = edit.field {
            let candidate = &mut self.draft.candidates[self.selected];
            candidate.update(i, text)?;
            if i < 2 {
                self.edit = Some(Edit {
                    field: Some(i + 1),
                    text: Editor::new(candidate.field(i + 1)),
                });
                return Ok(());
            }
        } else {
            self.draft
                .set_budget(text.trim().parse().map_err(|_| "请输入美元金额。")?)?;
        }
        self.edit = None;
        Ok(())
    }
    async fn execute(&mut self, what: Confirm) -> Result<(), String> {
        let task = match what {
            Confirm::Start => {
                let c = self
                    .project
                    .confirm(self.draft.clone(), self.base.clone())
                    .await?;
                self.comparison = Some(c.clone());
                self.activity = RUNNING;
                tokio::task::spawn_local(async move {
                    c.run().await.map(Box::new).map(Outcome::Decision)
                })
            }
            Confirm::Adopt => {
                self.project.recheck()?;
                let c = self.comparison.clone().ok_or("比较尚未开始。")?;
                let review = self.review.clone().ok_or("还没有决定卡。")?;
                let i = self.selected;
                self.activity = "正在合并";
                tokio::task::spawn_local(
                    async move { c.adopt(&review, i).await.map(Outcome::Adopted) },
                )
            }
            Confirm::Clean => {
                let c = self.comparison.clone().ok_or("比较尚未开始。")?;
                let review = self.review.clone();
                self.activity = "正在清理";
                tokio::task::spawn_local(async move {
                    c.clean(review.as_deref()).await.map(Outcome::Cleaned)
                })
            }
        };
        self.job = Some(task);
        Ok(())
    }

    async fn input(&mut self, key: &str) -> Result<bool, String> {
        let is = |name| matches_key(key, name);
        let cancel = is("escape") || is("ctrl+c");
        let label = kiana_tui::keys::decode_printable_key(key)
            .unwrap_or_else(|| key.into())
            .to_ascii_lowercase();
        if self.edit.is_some() {
            self.notice.clear();
            self.edit_key(key)?;
            return Ok(false);
        }
        if is("pageUp") || is("pageDown") {
            self.scroll = if is("pageUp") {
                self.scroll.saturating_sub(5)
            } else {
                self.scroll.saturating_add(5)
            };
            return Ok(false);
        }
        if let Some(action) = self.confirmation {
            if cancel || label == "n" {
                self.confirmation = None;
                self.scroll = 0;
                self.notice.clear();
            } else if label == "y" && self.painted {
                self.confirmation = None;
                self.notice.clear();
                self.scroll = 0;
                self.execute(action).await?;
            }
            return Ok(false);
        }
        if cancel {
            if is("ctrl+c")
                && self.activity == RUNNING
                && let Some(c) = self.comparison.clone()
                && let Some(job) = self.job.take()
            {
                job.abort();
                self.activity = "正在停止";
                self.job = Some(tokio::task::spawn_local(async move {
                    let _ = job.await;
                    c.stop().await;
                    Ok(Outcome::Stopped)
                }));
                return Ok(false);
            }
            if self.comparison.is_none() || self.cleaned {
                return Ok(true);
            }
            self.hidden = true;
            return Ok(false);
        }
        if self.cleaned {
            return Ok(is("enter"));
        }
        self.scroll = 0;
        self.painted = false;
        let n = self.draft.candidates.len();
        if is("up") || is("left") || is("down") || is("right") {
            self.selected = mouse::step(self.selected, n, is("up") || is("left"));
        } else if let Ok(i @ 1..=4) = label.parse::<usize>() {
            if i <= n {
                self.selected = i - 1
            }
        } else if self.job.is_none() {
            if self.comparison.is_none() {
                self.notice.clear();
                match label.as_str() {
                    "a" => {
                        self.draft.add()?;
                        self.selected = n;
                    }
                    "d" => {
                        self.draft.remove(self.selected)?;
                        self.selected = self.selected.min(n - 2);
                    }
                    "e" => {
                        self.edit = Some(Edit {
                            field: Some(0),
                            text: Editor::new(self.draft.candidates[self.selected].field(0)),
                        })
                    }
                    "b" => {
                        self.edit = Some(Edit {
                            field: None,
                            text: Editor::new(self.draft.budget.to_string()),
                        })
                    }
                    _ if is("enter") => self.confirmation = Some(Confirm::Start),
                    _ => {}
                }
            } else if label == "c" {
                self.confirmation = Some(Confirm::Clean);
            } else if label == "r" {
                return Ok(true);
            } else if is("enter")
                && self.adopted.is_none()
                && let Some(review) = &self.review
            {
                if review
                    .change(self.selected)
                    .map_err(str::to_owned)?
                    .files
                    .is_empty()
                {
                    return Err("该候选没有文件改动。".into());
                }
                self.confirmation = Some(Confirm::Adopt);
            }
        }
        Ok(false)
    }
}
