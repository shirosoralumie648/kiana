//! Resolve explicit user navigation before constructing a model request.
//! Tool output, extension inputs and queued messages cannot redirect a turn.

use kiana_session_core::work_protocol::commands::ConversationScope;

use super::*;
use crate::personal_home::{
    agenda,
    portfolio::{DeskTopic, DeskView, desk_scope},
};
use crate::work_d0::WorkUid;

mod brief;
pub(super) use brief::Draft;
mod client;
mod history;
mod topics;

#[derive(Debug, PartialEq)]
enum Destination<'a> {
    Home,
    Id(i64),
    Title(&'a str),
    Continue,
    Invalid,
}

fn strip_prefix<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|prefix| {
        text.get(..prefix.len())
            .filter(|s| s.eq_ignore_ascii_case(prefix))
            .map(|_| &text[prefix.len()..])
    })
}

fn boundary(rest: &str) -> bool {
    rest.chars()
        .next()
        .is_none_or(|ch| ch.is_whitespace() || ".,!?:，。！：？、」”\"》".contains(ch))
}

// These are explicit user controls, never inferred from a previous message,
// a project name, or the model's classification of the user's intent.
fn review_requested(query: &str) -> bool {
    let text = query.trim();
    text.strip_prefix("只读").is_some_and(boundary)
        || text
            .split(|ch: char| "，。！？：；,.!?:;\n".contains(ch))
            .any(|clause| {
                let clause = clause.trim();
                matches!(
                    clause.strip_prefix("请").unwrap_or(clause).trim(),
                    "不要派工" | "不要重复派工" | "本轮只读" | "不派工"
                ) || [
                    "do not dispatch",
                    "don't dispatch",
                    "no dispatch",
                    "read only",
                ]
                .iter()
                .any(|phrase| clause.eq_ignore_ascii_case(phrase))
            })
}

fn navigation(text: &str) -> Option<Destination<'_>> {
    let text = text.trim();
    let text = text.strip_prefix("请").unwrap_or(text).trim_start();
    let home = [
        "回到首页",
        "返回首页",
        "回到工作首页",
        "回到 PM 首页",
        "back to home",
        "return home",
    ];
    if strip_prefix(text, &home).is_some_and(boundary) {
        return Some(Destination::Home);
    }
    // A new objective belongs to the portfolio. Merely mentioning another
    // task inside a sentence must never abandon the current Work.
    let new = [
        "另开一项工作",
        "另开工作",
        "另开一个任务",
        "新开一项工作",
        "新开工作",
        "插入新任务",
        "start a new work",
        "start a new task",
    ];
    if strip_prefix(text, &new).is_some_and(boundary) {
        return Some(Destination::Home);
    }
    // A bare continuation is resolved from the bounded project receipts below.
    // It must not guess from arbitrary chat history or from a closed Work.
    if matches!(text, "继续" | "继续。")
        || text.trim_end_matches('.').eq_ignore_ascii_case("continue")
    {
        return Some(Destination::Continue);
    }
    let target = strip_prefix(
        text,
        &[
            "回到",
            "切回",
            "返回",
            "切换到",
            "继续处理",
            "回去继续",
            "return to ",
            "go back to ",
            "resume ",
            "continue ",
            "继续",
        ],
    )?
    .trim_start();
    let target = target.strip_prefix("之前的").unwrap_or(target).trim_start();
    let labelled = strip_prefix(target, &["工作"]).or_else(|| {
        strip_prefix(target, &["Work"])
            .filter(|s| s.starts_with(['#', '＃']) || s.starts_with(char::is_whitespace))
    });
    let suffix = labelled.unwrap_or(target).trim_start();
    let marked = suffix
        .strip_prefix('#')
        .or_else(|| suffix.strip_prefix('＃'));
    let number = marked.unwrap_or(suffix).trim_start();
    if marked.is_some() || labelled.is_some() && number.starts_with(|c: char| c.is_ascii_digit()) {
        let len = number.bytes().take_while(u8::is_ascii_digit).count();
        let rest = &number[len..];
        if (boundary(rest) || rest.starts_with("继续") || rest.starts_with("的"))
            && let Ok(id) = number[..len].parse::<i64>()
        {
            return Some(Destination::Id(id));
        }
        return Some(Destination::Invalid);
    }
    // A separated label can precede a title. Keep contiguous names such
    // as “工作台” intact so that they cannot redirect to a Work called “台”.
    let title = if labelled.is_some_and(|s| s.starts_with(char::is_whitespace)) {
        suffix
    } else {
        target
    };
    (!title.is_empty()).then_some(Destination::Title(title))
}

