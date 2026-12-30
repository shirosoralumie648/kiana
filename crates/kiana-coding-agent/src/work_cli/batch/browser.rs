//! The command line fixes the available project directories for one launch.
//! Preview, confirmation and each receiving process validate the binding again.
use super::*;
use kiana_server::daemon::{DeskExecutor, DispatchPolicy};
use kiana_session::personal_home::portfolio::{
    ProjectLink, ProjectQuestion, ProjectReply, project_link, source_projects,
};
use std::rc::Rc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(crate) struct BrowserProjects {
    root: PathBuf,
    agent: PathBuf,
    custom: Option<PathBuf>,
    no_config: bool,
    allowed: BTreeMap<String, (PathBuf, ProjectLink)>,
    sources: Locations,
    cards_only: bool,
}

impl BrowserProjects {
    /// A browser can address a ticket. Only this host selects its directory.
    fn decision_process(
        &self,
        id: &str,
        alias: &str,
        read_only: bool,
    ) -> Option<tokio::process::Command> {
        let (path, original) = self.allowed.get(alias)?;
        let snapshot = inspect(&self.root).ok()?;
        let row = snapshot["tickets"]
            .as_array()?
            .iter()
            .find(|row| row["id"] == id)?;
        if row["project"] != alias
            || row["outdated"] == true
            || row["state"] != "needs_review"
            || row["receipt"]["progress"]["escalated"] != true
            || !row["receipt"]["runId"].is_null()
            || &project_link(&self.root, path).ok()? != original
        {
            return None;
        }
        let mut child = project_process(
            path,
            &std::env::current_exe().ok()?,
            &self.agent,
            self.custom.as_deref(),
            self.no_config,
            read_only,
        );
        child.args(["work", "decision", id]);
        if !read_only {
            let aliases = source_projects(&self.root, id).ok()?;
            for path in self.sources.select(&self.root, &aliases).ok()? {
                child.arg("--source-dir").arg(path);
            }
        }
        Some(child)
    }

    pub(crate) fn open(
        directories: &[String],
        source_dirs: &[String],
        agent_dir: &Path,
        session_dir: Option<&str>,
        no_config: bool,
        terminal: bool,
    ) -> Result<Option<Rc<dyn DeskExecutor>>, String> {
        let cards_only = directories.is_empty();
        if cards_only && !terminal {
            return Ok(None);
        }
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let agent = cwd.join(agent_dir);
        let custom = session_dir.map(|dir| cwd.join(dir));
        let root = kiana_session::workspace_home::root(&agent, custom.as_deref());
        let mut sources = Locations::new(&root, source_dirs)?;
        let mut allowed = BTreeMap::new();
        for name in directories {
            let path = cwd
                .join(name)
                .canonicalize()
                .map_err(|_| "项目目录不可用。")?;
            let link = project_link(&root, &path)?;
            sources.register(&root, &path, false)?;
            if allowed.insert(link.alias.clone(), (path, link)).is_some() {
                return Err("同一项目只需指定一次。".into());
            }
        }
        Ok(Some(Rc::new(Self {
            root,
            agent,
            custom,
            no_config,
            allowed,
            sources,
            cards_only,
        })))
    }

    // Resolve saved locations lazily so a registration in another terminal
    // is usable immediately. Explicit allow-lists never consult the index.
    fn target(&self, alias: &str) -> Option<PathBuf> {
        if self.cards_only {
            return kiana_session::personal_home::portfolio::terminal_location(&self.root, alias)
                .ok();
        }
        let (path, link) = self.allowed.get(alias)?;
        (&project_link(&self.root, path).ok()? == link).then(|| path.clone())
    }

    fn upstream(&self, aliases: &[String]) -> Option<Vec<PathBuf>> {
        if self.cards_only {
            aliases.iter().map(|alias| self.target(alias)).collect()
        } else {
            self.sources.select(&self.root, aliases).ok()
        }
    }

    fn plan<'a>(&self, ids: &'a [String]) -> Option<Vec<Job<'a>>> {
        let snapshot = inspect(&self.root).ok()?;
        let tickets = snapshot["tickets"].as_array()?;
        let requested = ids
            .iter()
            .map(|id| {
                let alias = tickets.iter().find(|t| t["id"] == *id)?["project"].as_str()?;
                Some((id.as_str(), self.target(alias)?))
            })
            .collect::<Option<Vec<_>>>()?;
        let refs: Vec<_> = requested
            .iter()
            .map(|(id, path)| (*id, path.as_path()))
            .collect();
        let steps = review_batch(&self.root, &refs).ok()?;
        requested
            .into_iter()
            .zip(steps)
            .map(|((id, path), step)| {
                if self.target(&step.project)? != path {
                    return None;
                }
                Some(Job {
                    id,
                    path,
                    sources: self.upstream(&step.source_projects)?,
                    step,
                })
            })
            .collect()
    }
}

