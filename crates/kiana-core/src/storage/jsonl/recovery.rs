use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::disk::{self, ParsedFile};
use super::format::{
    self, Content, DocumentRecord, Marker, Operation, Position, SidecarRecord, corruption,
};
use super::{BoxError, JsonlStorageOptions, MAIN_FILE, RECLAIM_SUFFIX, delta};
use crate::storage::document::StoredDocument;
use crate::storage::memory::State;
use crate::storage::{JsonObject, JsonValue};

#[derive(Default)]
struct Layout {
    seq: i64,
    last_id: i64,
    checkpoint: Option<i64>,
    sidecars: BTreeMap<String, Sidecar>,
}

#[derive(Default)]
struct Sidecar {
    id: i64,
    document: Option<DocumentRecord>,
    retired_at: Option<i64>,
    terminal_task: bool,
    // The value distinguishes a create (which always refers to a base).
    confirmed: BTreeMap<Position, bool>,
}

impl Sidecar {
    fn confirm(&mut self, position: Position, create: bool) -> Result<(), BoxError> {
        if self.confirmed.insert(position, create).is_some() {
            return Err(corruption("Sidecar record is confirmed more than once"));
        }
        Ok(())
    }

    fn obsolete(&self) -> bool {
        self.terminal_task
            || (self.retired_at.is_some()
                && self.document.as_ref().is_some_and(|doc| doc.current_only))
    }
}

impl Layout {
    fn parse(main: ParsedFile<Marker>) -> Result<Self, BoxError> {
        let mut layout = Self::default();
        let mut checkpoint_commit = false;
        for (index, line) in main.lines.into_iter().enumerate() {
            match line.value {
                Marker::Checkpoint(seq) if index == 0 => layout.checkpoint = Some(seq),
                Marker::Commit(seq, operations) if seq > layout.seq => {
                    layout.seq = seq;
                    checkpoint_commit |= layout.checkpoint == Some(seq);
                    for operation in operations {
                        layout.operation(seq, operation)?;
                    }
                }
                _ => {
                    return Err(corruption(format!(
                        "Commit sequence does not strictly increase in {MAIN_FILE}"
                    )));
                }
            }
        }
        if layout.checkpoint.is_some() && !checkpoint_commit {
            return Err(corruption(
                "JSONL checkpoint is missing its final commit marker",
            ));
        }
        Ok(layout)
    }

    fn operation(&mut self, seq: i64, operation: Operation) -> Result<(), BoxError> {
        let id = match operation {
            Operation::Other(id) => id,
            Operation::TerminalTask(id) => {
                self.task(id).terminal_task = true;
                id
            }
            Operation::TaskSidecar(id, ordinal) => {
                let task = self.task(id);
                task.terminal_task = false;
                task.confirm((seq, ordinal), false)?;
                id
            }
            Operation::DocumentCreate(document, ordinal) => {
                let id = document.id;
                let name = format::document_sidecar(id);
                if self.sidecars.contains_key(&name) {
                    return Err(invalid_commit(seq, format!("Document {id} already exists")));
                }
                let mut sidecar = Sidecar {
                    id,
                    document: Some(document),
                    ..Sidecar::default()
                };
                sidecar.confirm((seq, ordinal), true)?;
                self.sidecars.insert(name, sidecar);
                id
            }
            Operation::DocumentChange(id, ordinal) => {
                self.document(id, seq)?.confirm((seq, ordinal), false)?;
                id
            }
            Operation::DocumentRetire(id) => {
                self.document(id, seq)?.retired_at = Some(seq);
                id
            }
        };
        self.last_id = self.last_id.max(id);
        Ok(())
    }

    fn task(&mut self, id: i64) -> &mut Sidecar {
        self.sidecars
            .entry(format::task_sidecar(id))
            .or_insert_with(|| Sidecar {
                id,
                ..Sidecar::default()
            })
    }

    fn document(&mut self, id: i64, seq: i64) -> Result<&mut Sidecar, BoxError> {
        let sidecar = self
            .sidecars
            .get_mut(&format::document_sidecar(id))
            .ok_or_else(|| invalid_commit(seq, format!("Unknown document: {id}")))?;
        if sidecar.retired_at.is_some_and(|retired| retired < seq) {
            return Err(invalid_commit(seq, format!("Document {id} is retired")));
        }
        Ok(sidecar)
    }
}

fn invalid_commit(seq: i64, failure: impl std::fmt::Display) -> BoxError {
    corruption(format!(
        "Invalid committed state at sequence {seq}: {failure}"
    ))
}

#[derive(Default)]
struct Repair {
    tail: Option<usize>,
    replacement: Option<String>,
}

