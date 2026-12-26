//! Keep the original skill prefix fixed. Omitted descriptions travel only
//! through one explicitly requested, read-only tool response per user turn.
use std::sync::Weak;

use kiana_resources::skills::tool::lookup::{SkillAccess, create_session_skill_tool};
use kiana_resources::skills::{
    OmittedSkillIndex, SkillDependencyContext, SkillFileSnapshot, SkillMatch,
    build_skill_index_with_missing, command_in_path, detect_mcp_servers, skill_definition_hash,
    skill_file_snapshot, skill_visible_for_model_in,
};

use super::*;

/// 会话开始时加载的技能内容基线；用于发现会话中途磁盘文件被改动。
#[derive(Clone)]
struct SkillBaseline {
    name: String,
    location: String,
    version: Option<String>,
    hash: String,
}

#[derive(Default)]
pub(super) struct Lookup {
    index: OmittedSkillIndex,
    last_turn: Option<(String, String)>,
    baselines: Vec<SkillBaseline>,
    /// 已提醒过的 (技能名, 位置, 磁盘哈希)，同一内容只提醒一次。
    notified: Vec<(String, String, String)>,
    /// 提醒结果按 (session id, 最近用户消息 id) 缓存，同一轮多次构建提示词保持一致。
    reminder_turn: Option<(String, Option<String>)>,
    reminder_text: String,
}

fn dependency_context_from(
    tool_names: &[String],
    definitions: &[SkillDefinition],
) -> SkillDependencyContext {
    let mut commands = Vec::new();
    for definition in definitions {
        for command in &definition.metadata.requires.commands {
            if !commands.iter().any(|item| item == command) && command_in_path(command) {
                commands.push(command.clone());
            }
        }
    }
    SkillDependencyContext {
        mcp_servers: detect_mcp_servers(tool_names.iter().map(String::as_str)),
        commands,
        tools: tool_names.to_vec(),
    }
}

fn collect_skill_snapshots(
    definitions: &[SkillDefinition],
    filter: &impl Fn(&SkillDefinition) -> bool,
    cwd: &str,
) -> Vec<(String, String, SkillFileSnapshot)> {
    let mut snapshots = Vec::new();
    for definition in definitions {
        if definition.is_bundled() || !filter(definition) {
            continue;
        }
        let path = Path::new(cwd).join(definition.file_path());
        if let Some(snapshot) = skill_file_snapshot(&path) {
            snapshots.push((
                definition.skill.name.clone(),
                definition.skill.file_path.clone(),
                snapshot,
            ));
        }
    }
    snapshots
}

