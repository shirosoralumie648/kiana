//! Keep the original skill prefix fixed. Omitted descriptions travel only
//! through one explicitly requested, read-only tool response per user turn.
use std::sync::Weak;

use kiana_resources::skills::tool::lookup::{SkillAccess, create_session_skill_tool};
use kiana_resources::skills::{
    OmittedSkillIndex, SkillMatch, build_skill_index, skill_visible_for_model_in,
};

use super::*;

#[derive(Default)]
pub(super) struct Lookup {
    index: OmittedSkillIndex,
    last_turn: Option<(String, String)>,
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
        let definitions = lock(&self.skill_definitions);
        if definitions.is_empty() {
            lock(&self.skill_lookup).index = OmittedSkillIndex::default();
            return None;
        }
        let mut index = build_skill_index(
            &definitions,
            reader,
            skill_index_budget_chars(window),
            &touched,
            Some(Path::new(&self.cwd)),
            |d| d.is_bundled() || allowed(Path::new(d.file_path())),
        );
        let prompt = std::mem::take(&mut index.prompt);
        lock(&self.skill_lookup).index = index;
        Some(prompt)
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
        let definitions = lock(&self.skill_definitions);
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
            filter,
        ))
    }
}

impl SkillAccess for SessionAccess {
    fn can_invoke(&self, definition: &SkillDefinition) -> bool {
        let Some(core) = self.core.upgrade() else {
            return false;
        };
        !definition.skill.disable_model_invocation
            && skill_visible_for_model_in(
                definition,
                &core.skill_touched(),
                Some(Path::new(&core.cwd)),
            )
            && core.skill_filter()(definition)
            && lock(&core.skill_definitions)
                .iter()
                .any(|d| d == definition)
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