pub(super) fn recover(directory: &Path, options: JsonlStorageOptions) -> Result<State, BoxError> {
    let main_path = directory.join(MAIN_FILE);
    let main = disk::read_lines(&main_path, MAIN_FILE, format::parse_marker)?;
    let main_tail = main.tail;
    let mut layout = Layout::parse(main)?;
    list_sidecars(directory, &mut layout.sidecars)?;

    let mut state = State::default();
    state.seq = layout.seq;
    state.last_id = layout.last_id;
    let mut repairs = Vec::new();
    for (file, expected) in layout.sidecars {
        let parsed = disk::read_lines(&directory.join(&file), &file, format::parse_sidecar)?;
        let mut recovery = SidecarRecovery::new(&file, &expected, parsed)?;
        recovery.load(layout.checkpoint, &mut state)?;
        let repair = recovery.repair;
        if repair.tail.is_some() || repair.replacement.is_some() {
            repairs.push((file, repair));
        }
    }
    for (file, repair) in &repairs {
        if let Some(offset) = repair.tail {
            disk::truncate(&directory.join(file), file, offset)?;
        }
    }
    if let Some(offset) = main_tail {
        disk::truncate(&main_path, MAIN_FILE, offset)?;
    }
    reclaim(directory, &main_path, options, layout.checkpoint, repairs);
    Ok(state)
}