fn update_skill_reminders(
    lookup: &mut Lookup,
    definitions: &[SkillDefinition],
    snapshots: &[(String, String, SkillFileSnapshot)],
) -> String {
    // 把基线同步到会话当前加载的定义：/reload 更新定义后不算“中途被改”。
    for definition in definitions {
        let hash = skill_definition_hash(definition);
        let name = definition.skill.name.clone();
        let location = definition.skill.file_path.clone();
        if let Some(index) = lookup
            .baselines
            .iter()
            .position(|baseline| baseline.name == name && baseline.location == location)
        {
            let changed = lookup.baselines[index].hash != hash
                || lookup.baselines[index].version != definition.metadata.version;
            if changed {
                lookup.baselines[index].hash = hash;
                lookup.baselines[index].version = definition.metadata.version.clone();
                lookup
                    .notified
                    .retain(|(n, l, _)| !(n == &name && l == &location));
            }
        } else {
            lookup.baselines.push(SkillBaseline {
                name,
                location,
                version: definition.metadata.version.clone(),
                hash,
            });
        }
    }
    lookup.baselines.retain(|baseline| {
        definitions.iter().any(|definition| {
            definition.skill.name == baseline.name
                && definition.skill.file_path == baseline.location
        })
    });
    let baseline_keys: Vec<(String, String)> = lookup
        .baselines
        .iter()
        .map(|baseline| (baseline.name.clone(), baseline.location.clone()))
        .collect();

    let mut notices = Vec::new();
    for (name, location, snapshot) in snapshots {
        let Some(baseline) = lookup
            .baselines
            .iter()
            .find(|baseline| &baseline.name == name && &baseline.location == location)
        else {
            continue;
        };
        let baseline_version = baseline.version.clone();
        let baseline_hash = baseline.hash.clone();
        if snapshot.hash == baseline_hash {
            lookup
                .notified
                .retain(|(n, l, _)| !(n == name && l == location));
            continue;
        }
        let already = lookup
            .notified
            .iter()
            .any(|(n, l, h)| n == name && l == location && h == &snapshot.hash);
        if already {
            continue;
        }
        lookup
            .notified
            .retain(|(n, l, _)| !(n == name && l == location));
        lookup
            .notified
            .push((name.clone(), location.clone(), snapshot.hash.clone()));
        notices.push((
            name.clone(),
            location.clone(),
            baseline_version,
            snapshot.version.clone(),
            baseline_hash,
            snapshot.hash.clone(),
        ));
    }
    lookup.notified.retain(|(name, location, _)| {
        baseline_keys
            .iter()
            .any(|(n, l)| n == name && l == location)
    });

    if notices.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "<skill_change_reminders>\n以下技能文件在会话中途发生了变化；当前会话仍按开始时加载的内容执行：\n",
    );
    for (name, location, session_version, disk_version, session_hash, disk_hash) in notices {
        let session_version = session_version
            .map(|version| format!("v{version}"))
            .unwrap_or_else(|| "未写版本".to_string());
        let disk_version = disk_version
            .map(|version| format!("v{version}"))
            .unwrap_or_else(|| "未写版本".to_string());
        text.push_str(&format!(
            "- {name} ({location}): 会话版本 {session_version} ({})，磁盘版本 {disk_version} ({})\n",
            &session_hash[..8.min(session_hash.len())],
            &disk_hash[..8.min(disk_hash.len())]
        ));
    }
    text.push_str("</skill_change_reminders>");
    text
}

struct SessionAccess {
    core: Weak<Core>,
    enabled: bool,
}

impl Core {
    pub(super) fn scoped_skill_tool(&self, tool: Arc<SkillTool>) -> ToolDefinition {
        let enabled = std::env::var("KIANA_SKILL_LOOKUP").as_deref() != Ok("off");
        let access = Arc::new(SessionAccess {
            core: lock(&self.self_ref).clone(),
            enabled,
        });
        create_session_skill_tool(tool, access, enabled)
    }

    fn skill_touched(&self) -> Vec<PathBuf> {
        lock(&self.touched_paths).iter().cloned().collect()
    }

    fn skill_tool_names(&self) -> Vec<String> {
        let mut names: Vec<String> = lock(&self.tool_definitions).keys().cloned().collect();
        for name in lock(&self.base_tool_definitions).keys() {
            if !names.iter().any(|existing| existing == name) {
                names.push(name.clone());
            }
        }
        names
    }

    /// Metadata may itself be private. Recheck the loaded path and its
    /// current target without reading any skill body during discovery.
    fn skill_filter(&self) -> impl Fn(&SkillDefinition) -> bool {
        let can_read = self.read_path_filter(true);
        let cwd = PathBuf::from(&self.cwd);
        move |definition| {
            if definition.is_bundled() {
                return true;
            }
            let path = cwd.join(definition.file_path());
            can_read(&path)
                && path
                    .canonicalize()
                    .is_ok_and(|real| (real == path || can_read(&real)) && real.is_file())
        }
    }

