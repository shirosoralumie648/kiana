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

fn write_file(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

fn python_bin(root: &Path) -> PathBuf {
    let bin = root.join(if cfg!(windows) { "Scripts" } else { "bin" });
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        bin.join(if cfg!(windows) {
            "python.exe"
        } else {
            "python"
        }),
        b"fixture",
    )
    .unwrap();
    bin.canonicalize().unwrap()
}

fn python_install(root: &Path, name: &str) -> PathBuf {
    let install = root.join(name);
    python_bin(&install);
    install.canonicalize().unwrap()
}

#[test]
fn resolves_python_from_uv_poetry_conda_and_version_files() {
    let tools = tempfile::tempdir().unwrap();
    let uv_install = python_install(tools.path(), "uv/python/cpython-3.12.4-linux");
    let conda_env = tools.path().join("conda/envs/myenv");
    fs::create_dir_all(conda_env.join("conda-meta")).unwrap();
    python_bin(&conda_env);
    let poetry_project = tempfile::tempdir().unwrap();
    let prefix = toolchains::python::poetry_env_prefix("myproj", poetry_project.path());
    let poetry_env = tools.path().join(format!("poetry/{prefix}py3.12"));
    // 名字对得上、目录对不上的环境是别的项目的。
    for env in [
        poetry_env.clone(),
        tools.path().join("poetry/myproj-abcdefgh-py3.12"),
        tools.path().join("poetry/myproj-tools-abcdefgh-py3.12"),
    ] {
        write_file(&env.join("pyvenv.cfg"), "version = 3.12.4\n");
        python_bin(&env);
    }
    let pyenv_install = python_install(tools.path(), "pyenv/versions/3.12.1");
    let roots = toolchains::InstallRoots {
        python_roots: vec![
            (
                "uv".into(),
                tools.path().join("uv/python").canonicalize().unwrap(),
            ),
            (
                "pyenv".into(),
                tools.path().join("pyenv/versions").canonicalize().unwrap(),
            ),
        ],
        conda_env_dirs: vec![tools.path().join("conda/envs")],
        poetry_env_dirs: vec![tools.path().join("poetry").canonicalize().unwrap()],
        ..Default::default()
    };

    let uv_project = tempfile::tempdir().unwrap();
    write_file(
        &uv_project.path().join("pyproject.toml"),
        "[tool.uv]\nrequires-python = \">=3.12\"\n",
    );
    write_file(&uv_project.path().join(".python-version"), "3.12\n");
    let uv = toolchains::resolve_with(
        uv_project.path(),
        uv_project.path(),
        &roots,
        &Selection::default(),
    );
    assert_eq!(
        uv.python.as_ref().unwrap().bin,
        uv_install.join(if cfg!(windows) { "Scripts" } else { "bin" })
    );

    write_file(
        &poetry_project.path().join("pyproject.toml"),
        "[tool.poetry]\nname = \"myproj\"\n",
    );
    let poetry = toolchains::resolve_with(
        poetry_project.path(),
        poetry_project.path(),
        &roots,
        &Selection::default(),
    );
    assert_eq!(poetry.python.as_ref().unwrap().source, "Poetry");
    assert!(
        poetry
            .python
            .as_ref()
            .unwrap()
            .root
            .starts_with(poetry_env.canonicalize().unwrap())
    );

    let conda_project = tempfile::tempdir().unwrap();
    write_file(
        &conda_project.path().join("environment.yml"),
        "name: myenv\n",
    );
    let conda = toolchains::resolve_with(
        conda_project.path(),
        conda_project.path(),
        &roots,
        &Selection::default(),
    );
    let conda_python = conda.python.as_ref().unwrap();
    assert_eq!(conda_python.source, "Conda environment.yml");
    assert!(
        conda_python
            .env
            .contains(&("CONDA_DEFAULT_ENV".into(), "myenv".into()))
    );

    let version_project = tempfile::tempdir().unwrap();
    write_file(&version_project.path().join(".python-version"), "3.12\n");
    let version = toolchains::resolve_with(
        version_project.path(),
        version_project.path(),
        &roots,
        &Selection::default(),
    );
    assert_eq!(version.python.as_ref().unwrap().root, pyenv_install);
}

