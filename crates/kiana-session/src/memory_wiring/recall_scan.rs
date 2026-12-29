use super::*;

impl SessionMemory {
    /// Merge the original project/user views first; supplemental reads cannot shadow them.
    pub(super) fn merged_recall_scan(&self) -> MemoryResult<RecallScan> {
        let now = SystemTime::now();
        let project = match &self.project {
            Some(project) => project.service.store().scan_recall_at(now)?,
            None => RecallScan::default(),
        };
        let user = match &self.user {
            Some(user) => user.service.store().scan_recall_at(now)?,
            None => RecallScan::default(),
        };
        let mut result = RecallScan::default();
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for scan in [&project, &user] {
            result.manifest.scanned_files += scan.manifest.scanned_files;
            result.manifest.read_files += scan.manifest.read_files;
            result.manifest.truncated |= scan.manifest.truncated;
            result
                .manifest
                .errors
                .extend(scan.manifest.errors.iter().cloned());
            result
                .inactive_paths
                .extend(scan.inactive_paths.iter().cloned());
        }
        for supplemental in [false, true] {
            for (layer, scan) in [&project, &user].into_iter().enumerate() {
                for (index, entry) in scan.manifest.entries.iter().enumerate() {
                    if (index >= scan.base_count) != supplemental {
                        continue;
                    }
                    if (supplemental || layer != 0)
                        && (ids.contains(&entry.id) || names.contains(&entry.name))
                    {
                        continue;
                    }
                    ids.insert(entry.id.clone());
                    names.insert(entry.name.clone());
                    result.manifest.entries.push(entry.clone());
                }
            }
            if !supplemental {
                result.base_count = result.manifest.entries.len();
            }
        }
        Ok(result)
    }
}
