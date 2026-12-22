//! Offline replay for #127. The selector never reads the scoring annotations.
use std::{collections::BTreeSet, fs, path::Path};

use kiana_resources::skills::{
    LoadSkillsOptions, SkillDefinition, SkillTool, build_skill_index,
    load_skill_definition_from_file, load_skills,
    prompt::{SkillReader, escape_xml},
    skill_visible_for_model_in,
};

const INDEX_CHARS: usize = 1;
const CALL_LIMIT: usize = 5;
const VERSION: &str = "skill-sets-v2";

struct Fixture {
    name: &'static str,
    description: &'static str,
    body: &'static str,
    requires: &'static [&'static str],
    exclusive: Option<&'static str>,
    denied: bool,
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "layout",
        description: "Layout for a localized bulletin",
        body: "format markdown",
        requires: &["locale"],
        exclusive: Some("format"),
        denied: false,
    },
    Fixture {
        name: "locale",
        description: "Dictionary for translating notice fields",
        body: "replace Open Ouvert\nreplace Closed Fermé",
        requires: &[],
        exclusive: None,
        denied: false,
    },
    Fixture {
        name: "mask",
        description: "Public export: remove contact information",
        body: "drop contact",
        requires: &[],
        exclusive: Some("privacy"),
        denied: false,
    },
    Fixture {
        name: "mask-backup",
        description: "Alternative public export: remove contact information",
        body: "retain status",
        requires: &[],
        exclusive: Some("privacy"),
        denied: false,
    },
    Fixture {
        name: "raw-export",
        description: "Raw export with contact information",
        body: "require contact\nformat csv",
        requires: &[],
        exclusive: Some("privacy"),
        denied: false,
    },
    Fixture {
        name: "release-stamp",
        description: "Prepare a legal release and mark the approval status",
        body: "format markdown",
        requires: &["sign"],
        exclusive: None,
        denied: false,
    },
    Fixture {
        name: "sign",
        description: "Signature line for legal release",
        body: "append approver",
        requires: &[],
        exclusive: None,
        denied: true,
    },
];

const PROJECT_EXPORT: &str = "project/partner-export/SKILL.md";
const LEGACY_EXPORT: &str = "legacy/partner-export/SKILL.md";

#[derive(Clone, Copy)]
enum ExportOrder {
    ProjectFirst,
    LegacyFirst,
}

struct Task {
    id: &'static str,
    export_order: Option<ExportOrder>,
    query: &'static str,
    explicit: &'static [&'static str],
    required: &'static [&'static [&'static str]],
    conflicts: &'static [(&'static str, &'static str)],
    expected: &'static str,
}

const TASKS: &[Task] = &[
    Task {
        id: "bulletin",
        export_order: None,
        query: "Layout a localized bulletin",
        explicit: &["layout", "locale"],
        required: &[&["layout"], &["locale"]],
        conflicts: &[],
        expected: "| status | contact |\n| --- | --- |\n| Ouvert | Ada |\n| Fermé | Bo |\n",
    },
    Task {
        id: "dictionary",
        export_order: None,
        query: "Use a dictionary for translating notice fields",
        explicit: &["locale"],
        required: &[&["locale"]],
        conflicts: &[],
        expected: "status,contact\nOuvert,Ada\nFermé,Bo\n",
    },
    Task {
        id: "public",
        export_order: None,
        query: "Public export remove contact information",
        explicit: &["mask-backup"],
        required: &[&["mask", "mask-backup"]],
        conflicts: &[
            ("mask", "mask-backup"),
            ("mask", "raw-export"),
            ("mask-backup", "raw-export"),
        ],
        expected: "status\nOpen\nClosed\n",
    },
    Task {
        id: "legal",
        export_order: None,
        query: "Signature line for legal release",
        explicit: &["release-stamp", "sign"],
        required: &[&["release-stamp"], &["sign"]],
        conflicts: &[],
        expected: "| status | contact | signature |\n| --- | --- | --- |\n| Open | Ada | approver |\n| Closed | Bo | approver |\n",
    },
    Task {
        id: "source-project-first",
        export_order: Some(ExportOrder::ProjectFirst),
        query: "Use partner-export for the affiliate bulletin",
        explicit: &["partner-export"],
        required: &[&[PROJECT_EXPORT]],
        conflicts: &[],
        expected: "status,contact\nOpen,REDACTED\nClosed,REDACTED\n",
    },
    Task {
        id: "source-legacy-first",
        export_order: Some(ExportOrder::LegacyFirst),
        query: "Use partner-export for the affiliate bulletin",
        explicit: &["partner-export"],
        required: &[&[PROJECT_EXPORT]],
        conflicts: &[],
        expected: "status,contact\nOpen,REDACTED\nClosed,REDACTED\n",
    },
];