    /// A present but empty prompt suppresses fallback to the unfiltered list.
    pub(super) fn skill_prompt_section(&self, reader: SkillReader) -> Option<String> {
        let window = self.current_model().and_then(|m| m.context_window);
        let touched = self.skill_touched();
        // Preserve the existing resource listing when an individual
        // file read would ask. A new lookup and loading the actual body
        // independently require permission at execution time.
        let allowed = self.read_path_filter(false);
        let filter = self.skill_filter();
        let tool_names = self.skill_tool_names();
        let turn_key = self.with_session(|session| {
            (
                session.get_session_id().to_owned(),
                session.last_user_entry_id().map(str::to_owned),
            )
        });
        let definitions = lock(&self.skill_definitions);
        if definitions.is_empty() {
            let mut lookup = lock(&self.skill_lookup);
            lookup.index = OmittedSkillIndex::default();
            lookup.reminder_turn = None;
            lookup.reminder_text.clear();
            return None;
        }
        let dependency_context = dependency_context_from(&tool_names, &definitions);
        let mut index = build_skill_index_with_missing(
            &definitions,
            reader,
            skill_index_budget_chars(window),
            &touched,
            Some(Path::new(&self.cwd)),
            |d| d.is_bundled() || allowed(Path::new(d.file_path())),
            |d| dependency_context.missing(&d.metadata.requires),
        );
        let prompt = std::mem::take(&mut index.prompt);
        let cached_reminder = {
            let mut lookup = lock(&self.skill_lookup);
            lookup.index = index;
            if lookup.reminder_turn.as_ref() == Some(&turn_key) {
                Some(lookup.reminder_text.clone())
            } else {
                None
            }
        };
        let reminder = match cached_reminder {
            Some(text) => text,
            None => {
                let snapshots = collect_skill_snapshots(&definitions, &filter, &self.cwd);
                let mut lookup = lock(&self.skill_lookup);
                if lookup.reminder_turn.as_ref() == Some(&turn_key) {
                    lookup.reminder_text.clone()
                } else {
                    let text = update_skill_reminders(&mut lookup, &definitions, &snapshots);
                    lookup.reminder_turn = Some(turn_key);
                    lookup.reminder_text = text.clone();
                    text
                }
            }
        };
        if reminder.is_empty() {
            Some(prompt)
        } else if prompt.is_empty() {
            Some(reminder)
        } else {
            Some(format!("{prompt}\n{reminder}"))
        }
    }

    fn omitted_skills(&self, query: &str) -> Result<Vec<SkillMatch>, String> {
        let turn = self
            .with_session(|s| {
                Some((
                    s.get_session_id().to_owned(),
                    s.last_user_entry_id()?.to_owned(),
                ))
            })
            .ok_or("Skill lookup requires an active user turn")?;
        let touched = self.skill_touched();
        let filter = self.skill_filter();
        let tool_names = self.skill_tool_names();
        let definitions = lock(&self.skill_definitions);
        let dependency_context = dependency_context_from(&tool_names, &definitions);
        let mut lookup = lock(&self.skill_lookup);
        if lookup.last_turn.as_ref() == Some(&turn) {
            return Err("Skill lookup was already used on this turn".to_owned());
        }
        lookup.last_turn = Some(turn);
        Ok(lookup.index.search(
            &definitions,
            query,
            &touched,
            Some(Path::new(&self.cwd)),
            |definition| {
                filter(definition)
                    && dependency_context
                        .missing(&definition.metadata.requires)
                        .is_empty()
            },
        ))
    }
}

impl SkillAccess for SessionAccess {
    fn can_invoke(&self, definition: &SkillDefinition) -> bool {
        let Some(core) = self.core.upgrade() else {
            return false;
        };
        if definition.skill.disable_model_invocation
            || !skill_visible_for_model_in(
                definition,
                &core.skill_touched(),
                Some(Path::new(&core.cwd)),
            )
            || !core.skill_filter()(definition)
        {
            return false;
        }
        let tool_names = core.skill_tool_names();
        let definitions = lock(&core.skill_definitions);
        if !definitions.iter().any(|d| d == definition) {
            return false;
        }
        let dependency_context = dependency_context_from(&tool_names, &definitions);
        dependency_context
            .missing(&definition.metadata.requires)
            .is_empty()
    }

    fn search(&self, query: &str) -> Result<Vec<SkillMatch>, String> {
        if !self.enabled {
            return Err("Skill lookup is disabled".into());
        }
        self.core
            .upgrade()
            .ok_or("Session has ended")?
            .omitted_skills(query)
    }
}