fn title_matches(target: &str, objective: &str) -> bool {
    let title = objective.trim();
    if title.is_empty()
        || !target
            .get(..title.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(title))
    {
        return false;
    }
    let rest = &target[title.len()..];
    boundary(rest)
        || ["那件工作", "这件工作", "的进度", "继续"]
            .iter()
            .any(|s| rest.starts_with(s))
}

/// Only the original, unchanged user text of a desk turn may select personal
/// facts. Extension input, replay, project tasks and queued follow-ups cannot.
#[derive(Clone)]
pub(super) struct Recall {
    view: DeskView,
    origin: Option<String>,
    anchor: Option<String>,
    session: String,
    run: u64,
    query: Option<Arc<str>>,
    steering: Vec<String>,
    attachment: Option<String>,
    proposal: Option<brief::Proposal>,
    device: Option<pm_sync::DeviceTarget>,
}

impl Core {
    /// A missing profile or changed permissions must never turn a running
    /// desk into a project Home. Keep the management boundary even if the
    /// store has become unreadable. Actual dispatch still validates desk_root.
    pub(super) fn in_personal_workspace(&self) -> bool {
        self.with_session(|manager| {
            let cwd = std::path::Path::new(manager.get_cwd());
            cwd.ends_with(".kiana-work/personal-workspace")
                || cwd.ends_with("http-daemon/personal-workspace")
                || (cwd.ends_with("personal-workspace")
                    && crate::personal_home::portfolio::desk_root(manager).is_some())
        })
    }

    pub(super) fn at_personal_desk(&self) -> bool {
        self.on_pm_home() && self.in_personal_workspace()
    }

    pub(super) fn work_pm_label(&self) -> &'static str {
        if self.in_personal_workspace() {
            "Personal PM"
        } else {
            "Project PM"
        }
    }

    /// A turn using personal facts must stay out of the optional account feed.
    /// Treat a failed local read as private too, without inventing any facts.
    pub(super) async fn prepare_personal_recall(&self, query: Option<&str>) -> bool {
        if !self.at_personal_desk() {
            return false;
        }
        let anchor = self.with_session(|manager| manager.get_leaf_id().map(str::to_owned));
        let root = self.with_session(crate::personal_home::portfolio::desk_root);
        let (Some(query), Some(root)) = (query, root) else {
            // A transformed input or attachment still needs a history boundary.
            // No previous dialogue, personal facts, dispatch or account context.
            *lock(&self.pm_recall) = Some(Recall {
                view: DeskView {
                    scope: None,
                    facts: false,
                    topic: None,
                    review: true,
                },
                origin: None,
                anchor,
                session: self.session_id(),
                run: self.run_sequence.load(Ordering::SeqCst),
                query: None,
                steering: Vec::new(),
                attachment: None,
                proposal: None,
                device: None,
            });
            return true;
        };
        let review = review_requested(query);
        let special = topics::select(self, &root, query).await;
        if let Some((topic, device)) = special {
            *lock(&self.pm_recall) = Some(Recall {
                view: DeskView {
                    scope: None,
                    facts: false,
                    topic: Some(topic),
                    review,
                },
                origin: None,
                anchor,
                session: self.session_id(),
                run: self.run_sequence.load(Ordering::SeqCst),
                query: Some(Arc::from(query)),
                steering: Vec::new(),
                attachment: None,
                proposal: None,
                device,
            });
            return true;
        }
        let attachment = match crate::personal_home::memory::recall(&root, query) {
            Ok(facts) => facts,
            Err(_) => Some("<personal-facts unavailable=\"true\"/>".to_owned()),
        };
        let mut scope = desk_scope(&root, query);
        let mut origin = None;
        let facts = attachment.is_some();
        if !facts
            && history::continuation(query)
            && scope.as_ref().is_some_and(|s| s.selector.is_empty())
        {
            // Ambiguous, private, deleted or rebound targets get a clarification,
            // never the general inbox or a guess based on arbitrary old text.
            scope = self
                .with_session(history::previous)
                .and_then(|(id, input, key)| {
                    let prior = desk_scope(&root, &input).filter(|s| s.key == key)?;
                    origin = Some(id);
                    Some(prior)
                });
        }
        let private = facts || scope.as_ref().is_none_or(|s| !s.selector.is_empty());
        *lock(&self.pm_recall) = Some(Recall {
            view: DeskView {
                scope,
                facts,
                topic: None,
                review,
            },
            origin,
            anchor,
            query: Some(Arc::from(query)),
            steering: Vec::new(),
            session: self.session_id(),
            run: self.run_sequence.load(Ordering::SeqCst),
            attachment,
            proposal: None,
            device: None,
        });
        private
    }

    // Keep the input on the local session thread. Re-read the portfolio for
    // each request so a receipt arriving during the turn is visible.
    pub(super) fn desk_view(&self) -> Option<DeskView> {
        let session = self.session_id();
        lock(&self.pm_recall)
            .as_ref()
            .filter(|recall| {
                recall.session == session && recall.run == self.run_sequence.load(Ordering::SeqCst)
            })
            .map(|recall| recall.view.clone())
    }

    pub(super) fn attach_personal_recall(&self, context: &mut AgentContext, model: &Model) {
        let session = self.session_id();
        let attachment = lock(&self.pm_recall)
            .as_ref()
            .filter(|fact| {
                fact.session == session && fact.run == self.run_sequence.load(Ordering::SeqCst)
            })
            .and_then(|fact| fact.attachment.clone());
        let Some(text) = attachment else { return };
        context
            .messages
            .push(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(text),
                timestamp: now_ms(),
            })));
        if precheck_input_with_defaults(&transcript_for_context(context), model).is_err() {
            context.messages.pop();
        }
    }
}