#[test]
fn resolves_node_rust_go_java_and_mise_declarations() {
    let tools = tempfile::tempdir().unwrap();
    let nvm = tools.path().join("nvm");
    install(&nvm, "v18.20.4");
    install(&nvm, "v22.0.0");
    let rust_root = tools.path().join("rustup/toolchains");
    let rust_bin = rust_root.join("1.80.0-x86_64-unknown-linux-gnu/bin");
    write_file(&rust_bin.join("rustc"), "fixture");
    let go_root = tools.path().join("go/go1.22.3");
    write_file(&go_root.join("bin/go"), "fixture");
    write_file(&go_root.join("VERSION"), "go1.22.3\n");
    let java_root = tools.path().join("jvm/17.0.9-tem");
    write_file(&java_root.join("bin/java"), "fixture");
    write_file(&java_root.join("release"), "JAVA_VERSION=\"17.0.9\"\n");
    let java8_root = tools.path().join("jvm/8.0.402-tem");
    write_file(&java8_root.join("bin/java"), "fixture");
    let roots = toolchains::InstallRoots {
        node_roots: vec![("nvm".into(), nvm.canonicalize().unwrap())],
        rust_roots: vec![("rustup".into(), rust_root.canonicalize().unwrap())],
        go_roots: vec![(
            "sdk".into(),
            tools.path().join("go").canonicalize().unwrap(),
        )],
        java_roots: vec![(
            "jvm".into(),
            tools.path().join("jvm").canonicalize().unwrap(),
        )],
        ..Default::default()
    };

    let node_project = tempfile::tempdir().unwrap();
    write_file(
        &node_project.path().join("package.json"),
        "{\"engines\":{\"node\":\">=18 <20\"}}",
    );
    let node = toolchains::resolve_with(
        node_project.path(),
        node_project.path(),
        &roots,
        &Selection::default(),
    );
    assert!(matches!(
        node.node,
        Some(NodeEnvironment::Installed { ref version, .. }) if version == "v18.20.4"
    ));

    let rust_project = tempfile::tempdir().unwrap();
    write_file(
        &rust_project.path().join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.80.0\"\n",
    );
    let rust = toolchains::resolve_with(
        rust_project.path(),
        rust_project.path(),
        &roots,
        &Selection::default(),
    );
    assert_eq!(
        rust.rust.as_ref().unwrap().version,
        "1.80.0-x86_64-unknown-linux-gnu"
    );
    assert!(rust.env_overrides().contains(&(
        "RUSTUP_TOOLCHAIN".into(),
        "1.80.0-x86_64-unknown-linux-gnu".into()
    )));

    let go_project = tempfile::tempdir().unwrap();
    write_file(
        &go_project.path().join("go.mod"),
        "module demo\n\ngo 1.22\n",
    );
    let go = toolchains::resolve_with(
        go_project.path(),
        go_project.path(),
        &roots,
        &Selection::default(),
    );
    assert_eq!(go.go.as_ref().unwrap().version, "1.22.3");
    assert_eq!(go.go.as_ref().unwrap().source, "sdk");

    let java_project = tempfile::tempdir().unwrap();
    write_file(&java_project.path().join(".java-version"), "17\n");
    let java = toolchains::resolve_with(
        java_project.path(),
        java_project.path(),
        &roots,
        &Selection::default(),
    );
    assert_eq!(java.java.as_ref().unwrap().version, "17.0.9");
    assert!(
        java.env_overrides().contains(&(
            "JAVA_HOME".into(),
            java_root
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        ))
    );

    let java8_project = tempfile::tempdir().unwrap();
    write_file(&java8_project.path().join(".java-version"), "1.8\n");
    let java8 = toolchains::resolve_with(
        java8_project.path(),
        java8_project.path(),
        &roots,
        &Selection::default(),
    );
    assert_eq!(java8.java.as_ref().unwrap().version, "8.0.402");
    assert!(
        java8.env_overrides().contains(&(
            "JAVA_HOME".into(),
            java8_root
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        ))
    );

    let mise_project = tempfile::tempdir().unwrap();
    write_file(
        &mise_project.path().join("mise.toml"),
        "[tools]\nnode = \"22\"\n",
    );
    let mise = toolchains::resolve_with(
        mise_project.path(),
        mise_project.path(),
        &roots,
        &Selection::default(),
    );
    assert!(matches!(
        mise.node,
        Some(NodeEnvironment::Installed { ref version, .. }) if version == "v22.0.0"
    ));
}

#[test]
fn missing_declared_versions_report_problems() {
    let roots = toolchains::InstallRoots::default();
    let project = tempfile::tempdir().unwrap();
    write_file(&project.path().join(".python-version"), "3.13\n");
    write_file(
        &project.path().join("package.json"),
        "{\"engines\":{\"node\":\">=99\"}}",
    );
    write_file(
        &project.path().join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.99.0\"\n",
    );
    write_file(&project.path().join("go.mod"), "module demo\n\ngo 1.99\n");
    write_file(&project.path().join(".java-version"), "99\n");
    let environment = toolchains::resolve_with(
        project.path(),
        project.path(),
        &roots,
        &Selection::default(),
    );
    assert!(environment.python.is_none());
    assert!(
        environment
            .python_problem
            .as_deref()
            .unwrap()
            .contains("not installed")
    );
    assert!(
        environment
            .node_problem
            .as_deref()
            .unwrap()
            .contains("no matching version")
    );
    assert!(environment.node_warning().is_some());
    assert!(
        environment
            .rust_problem
            .as_deref()
            .unwrap()
            .contains("not installed")
    );
    assert!(
        environment
            .go_problem
            .as_deref()
            .unwrap()
            .contains("not installed")
    );
    assert!(
        environment
            .java_problem
            .as_deref()
            .unwrap()
            .contains("not installed")
    );
    let summary = environment.summary_lines().join("\n");
    assert!(summary.contains("Runtime warning ·"));
    assert!(!environment.has_runtime());
}

