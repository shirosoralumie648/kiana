//! Resolve session maintenance targets without following directory symlinks.

use super::*;

fn directory_entries(path: &Path) -> Result<Vec<fs::DirEntry>, String> {
    let entries = fs::read_dir(path).and_then(Iterator::collect::<io::Result<Vec<_>>>);
    match entries {
        Ok(entries) => Ok(entries),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

pub(super) fn targets(
    options: &Options<'_>,
    root: &Path,
    default_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    if let Some(path) = options.path {
        let path = Path::new(path);
        let metadata =
            fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
        if metadata.is_file() {
            return Ok(vec![path.to_owned()]);
        }
        if !metadata.is_dir() {
            return Err(format!(
                "{}: expected a session file or directory",
                path.display()
            ));
        }
        collect_files(path, &mut paths)?;
    } else if options.all {
        for entry in directory_entries(root)? {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("--")
                && name.ends_with("--")
                && entry
                    .file_type()
                    .map_err(|error| format!("{}: {error}", entry.path().display()))?
                    .is_dir()
            {
                collect_files(&entry.path(), &mut paths)?;
            }
        }
    } else {
        collect_files(default_dir, &mut paths)?;
    }
    paths.sort();
    Ok(paths)
}

fn collect_files(dir: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in directory_entries(dir)? {
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if path.extension().is_some_and(|ext| ext == "jsonl")
            && (kind.is_file() || kind.is_symlink())
        {
            paths.push(path);
        }
    }
    Ok(())
}