fn list_sidecars(
    directory: &Path,
    sidecars: &mut BTreeMap<String, Sidecar>,
) -> Result<(), BoxError> {
    let listing_error = |error| disk::file_error("directory listing", error);
    for entry in fs::read_dir(directory).map_err(listing_error)? {
        let entry = entry.map_err(listing_error)?;
        if !entry.file_type().map_err(listing_error)?.is_file() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if format::sidecar_name(&name) {
            sidecars.entry(name).or_default();
        } else if name == ".main.jsonl.checkpoint.tmp"
            || name
                .strip_suffix(RECLAIM_SUFFIX)
                .is_some_and(format::sidecar_name)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn reclaim(
    directory: &Path,
    main_path: &Path,
    options: JsonlStorageOptions,
    checkpoint: Option<i64>,
    repairs: Vec<(String, Repair)>,
) {
    let mut replacements = repairs
        .into_iter()
        .filter_map(|(name, repair)| repair.replacement.map(|data| (name, data)))
        .peekable();
    let durable = options.fsync || checkpoint.is_some();
    if replacements.peek().is_some() && durable && disk::sync_file(main_path).is_err() {
        return;
    }
    for (file, contents) in replacements {
        let _ = disk::replace(directory, &file, &contents, durable);
    }
}

struct SidecarRecovery<'a> {
    file: &'a str,
    expected: &'a Sidecar,
    parsed: ParsedFile<SidecarRecord>,
    latest_base: Option<Position>,
    repair: Repair,
}

impl<'a> SidecarRecovery<'a> {
    fn new(
        file: &'a str,
        expected: &'a Sidecar,
        parsed: ParsedFile<SidecarRecord>,
    ) -> Result<Self, BoxError> {
        if parsed
            .lines
            .windows(2)
            .any(|pair| pair[0].value.position >= pair[1].value.position)
        {
            return Err(corruption(format!(
                "Sidecar records are out of order in {file}"
            )));
        }
        let latest_base = expected
            .document
            .as_ref()
            .filter(|document| document.current_only)
            .and_then(|_| {
                parsed
                    .lines
                    .iter()
                    .rev()
                    .map(|line| &line.value)
                    .find(|record| {
                        record.id == expected.id
                            && expected.confirmed.contains_key(&record.position)
                            && matches!(record.document, Some(Content::Base(..)))
                    })
            })
            .map(|record| record.position);
        Ok(Self {
            file,
            expected,
            parsed,
            latest_base,
            repair: Repair::default(),
        })
    }

    fn load(&mut self, checkpoint: Option<i64>, state: &mut State) -> Result<(), BoxError> {
        let mut confirmed = self.expected.confirmed.iter().peekable();
        let mut tail = None;
        let mut obsolete = false;
        let mut retained = Vec::new();
        let mut materialized = None;
        let address = self.expected.document.as_ref().and_then(|doc| {
            self.expected
                .retired_at
                .is_none()
                .then_some(doc.address.as_ref())
                .flatten()
        });
        for line in &mut self.parsed.lines {
            let position = line.value.position;
            while let Some((&missing, _)) = confirmed.peek().copied() {
                if missing >= position {
                    break;
                }
                if !optional(self.expected, self.latest_base, missing) {
                    return Err(missing_record(self.file, missing.0));
                }
                confirmed.next();
            }
            if let Some((&expected, &create)) = confirmed.peek().copied()
                && expected == position
            {
                confirmed.next();
                if tail.is_some() {
                    return Err(corruption(format!(
                        "Confirmed record follows an unconfirmed tail in {}",
                        self.file
                    )));
                }
                check_record(self.file, self.expected, &line.value, create)?;
                if optional(self.expected, self.latest_base, position) {
                    obsolete = true;
                } else {
                    if address.is_some() {
                        let content = line
                            .value
                            .document
                            .take()
                            .expect("checked document payload");
                        materialized = Some(replay(materialized, content, position.0)?);
                    }
                    retained.push(&line.value.raw);
                }
            } else if checkpoint.is_some_and(|watermark| position.0 <= watermark) {
                obsolete = true;
            } else {
                tail.get_or_insert(line.start);
            }
        }
        for (&position, _) in confirmed {
            if !optional(self.expected, self.latest_base, position) {
                return Err(missing_record(self.file, position.0));
            }
        }
        if let (Some(address), Some((version, value))) = (address, materialized) {
            let stored = StoredDocument {
                id: self.expected.id,
                version,
                value: value.into_iter().collect::<JsonObject>(),
            };
            if state
                .documents
                .insert(address.clone(), Arc::new(stored))
                .is_some()
            {
                return Err(corruption(
                    "Document address already has a current incarnation",
                ));
            }
        }
        self.repair.tail = tail.or(self.parsed.tail);
        if obsolete {
            self.repair.replacement = Some(retained.into_iter().map(format::json_line).collect());
        }
        Ok(())
    }
}

fn optional(sidecar: &Sidecar, latest_base: Option<Position>, position: Position) -> bool {
    sidecar.obsolete() || latest_base.is_some_and(|base| position < base)
}

fn check_record(
    file: &str,
    expected: &Sidecar,
    record: &SidecarRecord,
    create: bool,
) -> Result<(), BoxError> {
    let seq = record.position.0;
    if record.id != expected.id || expected.document.is_some() != record.document.is_some() {
        return Err(corruption(format!(
            "Confirmed sidecar data in {file} does not match commit {seq}"
        )));
    }
    if create && !matches!(record.document, Some(Content::Base(..))) {
        return Err(corruption(format!(
            "Document creation lacks a confirmed base in commit {seq}"
        )));
    }
    Ok(())
}

fn missing_record(file: &str, seq: i64) -> BoxError {
    corruption(format!(
        "Missing confirmed sidecar record {file} at sequence {seq}"
    ))
}

fn replay(
    previous: Option<(i64, serde_json::Map<String, JsonValue>)>,
    content: Content,
    seq: i64,
) -> Result<(i64, serde_json::Map<String, JsonValue>), BoxError> {
    match content {
        Content::Base(version, value) => Ok((version, value)),
        Content::Delta(version, operations) => {
            let (previous_version, value) =
                previous.ok_or_else(|| invalid_commit(seq, "document delta has no base"))?;
            if version != previous_version {
                return Err(invalid_commit(
                    seq,
                    "document version transition requires a base",
                ));
            }
            let JsonValue::Object(value) = delta::replay(JsonValue::Object(value), &operations)
                .map_err(|failure| invalid_commit(seq, failure))?
            else {
                return Err(invalid_commit(seq, "document value must be an object"));
            };
            Ok((version, value))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(seq: i64, content: JsonValue) -> String {
        format::json_line(&json!({
            "format": 1, "type": "record", "seq": seq, "ordinal": 0,
            "payload": {"type": "document", "id": 2, "content": content}
        }))
    }

    #[test]
    fn recovers_compacted_main_with_a_reclaimed_create_and_stale_sidecar() {
        let directory = tempfile::tempdir().unwrap();
        let main = concat!(
            "{\"format\":1,\"type\":\"checkpoint\",\"seq\":3}\n",
            "{\"format\":1,\"type\":\"commit\",\"seq\":1,\"writes\":[",
            "{\"type\":\"document.create\",\"record\":{\"id\":2,\"kind\":\"example\",",
            "\"scope\":{\"kind\":\"session\"}},\"ordinal\":0}]}\n",
            "{\"format\":1,\"type\":\"commit\",\"seq\":3,\"writes\":[",
            "{\"type\":\"document.change\",\"id\":2,\"ordinal\":0}]}\n",
        );
        fs::write(directory.path().join(MAIN_FILE), main).unwrap();
        let stale = record(2, json!({"version": 1, "kind": "delta", "ops": []}));
        let retained = record(
            3,
            json!({"version": 1, "kind": "base", "value": {"ok": true}}),
        );
        let tail = record(4, json!({"version": 1, "kind": "delta", "ops": []}));
        let sidecar = directory.path().join("doc-2.jsonl");
        fs::write(&sidecar, format!("{stale}{retained}{tail}")).unwrap();

        let recovered = recover(directory.path(), JsonlStorageOptions::default()).unwrap();
        assert_eq!(recovered.seq, 3);
        assert_eq!(
            recovered.documents.values().next().unwrap().value["ok"],
            true
        );
        assert_eq!(fs::read_to_string(sidecar).unwrap(), retained);
    }
}
