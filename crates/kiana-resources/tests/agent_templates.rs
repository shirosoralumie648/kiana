use std::fs;
use std::path::Path;

use kiana_resources::agents::{
    AgentTemplateParseError, AgentTemplateSource, load_agent_templates, parse_agent_template,
};
use tempfile::tempdir;

fn put(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn reads_the_four_project_templates_and_claude_yaml() {
    let workspace = tempdir().unwrap();
    let root = workspace.path();
    for (id, markdown) in [
        ("builder", include_str!("../../../.kiana/agents/builder.md")),
        (
            "reviewer",
            include_str!("../../../.kiana/agents/reviewer.md"),
        ),
        ("scout", include_str!("../../../.kiana/agents/scout.md")),
        (
            "verifier",
            include_str!("../../../.kiana/agents/verifier.md"),
        ),
    ] {
        put(root, &format!(".kiana/agents/{id}.md"), markdown);
    }
    put(
        root,
        ".claude/agents/compat.md",
        "\u{feff}---\r\nname: compat\r\ndescription: >-\r\n  Explore\r\n  the code.\r\ntools: Read, Grep\r\n---\r\nReport findings.\r\n\r\n---\r\nInclude receipts.\r\n",
    );

    let catalog = load_agent_templates(root, true);
    assert!(catalog.diagnostics.is_empty(), "{:?}", catalog.diagnostics);
    assert_eq!(
        catalog
            .iter()
            .map(|template| template.id.as_str())
            .collect::<Vec<_>>(),
        ["builder", "compat", "reviewer", "scout", "verifier"]
    );
    let builder = catalog.get("builder").unwrap();
    assert_eq!(builder.source, AgentTemplateSource::Kiana);
    assert_eq!(builder.frontmatter["isolation"], "worktree");
    assert_eq!(builder.frontmatter["tools"][0], "read");
    assert!(builder.body.contains("**Version Anchor**"));
    let compat = catalog.get("compat").unwrap();
    assert_eq!(compat.source, AgentTemplateSource::Claude);
    assert_eq!(compat.frontmatter["description"], "Explore the code.");
    assert_eq!(compat.frontmatter["tools"], "Read, Grep");
    assert_eq!(compat.body, "Report findings.\n\n---\nInclude receipts.");
}

#[test]
fn reload_observes_add_edit_delete_and_trust_changes() {
    let workspace = tempdir().unwrap();
    let root = workspace.path();
    assert_eq!(load_agent_templates(root, true).iter().count(), 0);
    put(
        root,
        ".claude/agents/scout.md",
        "---\nname: scout\n---\nCompatibility scout",
    );
    put(
        root,
        ".kiana/agents/scout.md",
        "---\nid: scout\n---\nNative scout",
    );
    let first = load_agent_templates(root, true);
    assert_eq!(first.get("scout").unwrap().body, "Native scout");

    put(
        root,
        ".kiana/agents/scout.md",
        "---\nid: scout\n---\nEdited scout",
    );
    put(root, ".kiana/agents/new.md", "---\nid: new\n---\nNew agent");
    let edited = load_agent_templates(root, true);
    assert_eq!(edited.get("scout").unwrap().body, "Edited scout");
    assert!(edited.get("new").is_some());
    assert_eq!(first.get("scout").unwrap().body, "Native scout");

    fs::remove_file(root.join(".kiana/agents/scout.md")).unwrap();
    let downgraded = load_agent_templates(root, false);
    assert_eq!(downgraded.iter().count(), 0);
    assert!(downgraded.diagnostics.is_empty());
    assert_eq!(
        load_agent_templates(root, true).get("scout").unwrap().body,
        "Compatibility scout"
    );
}

#[test]
fn malformed_and_duplicate_files_do_not_hide_valid_peers() {
    let workspace = tempdir().unwrap();
    let root = workspace.path();
    put(root, ".kiana/agents/a.md", "---\nid: worker\n---\nFirst");
    put(
        root,
        ".kiana/agents/b.md",
        "---\nid: worker\n---\nDuplicate",
    );
    put(
        root,
        ".kiana/agents/broken.md",
        "---\nid: [missing\n---\nBody",
    );
    put(root, ".kiana/agents/ignore.txt", "ignored");
    let catalog = load_agent_templates(root, true);
    assert_eq!(catalog.iter().count(), 1);
    assert_eq!(catalog.get("worker").unwrap().body, "First");
    assert_eq!(catalog.diagnostics.len(), 2);
    assert!(catalog.diagnostics[0].message.contains("Duplicate agent"));
    assert!(
        catalog.diagnostics[1]
            .path
            .as_deref()
            .unwrap()
            .ends_with("broken.md")
    );
}

#[test]
fn parser_requires_frontmatter_delimiters_id_and_instructions() {
    let parse = |text| parse_agent_template(AgentTemplateSource::Kiana, Path::new("x.md"), text);
    assert!(matches!(
        parse("Instructions only"),
        Err(AgentTemplateParseError::MissingFrontmatter)
    ));
    assert!(matches!(
        parse("---\nid: scout\n---oops\nInstructions"),
        Err(AgentTemplateParseError::UnterminatedFrontmatter)
    ));
    assert!(matches!(
        parse("---\nid: ../scout\n---\nInstructions"),
        Err(AgentTemplateParseError::InvalidId { field: "id" })
    ));
    assert!(matches!(
        parse("---\nid: scout\n---\n"),
        Err(AgentTemplateParseError::EmptyBody)
    ));
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_leaving_the_workspace_or_template_directory() {
    use std::os::unix::fs::symlink;

    let workspace = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let root = workspace.path();
    put(
        outside.path(),
        "out.md",
        "---\nname: outside\n---\nExternal content",
    );
    put(
        root,
        ".kiana/agents/local.md",
        "---\nid: local\n---\nLocal content",
    );
    put(
        root,
        "other.md",
        "---\nid: other\n---\nOutside the agent directory",
    );
    symlink(root.join("other.md"), root.join(".kiana/agents/link.md")).unwrap();
    fs::create_dir(root.join(".claude")).unwrap();
    symlink(outside.path(), root.join(".claude/agents")).unwrap();

    let catalog = load_agent_templates(root, true);
    assert_eq!(catalog.iter().count(), 1);
    assert!(catalog.get("local").is_some());
    assert_eq!(catalog.diagnostics.len(), 2);
    assert!(
        catalog
            .diagnostics
            .iter()
            .all(|diag| diag.message.contains("outside its authorized directory"))
    );
}