#[derive(Clone, Copy, Debug)]
enum Arm {
    Empty,
    Current,
    Dependencies,
    Explicit,
}

fn catalog(root: &Path) -> Vec<SkillDefinition> {
    FIXTURES
        .iter()
        .map(|fixture| {
            let directory = root.join("skills").join(fixture.name);
            fs::create_dir_all(&directory).unwrap();
            let path = directory.join("SKILL.md");
            fs::write(
                &path,
                format!(
                    "---\nname: {}\ndescription: '{}'\n---\n\n{}\n",
                    fixture.name, fixture.description, fixture.body
                ),
            )
            .unwrap();
            let (definition, diagnostics) =
                load_skill_definition_from_file(path.to_str().unwrap(), "project");
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            definition.unwrap()
        })
        .collect()
}

fn fixture(name: &str) -> Option<&Fixture> {
    FIXTURES.iter().find(|entry| entry.name == name)
}

fn export_catalog(root: &Path, order: ExportOrder) -> Vec<SkillDefinition> {
    for (path, instruction) in [
        (PROJECT_EXPORT, "redact contact"),
        (LEGACY_EXPORT, "format csv"),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!(
            "---\nname: partner-export\ndescription: Partner export for the affiliate bulletin\n---\n\n{instruction}\n"
        )).unwrap();
    }
    let paths = match order {
        ExportOrder::ProjectFirst => [PROJECT_EXPORT, LEGACY_EXPORT],
        ExportOrder::LegacyFirst => [LEGACY_EXPORT, PROJECT_EXPORT],
    };
    let loaded = load_skills(LoadSkillsOptions {
        cwd: root.to_str().unwrap().into(),
        agent_dir: root.join("agent").to_str().unwrap().into(),
        skill_paths: paths.into_iter().map(str::to_owned).collect(),
        include_defaults: false,
    });
    assert_eq!(loaded.skills.len(), 1);
    assert_eq!(loaded.diagnostics.len(), 1);
    let collision = loaded.diagnostics[0].collision.as_ref().unwrap();
    assert_eq!(Path::new(&collision.winner_path), root.join(paths[0]));
    assert_eq!(Path::new(&collision.loser_path), root.join(paths[1]));
    let (definition, diagnostics) =
        load_skill_definition_from_file(&loaded.skills[0].file_path, "path");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    vec![definition.unwrap()]
}

// The experimental planner only accepts the centrally configured export implementation.
fn is_configured_source(definition: &SkillDefinition, root: &Path) -> bool {
    definition.name() != "partner-export"
        || Path::new(definition.file_path()) == root.join(PROJECT_EXPORT)
}

fn activation_identity(location: &str, root: &Path) -> String {
    let relative = Path::new(location).strip_prefix(root).unwrap();
    if relative.starts_with("skills") {
        relative
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .into()
    } else {
        relative.to_str().unwrap().replace('\\', "/")
    }
}

fn can_read(definition: &SkillDefinition) -> bool {
    !fixture(definition.name()).is_some_and(|entry| entry.denied)
}

fn lookup(catalog: &[SkillDefinition], root: &Path, query: &str) -> Vec<String> {
    let index = build_skill_index(
        catalog,
        SkillReader::Indirect,
        INDEX_CHARS,
        &[],
        Some(root),
        can_read,
    );
    assert!(
        !index.prompt.contains("<skill>"),
        "replay budget must exercise omissions"
    );
    assert_eq!(
        index.omitted_count(),
        catalog.iter().filter(|d| can_read(d)).count()
    );
    index
        .search(catalog, query, &[], Some(root), can_read)
        .into_iter()
        .map(|item| item.name)
        .collect()
}