/// The read-only child prints a single JSON document. Bound its output and
/// drop the child on timeout, cancellation or oversize responses.
async fn read_local<T: serde::de::DeserializeOwned>(
    mut command: tokio::process::Command,
    limit: usize,
) -> Option<T> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() > limit || !child.wait().await.ok()?.success() {
        return None;
    }
    let parsed = kiana_json::parse(std::str::from_utf8(&bytes).ok()?).ok()?;
    serde_json::from_value(parsed).ok()
}

#[async_trait::async_trait(?Send)]
impl DeskExecutor for BrowserProjects {
    fn comparison_project(&self, alias: &str) -> Option<PathBuf> {
        self.target(alias)
    }
    fn projects(&self) -> Vec<String> {
        if self.cards_only {
            return vec![];
        }
        self.allowed.keys().cloned().collect()
    }

    fn dispatch_policy(&self, alias: &str, sources: &[String]) -> Option<DispatchPolicy> {
        let path = self.target(alias)?;
        self.upstream(sources)?;
        card::preview(&path, &self.agent, self.no_config)
    }

    fn supports_model_dispatch(&self) -> bool {
        true
    }

    fn launch_dispatch_with_model(
        &self,
        id: &str,
        key: &str,
        policy: &DispatchPolicy,
        model: &kiana_server::daemon::DispatchModel,
    ) -> bool {
        let ids = [id.to_owned()];
        let Some(jobs) = self.plan(&ids) else {
            return false;
        };
        let [job] = jobs.as_slice() else { return false };
        if job.step.review_key != key
            || self
                .dispatch_policy(&job.step.project, &job.step.source_projects)
                .as_ref()
                != Some(policy)
        {
            return false;
        }
        card::launch(
            job,
            &self.agent,
            self.custom.as_deref(),
            self.no_config,
            policy,
            model,
        )
        .is_some()
    }

    async fn report_site(&self, alias: &str) -> bool {
        let Some((path, link)) = self.allowed.get(alias) else {
            return false;
        };
        kiana_session::personal_home::portfolio::report_site(&self.root, path, link)
            .await
            .is_ok()
    }

    async fn project_reply(&self, id: &str, alias: &str) -> Option<ProjectReply> {
        let (path, link) = self.allowed.get(alias)?;
        if &project_link(&self.root, path).ok()? != link {
            return None;
        }
        let mut command = project_process(
            path,
            &std::env::current_exe().ok()?,
            &self.agent,
            self.custom.as_deref(),
            self.no_config,
            true,
        );
        command.args(["work", "result", id]);
        let reply: ProjectReply = read_local(command, 24 * 1024).await?;
        (reply.id == id && reply.project == alias && &project_link(&self.root, path).ok()? == link)
            .then_some(reply)
    }

    fn review(&self, ids: &[String]) -> Option<Vec<BatchStep>> {
        Some(self.plan(ids)?.into_iter().map(|job| job.step).collect())
    }

    async fn question(&self, id: &str, alias: &str) -> Option<ProjectQuestion> {
        let q: ProjectQuestion = read_local(self.decision_process(id, alias, true)?, 8192).await?;
        (q.project == alias
            && q.id == id
            && q.key.len() == 24
            && q.key.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(q)
    }

    async fn answer(&self, id: &str, alias: &str, key: &str, answer: &str) -> bool {
        let Some(mut command) = self.decision_process(id, alias, false) else {
            return false;
        };
        detach(&mut command);
        let Ok(mut child) = command
            .args(["--reply-stdin", key])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let Some(mut pipe) = child.stdin.take() else {
            return false;
        };
        if pipe.write_all(answer.as_bytes()).await.is_err() {
            return false;
        }
        drop(pipe);
        if !child.wait().await.is_ok_and(|status| status.success()) {
            return false;
        }
        inspect(&self.root).is_ok_and(|view| {
            view["tickets"].as_array().is_some_and(|rows| {
                rows.iter().any(|t| {
                    t["id"] == id
                        && t["project"] == alias
                        && t["state"] == "accepted"
                        && t["outdated"] != true
                })
            })
        })
    }

    async fn execute(&self, ids: &[String], plan: &[BatchStep]) -> bool {
        let Some(jobs) = self.plan(ids) else {
            return false;
        };
        if jobs.iter().map(|job| &job.step).ne(plan.iter()) {
            return false;
        }
        let Ok(results) = run_reviewed(
            &jobs,
            &self.agent,
            self.custom.as_deref(),
            self.no_config,
            false,
            true,
            &self.root,
        )
        .await
        else {
            return false;
        };
        let Ok(snapshot) = inspect(&self.root) else {
            return false;
        };
        report(&jobs, results, &snapshot, false, false).1 == 0
    }
}
