use super::*;

fn venv(directory: &Path) -> PathBuf {
    let root = directory.join(".venv");
    let bin = root.join(if cfg!(windows) { "Scripts" } else { "bin" });
    fs::create_dir_all(&bin).unwrap();
    fs::write(root.join("pyvenv.cfg"), b"home = test").unwrap();
    fs::write(
        bin.join(if cfg!(windows) {
            "python.exe"
        } else {
            "python"
        }),
        b"fixture",
    )
    .unwrap();
    root.canonicalize().unwrap()
}

fn install(directory: &Path, version: &str) -> PathBuf {
    let root = directory.join(version);
    let bin = if cfg!(windows) {
        root
    } else {
        root.join("bin")
    };
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        bin.join(if cfg!(windows) { "node.exe" } else { "node" }),
        b"fixture",
    )
    .unwrap();
    bin.canonicalize().unwrap()
}

#[test]
fn resolves_nested_python_and_node_independently() {
    let project = tempfile::tempdir().unwrap();
    let installations = tempfile::tempdir().unwrap();
    let nvm = installations.path();
    install(nvm, "v18.9.0");
    let selected = install(nvm, "v18.20.4");
    install(nvm, "v22.0.0");
    let nvm = nvm.canonicalize().unwrap();

    let api = project.path().join("api");
    let tests = api.join("tests");
    let frontend = project.path().join("frontend");
    fs::create_dir_all(&tests).unwrap();
    fs::create_dir_all(&frontend).unwrap();
    let api_venv = venv(&api);
    let frontend_venv = venv(&frontend);
    fs::write(project.path().join(".nvmrc"), "18 # required\n").unwrap();
    fs::write(frontend.join(".nvmrc"), "v22.0.0\n").unwrap();

    let api = ProjectEnvironment::from_paths(project.path(), &tests, Some(&nvm));
    assert_eq!(api.python.unwrap().root, api_venv);
    assert_eq!(
        api.node,
        Some(NodeEnvironment::Installed {
            version: "v18.20.4".into(),
            bin: selected
        })
    );
    let frontend = ProjectEnvironment::from_paths(project.path(), &frontend, Some(&nvm));
    assert_eq!(frontend.python.unwrap().root, frontend_venv);
    assert!(
        matches!(frontend.node, Some(NodeEnvironment::Installed { version, .. }) if version == "v22.0.0")
    );
}

#[test]
fn missing_or_invalid_child_declaration_never_uses_parent_version() {
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("nested");
    fs::create_dir(&child).unwrap();
    fs::write(root.path().join(".nvmrc"), "22").unwrap();
    let marker = child.join(".nvmrc");
    fs::write(&marker, "18.17").unwrap();
    assert_eq!(
        ProjectEnvironment::from_paths(root.path(), &child, None).node,
        Some(NodeEnvironment::Unavailable {
            requested: "18.17".into()
        })
    );
    fs::write(&marker, "18.17\n../../elsewhere").unwrap();
    assert_eq!(
        ProjectEnvironment::from_paths(root.path(), &child, None).node,
        Some(NodeEnvironment::UnsupportedDeclaration)
    );
    fs::write(&marker, "0".repeat(2048)).unwrap();
    assert_eq!(
        ProjectEnvironment::from_paths(root.path(), &child, None).node,
        Some(NodeEnvironment::UnsupportedDeclaration)
    );
}

#[test]
fn untrusted_and_foreign_cwds_do_not_get_environment() {
    let workspace = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    venv(workspace.path());
    fs::write(workspace.path().join(".nvmrc"), "22").unwrap();
    fs::write(workspace.path().join(".env"), "UNRELATED=private").unwrap();
    assert_eq!(
        ProjectEnvironment::resolve(workspace.path(), workspace.path(), false),
        ProjectEnvironment::default()
    );
    assert_eq!(
        ProjectEnvironment::from_paths(workspace.path(), other.path(), None),
        ProjectEnvironment::default()
    );
}

#[cfg(unix)]
#[test]
fn ignores_external_venv_and_nvmrc_links() {
    use std::os::unix::fs::symlink;
    let project = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    symlink(venv(other.path()), project.path().join(".venv")).unwrap();
    let config = other.path().join(".nvmrc");
    fs::write(&config, "18").unwrap();
    symlink(config, project.path().join(".nvmrc")).unwrap();
    let environment = ProjectEnvironment::from_paths(project.path(), project.path(), None);
    assert!(environment.python.is_none());
    assert_eq!(
        environment.node,
        Some(NodeEnvironment::UnsupportedDeclaration)
    );
}