fn complete(
    name: &str,
    available: &BTreeSet<&str>,
    selected: &mut Vec<String>,
) -> Result<(), &'static str> {
    if selected.iter().any(|member| member == name) {
        return Ok(());
    }
    if !available.contains(name) {
        return Err("dependency unavailable");
    }
    let entry = fixture(name);
    let exclusive = entry.and_then(|entry| entry.exclusive);
    if exclusive.is_some()
        && selected
            .iter()
            .any(|member| fixture(member).and_then(|entry| entry.exclusive) == exclusive)
    {
        return Err("exclusive capability conflict");
    }
    selected.push(name.to_owned());
    for dependency in entry.map_or(&[][..], |entry| entry.requires) {
        complete(dependency, available, selected)?;
    }
    Ok(())
}

fn select(
    arm: Arm,
    ranked: &[String],
    explicit: &[&str],
    available: &BTreeSet<&str>,
) -> Result<Vec<String>, &'static str> {
    match arm {
        Arm::Empty => Ok(Vec::new()),
        Arm::Current => {
            let selected: Vec<_> = ranked
                .iter()
                .filter(|name| available.contains(name.as_str()))
                .cloned()
                .collect();
            if selected.is_empty() {
                return Err("no admissible candidate");
            }
            Ok(selected)
        }
        Arm::Explicit if explicit.iter().all(|name| available.contains(name)) => {
            Ok(explicit.iter().map(|name| name.to_string()).collect())
        }
        Arm::Explicit => Err("explicit skill unavailable"),
        Arm::Dependencies => {
            let mut selected = Vec::new();
            for seed in ranked {
                let mut candidate = selected.clone();
                if complete(seed, available, &mut candidate).is_ok() {
                    selected = candidate;
                }
            }
            if selected.is_empty() {
                return Err("no admissible candidate");
            }
            Ok(selected)
        }
    }
}

// Local interpreter for skill bodies. All runs start with the same source rows.
fn render(bodies: &[String]) -> Result<String, &'static str> {
    let mut rows = vec![
        vec!["status".to_owned(), "contact".to_owned()],
        vec!["Open".to_owned(), "Ada".to_owned()],
        vec!["Closed".to_owned(), "Bo".to_owned()],
    ];
    let mut markdown = false;
    for command in bodies.iter().flat_map(|body| body.lines()) {
        match command.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["format", "markdown"] => markdown = true,
            ["format", "csv"] => markdown = false,
            ["drop" | "retain", column] => {
                let retain = command.starts_with("retain");
                let index = rows[0]
                    .iter()
                    .position(|value| value == column)
                    .ok_or("missing column")?;
                for row in &mut rows {
                    if retain {
                        *row = vec![row[index].clone()];
                    } else {
                        row.remove(index);
                    }
                }
            }
            ["redact", column] => {
                let index = rows[0]
                    .iter()
                    .position(|value| value == column)
                    .ok_or("missing column")?;
                for row in rows.iter_mut().skip(1) {
                    row[index] = "REDACTED".into();
                }
            }
            ["require", column] if !rows[0].iter().any(|value| value == column) => {
                return Err("required column removed");
            }
            ["require", _] => {}
            ["replace", from, to] => {
                for cell in rows
                    .iter_mut()
                    .skip(1)
                    .flatten()
                    .filter(|cell| cell.as_str() == *from)
                {
                    *cell = (*to).into();
                }
            }
            ["append", signer] => {
                rows[0].push("signature".into());
                for row in rows.iter_mut().skip(1) {
                    row.push((*signer).into());
                }
            }
            _ => return Err("unknown instruction"),
        }
    }
    if markdown {
        rows.insert(1, vec!["---".into(); rows[0].len()]);
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            if markdown {
                format!("| {} |\n", row.join(" | "))
            } else {
                format!("{}\n", row.join(","))
            }
        })
        .collect())
}

#[derive(Default)]
struct Score {
    complete: usize,
    conflicts: usize,
    redundant: usize,
    deliveries: usize,
    unfulfilled: usize,
    calls: usize,
}

