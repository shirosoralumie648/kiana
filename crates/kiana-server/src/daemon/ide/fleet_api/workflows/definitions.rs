//! Loads and saves workflow definitions for the IDE workflow API.

use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

use hyper::StatusCode;
use kiana_session::workflow::WorkflowDefinition;
use serde::Deserialize;
use serde_json::Value;

use crate::daemon::transport::ide::{
    files::{self, DiskFile, MAX_PREVIEW},
    paths::Directory,
};

use super::{IdeError, workflow_error};

pub(super) struct Document {
    pub(super) definition: WorkflowDefinition,
    pub(super) yaml: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Put {
    Yaml { yaml: String },
    Definition { definition: Value },
}

pub(super) fn decode(body: &[u8]) -> Result<Put, IdeError> {
    if let Ok(value) = serde_json::from_slice::<Value>(body) {
        if value.is_object() && value.get("schema_version").is_some() {
            return Ok(Put::Definition { definition: value });
        }
        if value.is_object() {
            return serde_json::from_value(value)
                .map_err(|_| IdeError::invalid("Expected a workflow document or YAML source"));
        }
    }
    let yaml =
        std::str::from_utf8(body).map_err(|_| IdeError::invalid("Workflow YAML must be UTF-8"))?;
    Ok(Put::Yaml {
        yaml: yaml.to_owned(),
    })
}

pub(super) fn open(root: &Path, id: &str) -> Result<Document, IdeError> {
    let directory = directory(root, false)?;
    let path = directory.path().join(format!("{id}.yaml"));
    let file = files::open_regular(&path)?;
    let mut yaml = String::new();
    file.take((MAX_PREVIEW + 1) as u64)
        .read_to_string(&mut yaml)?;
    cap(&yaml)?;
    let definition = WorkflowDefinition::from_yaml(&yaml).map_err(workflow_error)?;
    document(id, definition, yaml)
}

pub(super) fn save(root: &Path, id: &str, put: Put) -> Result<Document, IdeError> {
    let (definition, yaml) = match put {
        Put::Yaml { yaml } => {
            cap(&yaml)?;
            let definition = WorkflowDefinition::from_yaml(&yaml).map_err(workflow_error)?;
            (definition, yaml)
        }
        Put::Definition { definition } => {
            let definition = WorkflowDefinition::from_value(definition).map_err(workflow_error)?;
            let yaml = definition.to_yaml();
            cap(&yaml)?;
            (definition, yaml)
        }
    };
    let document = document(id, definition, yaml)?;
    let directory = directory(root, true)?;
    let target = directory.path().join(format!("{id}.yaml"));
    match DiskFile::read(&target) {
        Ok(existing) if !existing.truncated => files::replace_file(
            &directory,
            &target,
            document.yaml.as_bytes(),
            &existing.etag,
        )?,
        Ok(_) => return Err(too_large()),
        Err(error) if error.status == StatusCode::NOT_FOUND => {
            create(&directory, &target, &document.yaml)?;
        }
        Err(error) => return Err(error),
    }
    Ok(document)
}

fn document(id: &str, definition: WorkflowDefinition, yaml: String) -> Result<Document, IdeError> {
    if id != definition.id() {
        return Err(IdeError::invalid("Workflow ID does not match the endpoint"));
    }
    Ok(Document { definition, yaml })
}

fn cap(yaml: &str) -> Result<(), IdeError> {
    if yaml.len() > MAX_PREVIEW {
        return Err(too_large());
    }
    if yaml.contains('\0') {
        return Err(IdeError::invalid("Workflow YAML contains a NUL byte"));
    }
    Ok(())
}

fn too_large() -> IdeError {
    IdeError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "E_FILE_TOO_LARGE",
        "The workflow exceeds the editing limit",
    )
}

fn directory(root: &Path, create: bool) -> Result<Directory, IdeError> {
    let mut path = root.to_path_buf();
    let mut directory = Directory::pin(root)?;
    for component in [".kiana", "workflows"] {
        let child = directory.path().join(component);
        match fs::symlink_metadata(&child) {
            Ok(metadata) if metadata.is_dir() => {}
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                match fs::create_dir(&child) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Ok(_) => return Err(IdeError::outside()),
            Err(error) => return Err(error.into()),
        }
        path.push(component);
        directory = Directory::pin(&path)?;
    }
    Ok(directory)
}

fn create(directory: &Directory, target: &Path, yaml: &str) -> Result<(), IdeError> {
    let temporary = directory
        .path()
        .join(format!(".kiana-workflow-{}", uuid::Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let staged = file
        .write_all(yaml.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = staged.and_then(|()| fs::hard_link(&temporary, target));
    let _ = fs::remove_file(&temporary);
    result?;
    #[cfg(unix)]
    fs::File::open(directory.path())?.sync_all()?;
    Ok(())
}
