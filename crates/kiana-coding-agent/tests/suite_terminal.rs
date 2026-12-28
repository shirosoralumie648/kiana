/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod ops_support;

mod first_time_setup;
mod first_time_setup_fork;
mod flow_cli;
mod ide_compat;
mod ide_connect;
mod ide_degrade;
mod ide_diagnostics;
mod ide_json_stable;
mod ide_status;
mod ide_timing;
mod personal_home;
mod planning_cli;
mod startup_project_trust;
mod startup_session_name;
mod u3_cjk_diff;
mod u3_pending_question;
mod u3_side;
mod u3_terminal;
mod work_d6_migration_backup_rollback;
mod work_matrix_scripts;
mod work_product_cli;
