//! Resolve imports and cross-file calls only against known workspace paths.

use super::*;

pub(super) fn resolve_import_to_workspace_file(
    from_path: &str,
    import: &ExtractedImport,
    all_paths: &BTreeSet<String>,
) -> Option<String> {
    let from_dir = Path::new(from_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let target = import.target.as_str();

    // 1. JS/TS relative imports (`./foo`, `../bar`)
    if target.starts_with("./") || target.starts_with("../") {
        let base = join_clean(from_dir, Path::new(target))?;
        let base_str = normalize_rel_path(&base.to_string_lossy());
        let candidates = [
            base_str.clone(),
            format!("{base_str}.ts"),
            format!("{base_str}.tsx"),
            format!("{base_str}.js"),
            format!("{base_str}.jsx"),
            format!("{base_str}/index.ts"),
            format!("{base_str}/index.tsx"),
            format!("{base_str}/index.js"),
        ];
        return candidates
            .into_iter()
            .find(|cand| cand != from_path && all_paths.contains(cand));
    }

    // 2. Rust `mod::foo` or `crate::foo::bar` / `super::foo`
    if let Some(mod_name) = target.strip_prefix("mod::") {
        let base = join_clean(from_dir, Path::new(mod_name))?;
        let base_str = normalize_rel_path(&base.to_string_lossy());
        for cand in [format!("{base_str}.rs"), format!("{base_str}/mod.rs")] {
            if cand != from_path && all_paths.contains(&cand) {
                return Some(cand);
            }
        }
    }
    if let Some(rest) = target.strip_prefix("crate::") {
        let parts: Vec<&str> = rest.split("::").collect();
        for prefix_len in (1..=parts.len()).rev() {
            let joined = parts[..prefix_len].join("/");
            for cand in [
                format!("src/{joined}.rs"),
                format!("src/{joined}/mod.rs"),
                format!("{joined}.rs"),
                format!("{joined}/mod.rs"),
            ] {
                if cand != from_path && all_paths.contains(&cand) {
                    return Some(cand);
                }
            }
        }
    }

    // 3. Python relative imports (`.utils`, `..core.engine`) or dotted workspace modules (`pkg.utils`)
    if target.starts_with('.') {
        let dots = target.chars().take_while(|&c| c == '.').count();
        let rest = &target[dots..];
        let mut base = from_dir.to_path_buf();
        for _ in 1..dots {
            base = base.parent()?.to_path_buf();
        }
        let module_path = rest.replace('.', "/");
        if !module_path.is_empty() {
            base = join_clean(&base, Path::new(&module_path))?;
        }
        let base_str = normalize_rel_path(&base.to_string_lossy());
        for cand in [format!("{base_str}.py"), format!("{base_str}/__init__.py")] {
            if cand != from_path && all_paths.contains(&cand) {
                return Some(cand);
            }
        }
    } else if target.contains('.') && !target.contains("::") {
        let rel = target.replace('.', "/");
        for cand in [format!("{rel}.py"), format!("{rel}/__init__.py")] {
            if cand != from_path && all_paths.contains(&cand) {
                return Some(cand);
            }
        }
    }

    None
}

pub(super) fn resolve_cross_file_call<'a>(
    call: &RawCallSite,
    imported_files: &BTreeSet<String>,
    files: &'a BTreeMap<String, CachedFile>,
) -> Option<&'a FileSymbol> {
    let target_name = match &call.callee {
        CalleeRef::Bare(name) => name.as_str(),
        CalleeRef::Scoped(path) => path.rsplit("::").next()?,
        CalleeRef::Member { method, .. } => method.as_str(),
        CalleeRef::SelfMethod(_) => return None,
    };

    let mut matches: Vec<&FileSymbol> = Vec::new();
    for file_path in imported_files {
        let Some(cached) = files.get(file_path) else {
            continue;
        };
        for sym in &cached.extracted.entry.symbols {
            if sym.name == target_name && sym.parent.is_none() {
                matches.push(sym);
            }
        }
    }
    // Zero fabrication: only link cross-file static call if uniquely matched in imported files.
    (matches.len() == 1).then(|| matches[0])
}

fn join_clean(base: &Path, rel: &Path) -> Option<PathBuf> {
    let mut stack: Vec<std::ffi::OsString> = Vec::new();
    for component in base.components().chain(rel.components()) {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => stack.push(part.to_os_string()),
            Component::ParentDir => {
                stack.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let mut out = PathBuf::new();
    for part in stack {
        out.push(part);
    }
    Some(out)
}
