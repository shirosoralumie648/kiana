/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod capacity_replay;
mod concurrency;
mod entry_v2;
mod error_presentation;
mod extraction;
mod governance;
mod index_and_validation;
mod lifecycle_replay;
mod localized_entries;
mod lock_timeout;
mod maintenance;
mod recall;
mod recall_cjk;
mod recall_hold_budget;
mod stage2_layers;
mod stage2_management;
mod summary_snapshot;
mod sync_engine;
mod sync_layers;
mod write_contract;
