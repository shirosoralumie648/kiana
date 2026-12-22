//! Only the user's on-disk consent can authorize a write or send. The project,
//! managed prompts and a server response cannot opt a user in. Keep receipts
//! local so a retry, upgrade or queue clear never duplicates first-use events.
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_core::file_lock::FileLock;
use kiana_telemetry::product_events::{MAX_BATCH, Platform, ProductBatch, ProductEvent as Event};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const FILE: &str = "product-queue.json";
const CAPACITY: usize = 512;
const MAX_BYTES: u64 = 512 * 1024;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Queue {
    installed: bool,
    first_turn: bool,
    events: Vec<Event>,
}

impl Queue {
    fn read(dir: &Path) -> io::Result<Self> {
        let path = dir.join(FILE);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return Err(invalid());
        }
        let queue: Self = serde_json::from_slice(&fs::read(path)?).map_err(|_| invalid())?;
        if queue.events.len() > CAPACITY || queue.events.iter().any(|e| e.validate().is_err()) {
            return Err(invalid());
        }
        Ok(queue)
    }

    fn save(&self, dir: &Path) -> io::Result<()> {
        let value = serde_json::to_value(self).map_err(|_| invalid())?;
        let bytes = kiana_json::js_object::stringify(&value);
        write_atomic(&dir.join(FILE), bytes.as_bytes(), AtomicWriteMode::Private)
    }

    fn append(&mut self, events: Vec<Event>) {
        if !self.installed {
            self.events.push(Event::Install {
                os: Platform::current(),
            });
            self.installed = true;
        }
        for event in events {
            if matches!(event, Event::FirstTurn { .. }) {
                if self.first_turn {
                    continue;
                }
                self.first_turn = true;
            }
            self.events.push(event);
        }
        let excess = self.events.len().saturating_sub(CAPACITY);
        self.events.drain(..excess);
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "产品队列损坏，请运行 kiana telemetry clear",
    )
}

fn lock(dir: &Path) -> io::Result<FileLock> {
    FileLock::acquire_with_timeout(dir.join(".product-queue.lock"), Duration::from_millis(80))
}

pub(super) fn consent(dir: &Path) -> Option<bool> {
    let path = dir.join("settings.json");
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return None;
    }
    let settings: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    settings.get("telemetry")?.get("product")?.as_bool()
}

pub(super) fn permitted(dir: &Path) -> bool {
    !super::blocked() && consent(dir) == Some(true)
}

/// Best effort. A lock failure must never make a chat fail or panic recursively.
pub(super) fn record(dir: &Path, events: Vec<Event>) {
    if !permitted(dir) || events.iter().any(|event| event.validate().is_err()) {
        return;
    }
    if let Ok(_guard) = lock(dir)
        && permitted(dir)
        && let Ok(mut queue) = Queue::read(dir)
    {
        queue.append(events);
        let _ = queue.save(dir);
    }
}

pub(super) fn show(dir: &Path) -> io::Result<String> {
    let queue = Queue::read(dir)?;
    let value = serde_json::to_value(&queue.events).map_err(|_| invalid())?;
    Ok(kiana_json::js_object::stringify_pretty(&value, 2))
}

pub(super) fn clear(dir: &Path) -> io::Result<()> {
    if !dir.join(FILE).try_exists()? {
        return Ok(());
    }
    let _guard = lock(dir)?;
    let mut queue = Queue::read(dir).unwrap_or_default();
    queue.events.clear();
    queue.save(dir)
}

/// Send at most one anonymous batch on exit. A separate lease serializes
/// senders without holding the queue lock across the network. Never acknowledge
/// new events if a second process has cleared or rotated the queue.
pub(super) async fn flush(dir: &Path) {
    if !permitted(dir) {
        return;
    }
    let Ok(Some(origin)) = kiana_config::cloud::cloud_origin() else {
        return;
    };
    let Ok(Some(_lease)) = FileLock::try_acquire_exclusive(dir.join(".product-send.lock")) else {
        return;
    };
    let Ok(queue) = Queue::read(dir) else { return };
    let Ok(batch) = ProductBatch::new(queue.events.into_iter().take(MAX_BATCH).collect()) else {
        return;
    };
    let Ok(body) = batch.with_release(kiana_core::config::VERSION).json() else {
        return;
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_millis(1200))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
    else {
        return;
    };
    if !permitted(dir) {
        return;
    }
    let endpoint = format!("{origin}/v1/telemetry/product");
    let mut response = client
        .post(&endpoint)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await;
    // Older Workers reject the schema before counting any event.
    if response
        .as_ref()
        .is_ok_and(|reply| reply.status() == reqwest::StatusCode::BAD_REQUEST)
        && permitted(dir)
        && let Ok(legacy) = batch.json()
    {
        response = client
            .post(&endpoint)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(legacy)
            .send()
            .await;
    }
    // A generic HTML 200 from a domain with no deployed Worker isn't a receipt.
    if response.is_ok_and(|r| r.status() == reqwest::StatusCode::NO_CONTENT)
        && let Ok(_guard) = lock(dir)
        && let Ok(mut current) = Queue::read(dir)
        && current.events.starts_with(&batch.events)
    {
        current.events.drain(..batch.events.len());
        let _ = current.save(dir);
    }
}