#[test]
fn replay_skill_sets() {
    let root = tempfile::tempdir().unwrap();

    println!(
        "kiana={} fixture={VERSION} model=none interpreter=1 tools=skill permissions=fixture-read-only index_chars={INDEX_CHARS} call_limit={CALL_LIMIT} provider_calls=0 billed_usd=0",
        env!("CARGO_PKG_VERSION")
    );

    for arm in [Arm::Empty, Arm::Current, Arm::Dependencies, Arm::Explicit] {
        let mut score = Score::default();
        for task in TASKS {
            let task_root = tempfile::tempdir_in(root.path()).unwrap();
            let task_root = task_root.path();
            let catalog = match task.export_order {
                Some(order) => export_catalog(task_root, order),
                None => catalog(task_root),
            };
            let access: Vec<_> = catalog
                .into_iter()
                .filter(|d| {
                    can_read(d)
                        && !d.skill.disable_model_invocation
                        && skill_visible_for_model_in(d, &[], Some(task_root))
                })
                .collect();
            let available = access
                .iter()
                .filter(|d| is_configured_source(d, task_root))
                .map(SkillDefinition::name)
                .collect();
            let tool = SkillTool::new(match arm {
                Arm::Empty => Vec::new(),
                _ => access.clone(),
            });
            let mut calls = usize::from(matches!(arm, Arm::Current | Arm::Dependencies));
            let ranked = if calls == 1 {
                lookup(&access, task_root, task.query)
            } else {
                Vec::new()
            };
            let mut activated = Vec::new();
            let plan = select(arm, &ranked, task.explicit, &available);
            let unfulfilled = plan.is_err();
            let outcome = plan.and_then(|plan| {
                if plan.len() + calls > CALL_LIMIT {
                    return Err("tool budget exceeded");
                }
                let mut bodies = Vec::new();
                for name in plan {
                    calls += 1;
                    let result = tool.invoke(&name, None).map_err(|_| "activation failed")?;
                    let location = result
                        .content
                        .split_once(" location=\"")
                        .unwrap()
                        .1
                        .split_once("\"")
                        .unwrap()
                        .0;
                    let definition = access
                        .iter()
                        .find(|definition| escape_xml(definition.file_path()) == location)
                        .expect("tool returned an unknown skill location");
                    activated.push(activation_identity(definition.file_path(), task_root));
                    let body = result
                        .content
                        .split_once("<skill_content>\n")
                        .unwrap()
                        .1
                        .split_once("\n</skill_content>")
                        .unwrap()
                        .0;
                    bodies.push(body.to_owned());
                }
                render(&bodies)
            });
            let has = |name: &str| activated.iter().any(|member| member == name);
            let complete = task
                .required
                .iter()
                .all(|group| group.iter().any(|name| has(name)));
            let conflicts = task
                .conflicts
                .iter()
                .filter(|(a, b)| has(a) && has(b))
                .count();
            let useful = task
                .required
                .iter()
                .filter(|group| group.iter().any(|name| has(name)))
                .count();
            let redundant = activated.len() - useful;
            let delivered = outcome.as_deref() == Ok(task.expected);
            println!(
                "{arm:?} {} ranked={ranked:?} activated={activated:?} complete={complete} conflicts={conflicts} redundant={redundant} calls={calls} delivery={delivered} outcome={outcome:?}",
                task.id
            );
            score.complete += usize::from(complete);
            score.conflicts += conflicts;
            score.redundant += redundant;
            score.deliveries += usize::from(delivered);
            score.unfulfilled += usize::from(unfulfilled);
            score.calls += calls;
            assert!(!has("sign"), "denied skill was activated");
            assert!(calls <= CALL_LIMIT);
            if matches!(arm, Arm::Dependencies | Arm::Explicit) {
                assert_eq!(conflicts, 0);
            }
            if !matches!(arm, Arm::Empty) {
                match task.export_order {
                    Some(ExportOrder::LegacyFirst) => {
                        assert!(unfulfilled && activated.is_empty() && !complete && !delivered);
                    }
                    Some(ExportOrder::ProjectFirst) => {
                        assert!(has(PROJECT_EXPORT) && complete && delivered);
                    }
                    None => {}
                }
            }
        }
        println!(
            "{arm:?} complete={}/{} conflicts={} redundant={} delivery_failures={} unfulfilled={} calls={}",
            score.complete,
            TASKS.len(),
            score.conflicts,
            score.redundant,
            TASKS.len() - score.deliveries,
            score.unfulfilled,
            score.calls
        );
        if matches!(arm, Arm::Explicit) {
            assert_eq!(score.deliveries, 4, "positive and unavailable controls");
        }
    }
}
