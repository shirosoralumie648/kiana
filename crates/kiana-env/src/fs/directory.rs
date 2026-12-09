use super::metadata::dir_entry;
use crate::{DirHandle, errors::Failure};
use serde_json::{Value, json};

const MAX_PAGE_ENTRIES: u64 = 50_000;
const PAGE_JSON_BUDGET: usize = 1024 * 1024;

impl DirHandle {
    /// Honor both limits without losing the entry that crosses a page boundary.
    pub(crate) fn read_page(&mut self, max: u64) -> Result<Value, Failure> {
        let limit = max.clamp(1, MAX_PAGE_ENTRIES) as usize;
        let mut remaining = PAGE_JSON_BUDGET - 64;
        let mut entries = Vec::new();
        let mut done = false;
        while entries.len() < limit {
            let entry = match (self.pending.take(), &mut self.entries) {
                (Some(entry), _) => entry,
                (None, directory) => match directory.next() {
                    Some(Ok(entry)) => dir_entry(&self.path, &entry.file_name()),
                    Some(Err(error)) => return Err(Failure::io(&error, "readdir", &self.path)),
                    None => {
                        done = true;
                        break;
                    }
                },
            };
            let value = serde_json::to_value(&entry)
                .map_err(|_| Failure::new("EINVAL", "invalid directory entry"))?;
            let cost = kiana_json::js_object::stringify(&value).into_bytes().len() + 1;
            let Some(budget) = remaining.checked_sub(cost) else {
                if entries.is_empty() {
                    return Err(Failure::new(
                        "E2BIG",
                        "directory entry exceeds the page budget",
                    ));
                }
                self.pending = Some(entry);
                break;
            };
            remaining = budget;
            entries.push(entry);
        }
        let mut page = json!({ "entries": null, "done": done });
        page["entries"] = Value::Array(entries);
        Ok(page)
    }
}