impl AgentSession {
    /// Display role for a Work session. Focusing a Work changes neither the
    /// management directory nor the role. Never use the label for authorization.
    pub fn work_pm_label(&self) -> &'static str {
        self.core.work_pm_label()
    }

    /// The management workspace is unchanged when the user focuses a local Work.
    pub fn in_personal_workspace(&self) -> bool {
        self.core.in_personal_workspace()
    }

    /// Local user commands edit explicit facts. No PM tool or Worker can invoke this
    /// handler through dispatch_project or the task tool family.
    pub(crate) fn personal_facts(&self, args: &[&str]) -> Result<String, String> {
        if !self.on_pm_home() {
            return Err("请先返回个人工作台首页。".into());
        }
        let root = self
            .core
            .with_session(crate::personal_home::portfolio::desk_root)
            .ok_or("请使用 kiana work desk 打开个人工作台。")?;
        crate::personal_home::memory::command(&root, args)
    }

    /// The complete local portfolio is visible to the user at the desk only.
    pub fn desk_summary(&self) -> Result<String, String> {
        self.desk_summary_for(None)
    }

    pub(crate) fn desk_summary_for(&self, only: Option<&str>) -> Result<String, String> {
        if !self.on_pm_home() {
            return Err("请先返回个人工作台首页。".into());
        }
        let root = self
            .core
            .with_session(crate::personal_home::portfolio::desk_root)
            .ok_or("请使用 kiana work desk 打开跨项目工作台。")?;
        crate::personal_home::portfolio::desk_summary(&root, only)
    }

    /// This is a local user command, never exposed as a model tool.
    pub(crate) fn update_pm_preferences(&self, parts: &[&str]) -> Result<String, String> {
        let missing = "请在持久化的 Work 会话中设置个人偏好。";
        if !self.core.is_pm() {
            return Err(missing.into());
        }
        let root = self
            .core
            .with_session(crate::personal_home::session_root)
            .ok_or(missing)?;
        crate::personal_home::change(&root, parts)
            .map(|profile| profile.display())
            .map_err(|error| error.to_string())
    }

    /// Local UI metadata only. The provider and delegated agents never need
    /// a stable user identifier to perform work on a project.
    pub fn personal_pm_identity(
        &self,
    ) -> std::io::Result<Option<crate::personal_home::PersonalPmIdentity>> {
        if !self.core.is_pm() {
            return Ok(None);
        }
        let Some(root) = self.core.with_session(crate::personal_home::session_root) else {
            return Ok(None);
        };
        crate::personal_home::load(&root)
    }

    /// Read-only resolution. Clients with a focus lease must acquire the
    /// destination explicitly before submitting a turn to a different Work.
    pub async fn pm_navigation_target(
        &self,
        text: &str,
    ) -> Result<Option<ConversationScope>, AgentSessionError> {
        let Some(destination) = navigation(text) else {
            return Ok(None);
        };
        if !self.core.is_pm() || self.is_streaming() || self.is_compacting() {
            return Ok(None);
        }
        if destination == Destination::Home {
            return Ok((!self.on_pm_home()).then_some(ConversationScope::PmHome));
        }
        // A focused Work owns an unqualified continuation. Only the PM Home
        // may search the portfolio, otherwise a casual "continue" could
        // redirect a user away from the project they are already viewing.
        if destination == Destination::Continue
            && (self.active_work().is_some() || !self.on_pm_home())
        {
            return Ok(None);
        }
        let origin = self.session_id();
        let scope = self.marked_conversation();
        let works = self
            .work_engine()
            .list()
            .await
            .map_err(|e| AgentSessionError::other(e.to_string()))?;
        if self.session_id() != origin || self.marked_conversation() != scope {
            return Err(AgentSessionError::other(
                "Session changed during PM navigation.",
            ));
        }
        let mut matching = works.iter().filter(|work| {
            work.is_writable_by(&origin)
                && match destination {
                    Destination::Id(id) => id == work.work_id.0,
                    Destination::Title(title) => title_matches(title, &work.objective),
                    Destination::Continue => {
                        work.state.accepts_new_run()
                            && work.active_run_id.is_none()
                            && self.project_report(work).is_some()
                    }
                    _ => false,
                }
        });
        let Some(work) = matching.next() else {
            if matches!(destination, Destination::Id(_) | Destination::Invalid) {
                return Err(AgentSessionError::other(
                    "No matching Work. Use /work list to check the ID.",
                ));
            }
            return Ok(None);
        };
        if let Some(other) = matching.next() {
            if destination == Destination::Continue {
                // Show a bounded set of stable selectors, never echo arbitrary
                // project text into a terminal error or the next model turn.
                let choices = std::iter::once(work)
                    .chain(std::iter::once(other))
                    .chain(matching)
                    .take(6)
                    .map(|work| format!("#{}", work.work_id.0))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(AgentSessionError::other(format!(
                    "Several resumable projects match ({choices}). Use /work list for all Works, then /work use <id> or continue #<id>."
                )));
            }
            return Err(AgentSessionError::other(
                "Several Works match. Use /work use <id> to select one.",
            ));
        }
        Ok(
            (self.active_work() != Some(work.work_id)).then(|| ConversationScope::Work {
                work_uid: work.work_uid.clone(),
            }),
        )
    }

    /// Apply local user navigation before model input is assembled.
    pub async fn route_pm_navigation(&self, text: &str) -> Result<bool, AgentSessionError> {
        let engine = self.work_engine();
        match self.pm_navigation_target(text).await? {
            Some(ConversationScope::PmHome) => engine.open_pm_home(),
            Some(ConversationScope::Work { work_uid }) => {
                engine.focus_uid(&WorkUid(work_uid)).await
            }
            _ => return Ok(false),
        }
        .map_err(|e| AgentSessionError::other(e.to_string()))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_project_reviews_have_a_one_turn_control() {
        for input in [
            "只读 gallery 进展如何？",
            "只读：请说明回执",
            "gallery 进展如何？不要派工。",
            "先确认范围， 请不要重复派工。",
            "Status for gallery, do not dispatch.",
        ] {
            assert!(review_requested(input), "{input}");
        }
        for input in [
            "只读文件的兼容性检查，派给 gallery",
            "给 gallery 派工，请告诉我为什么不要派工给 billing",
            "gallery, read only the README",
            "检查 no-dispatch 分支",
        ] {
            assert!(!review_requested(input), "{input}");
        }
    }

    #[test]
    fn navigation_requires_a_direct_request_and_a_complete_work_reference() {
        assert!(navigation("分析为什么要切换到 Work 1").is_none());
        assert!(navigation("另开工作区会怎样？").is_none());
        let Some(Destination::Title(name)) =
            navigation("回到之前的会员折扣修复那件工作，进度怎样？")
        else {
            panic!()
        };
        assert!(title_matches(name, "会员折扣修复"));
        assert!(!title_matches(name, "会员"));
        assert!(!title_matches("release-candidate", "release"));
        assert_eq!(navigation("切回工作台"), Some(Destination::Title("工作台")));
        assert_eq!(navigation("继续"), Some(Destination::Continue));
        assert_eq!(navigation("continue"), Some(Destination::Continue));
        assert_eq!(navigation("Continue."), Some(Destination::Continue));
        assert_eq!(
            navigation("回到工作 会员折扣"),
            Some(Destination::Title("会员折扣"))
        );
        assert_eq!(
            navigation("resume Work Parser"),
            Some(Destination::Title("Parser"))
        );
        for input in [
            "回到 #12, please",
            "返回工作 12",
            "请继续工作12，先报告",
            "resume work 12",
            "continue #12",
            "return to Work #12",
            "切换到 work#12",
            "切换到 work＃12",
        ] {
            assert_eq!(navigation(input), Some(Destination::Id(12)), "{input}");
        }
        for input in [
            "切回 #12foo",
            "返回工作 12a",
            "回到 #",
            "回到 Work#",
            "resume Work#abc",
            "切回 工作 ＃abc",
            "回到 #9223372036854775808",
        ] {
            assert_eq!(navigation(input), Some(Destination::Invalid), "{input}");
        }
        for input in [
            "回到首页，汇报进度",
            "请另开一项工作：修复导出",
            "插入新任务，调查启动变慢",
            "start a new task: inspect a file",
            "start a new task about the backlog",
            "回到首页 汇报进度",
        ] {
            assert_eq!(navigation(input), Some(Destination::Home), "{input}");
        }
    }
}