#[test]
fn subproject_environment_follows_cwd_and_selection_is_remembered() {
    let project = tempfile::tempdir().unwrap();
    let root_venv = venv(project.path());
    let sub = project.path().join("api");
    fs::create_dir_all(&sub).unwrap();
    let sub_venv = venv(&sub);
    let at_root = ProjectEnvironment::from_paths(project.path(), project.path(), None);
    assert_eq!(at_root.python.as_ref().unwrap().root, root_venv);
    let at_sub = ProjectEnvironment::from_paths(project.path(), &sub, None);
    assert_eq!(at_sub.python.as_ref().unwrap().root, sub_venv);

    let tools = tempfile::tempdir().unwrap();
    let _first = python_install(tools.path(), "one/3.12.1");
    let second = python_install(tools.path(), "two/3.12.2");
    let roots = toolchains::InstallRoots {
        python_roots: vec![
            (
                "pyenv".into(),
                tools.path().join("one").canonicalize().unwrap(),
            ),
            (
                "mise".into(),
                tools.path().join("two").canonicalize().unwrap(),
            ),
        ],
        ..Default::default()
    };
    let version_project = tempfile::tempdir().unwrap();
    write_file(&version_project.path().join(".python-version"), "3.12\n");
    let multiple = toolchains::resolve_with(
        version_project.path(),
        version_project.path(),
        &roots,
        &Selection::default(),
    );
    assert!(multiple.selection_required);
    assert_eq!(multiple.choices.len(), 2);
    let second_id = multiple.choices[1].id.clone();
    let selected = toolchains::resolve_with(
        version_project.path(),
        version_project.path(),
        &roots,
        &Selection {
            python: Some(second_id),
            ..Default::default()
        },
    );
    assert!(!selected.selection_required);
    assert_eq!(selected.python.as_ref().unwrap().root, second);

    let choices_project = tempfile::tempdir().unwrap();
    venv(choices_project.path());
    let canonical = choices_project.path().canonicalize().unwrap();
    select_environment(
        choices_project.path(),
        choices_project.path(),
        Runtime::Python,
        Some("venv:.venv"),
        true,
    )
    .unwrap();
    assert_eq!(
        read_selection(&canonical).python.as_deref(),
        Some("venv:.venv")
    );
    assert!(
        select_environment(
            choices_project.path(),
            choices_project.path(),
            Runtime::Python,
            Some("venv:missing"),
            true,
        )
        .is_err()
    );
    assert!(
        select_environment(
            choices_project.path(),
            choices_project.path(),
            Runtime::Python,
            Some("venv:.venv"),
            false,
        )
        .is_err()
    );
}

#[test]
fn envrc_is_preview_only_and_secrets_stay_out_of_prompt_and_summary() {
    let project = tempfile::tempdir().unwrap();
    write_file(
        &project.path().join(".env"),
        "DATABASE_URL=postgres://private\n",
    );
    write_file(
        &project.path().join(".envrc"),
        "export TOKEN=from-envrc\ndotenv .env\n",
    );
    let environment = toolchains::resolve_with(
        project.path(),
        project.path(),
        &toolchains::InstallRoots::default(),
        &Selection::default(),
    );
    assert!(environment.envrc_present);
    let prompt = environment.prompt_section().unwrap();
    assert!(prompt.contains(".envrc exists"));
    assert!(!prompt.contains("from-envrc"));
    assert!(!prompt.contains("postgres://private"));
    let summary = environment.summary_lines().join("\n");
    assert!(summary.contains(".envrc found"));
    assert!(!summary.contains("from-envrc"));
    assert!(!summary.contains("postgres://private"));
    let preview = envrc_preview(project.path(), project.path()).unwrap();
    assert!(preview.contains("# .envrc"));
    assert!(preview.contains("from-envrc"));
    assert!(!preview.contains("postgres://private"));
    let other = tempfile::tempdir().unwrap();
    assert_eq!(envrc_preview(project.path(), other.path()), None);
    let plain = tempfile::tempdir().unwrap();
    write_file(&plain.path().join(".env"), "SECRET=only-env\n");
    let empty = toolchains::resolve_with(
        plain.path(),
        plain.path(),
        &toolchains::InstallRoots::default(),
        &Selection::default(),
    );
    assert_eq!(empty, ProjectEnvironment::default());
    assert!(empty.prompt_section().is_none());
}
