use super::*;

fn current_skills(skills: &str) -> LayeredSystemPrompt {
    LayeredSystemPrompt {
        content: String::new(),
        sections: [("skills".to_string(), skills.to_string())]
            .into_iter()
            .collect(),
        section_estimates: Vec::new(),
    }
}

#[test]
fn skill_file_reminder_survives_an_index_change() {
    let mut snapshot = PromptSnapshot {
        schema_version: SCHEMA_VERSION,
        revision: 1,
        sections: Vec::new(),
        tool_names: Vec::new(),
        git_status: None,
        instructions: Vec::new(),
        skills_section: Some("old index".into()),
        pending_instructions: Vec::new(),
        unavailable_instructions: Vec::new(),
    };
    let reminder = "<skill_change_reminders>changed</skill_change_reminders>";
    let mut notes = Vec::new();
    let current = current_skills(&format!("new index\n{reminder}"));

    assert!(update_skills_note(&mut snapshot, &current, &mut notes));
    assert_eq!(snapshot.skills_section.as_deref(), Some("new index"));
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().any(|note| note == reminder));
    assert!(notes.iter().any(|note| note.contains("new index")));

    notes.clear();
    assert!(!update_skills_note(&mut snapshot, &current, &mut notes));
    assert_eq!(notes, vec![reminder]);

    notes.clear();
    assert!(!update_skills_note(
        &mut snapshot,
        &current_skills("new index"),
        &mut notes
    ));
    assert!(notes.is_empty());
}

#[test]
fn wrapped_skill_reminder_keeps_the_index_and_closing_tag() {
    let base =
        "<skills>\n<available_skills>\n<skill>example</skill>\n</available_skills>\n</skills>";
    let reminder = "<skill_change_reminders>changed</skill_change_reminders>";
    let current = base.replace("\n</skills>", &format!("\n{reminder}\n</skills>"));
    assert_eq!(
        split_skill_reminder(Some(&current)),
        (base.into(), Some(reminder.into()))
    );
    let mut snapshot = PromptSnapshot {
        schema_version: SCHEMA_VERSION,
        revision: 1,
        sections: Vec::new(),
        tool_names: Vec::new(),
        git_status: None,
        instructions: Vec::new(),
        skills_section: Some(base.into()),
        pending_instructions: Vec::new(),
        unavailable_instructions: Vec::new(),
    };
    let mut notes = Vec::new();
    assert!(!update_skills_note(
        &mut snapshot,
        &current_skills(&current),
        &mut notes
    ));
    assert_eq!(notes, vec![reminder]);
    assert_eq!(snapshot.skills_section.as_deref(), Some(base));
    notes.clear();
    assert!(!update_skills_note(
        &mut snapshot,
        &current_skills(base),
        &mut notes
    ));
    assert!(notes.is_empty());
}

#[test]
fn incomplete_skill_reminder_does_not_discard_the_section_tail() {
    let text = "<skills>\nindex\n<skill_change_reminders>incomplete\n</skills>";
    assert_eq!(split_skill_reminder(Some(text)), (text.into(), None));
}
