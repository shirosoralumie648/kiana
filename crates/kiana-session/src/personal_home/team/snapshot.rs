//! Reuse immutable snapshots for polling only. Mutations always reopen the
//! ledger under its lock. Cache hits must still check the PM identity, file
//! permissions and replace-on-write identity. Fall back to a full read where
//! stable file identity is unavailable.
use super::*;
use std::rc::Rc;

#[derive(Default)]
pub(super) struct Snapshots {
    #[cfg(unix)]
    saved: Option<(Stamp, Rc<Board>)>,
}

#[cfg(unix)]
#[derive(PartialEq, Eq)]
struct Stamp {
    profile: String,
    device: u64,
    inode: u64,
    changed: (i64, i64),
    modified: (i64, i64),
    len: u64,
}

#[cfg(unix)]
fn stamp(root: &Path) -> Result<Option<Stamp>> {
    use std::os::unix::fs::MetadataExt;
    let file = directory(root).join("teams.json");
    let meta = match std::fs::symlink_metadata(file) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(error(e)),
    };
    super::super::check_private(&meta).map_err(error)?;
    ensure(
        meta.is_file() && meta.len() <= MAX_FILE as u64,
        "无效的团队记录。",
    )?;
    Ok(Some(Stamp {
        profile: load(root).map_err(error)?.ok_or(NO_TEAM)?.profile_id,
        device: meta.dev(),
        inode: meta.ino(),
        changed: (meta.ctime(), meta.ctime_nsec()),
        modified: (meta.mtime(), meta.mtime_nsec()),
        len: meta.len(),
    }))
}

impl Snapshots {
    pub(super) fn read(&mut self, root: &Path) -> Result<Rc<Board>> {
        #[cfg(unix)]
        {
            let key = stamp(root)?;
            if let (Some((saved, board)), Some(current)) = (&self.saved, &key)
                && saved == current
            {
                return Ok(Rc::clone(board));
            }
            self.saved = None;
            let board = Rc::new(Board::read(root)?);
            if let Some(before) = key
                && stamp(root)?.as_ref() == Some(&before)
            {
                self.saved = Some((before, Rc::clone(&board)));
            }
            Ok(board)
        }
        #[cfg(not(unix))]
        {
            Board::read(root).map(Rc::new)
        }
    }
}
