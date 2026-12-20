//! Keep session paths compatible with trust entries and canonical Space roots.
//! Windows represents a canonical path with an extended-length prefix. Never
//! drop that prefix unless the ordinary spelling resolves back to the same path.

use std::path::{Path, PathBuf};

/// The Host, project trust and command tools share this spelling of the cwd.
pub fn for_session(canonical: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some(ordinary) = ordinary_path(&canonical) {
        return ordinary;
    }
    canonical
}

/// Strip an already canonical root using only its exact filesystem spelling
/// or its verified Windows equivalent. Do not canonicalize the requested path:
/// callers must still check each component, including links and missing entries.
pub fn strip_root<'p>(path: &'p Path, canonical: &Path) -> Option<&'p Path> {
    if let Ok(suffix) = path.strip_prefix(canonical) {
        return Some(suffix);
    }
    #[cfg(windows)]
    if let Some(ordinary) = ordinary_path(canonical) {
        return path.strip_prefix(ordinary).ok();
    }
    None
}

#[cfg(windows)]
fn ordinary_path(canonical: &Path) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Component, Prefix};

    let Some(Component::Prefix(prefix)) = canonical.components().next() else {
        return None;
    };
    let mut wide = canonical.as_os_str().encode_wide().collect::<Vec<_>>();
    match prefix.kind() {
        Prefix::VerbatimDisk(_) => {
            wide.drain(..4);
        }
        Prefix::VerbatimUNC(_, _) => {
            wide.splice(..8, [u16::from(b'\\'); 2]);
        }
        _ => return None,
    }
    let ordinary = PathBuf::from(OsString::from_wide(&wide));
    ordinary
        .canonicalize()
        .is_ok_and(|path| path == canonical)
        .then_some(ordinary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_and_canonical_roots_match_with_no_alias_or_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().canonicalize().unwrap();
        let path = for_session(canonical.clone());
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            assert!(matches!(
                path.components().next(),
                Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _))
            ));
        }
        assert_eq!(path.canonicalize().unwrap(), canonical);
        for root in [&path, &canonical] {
            assert_eq!(strip_root(root, &canonical), Some(Path::new("")));
            assert_eq!(
                strip_root(&root.join("new.txt"), &canonical),
                Some(Path::new("new.txt"))
            );
            assert!(strip_root(&root.with_file_name("sibling"), &canonical).is_none());
        }
    }
}
