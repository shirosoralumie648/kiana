/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

#[path = "support/acme_server.rs"]
mod acme_server_support;

mod acme_server;
mod benchmark_cli;
mod comparison;
mod configured_runtime;
mod docker;
mod harness;
mod metrics;
mod momento_bench;
mod native_metrics;
mod native_security;
mod native_suite;
mod plan;
mod pm_v2_ablation;
mod pm_v2_governance;
mod pm_v2_m1_workbench;
mod pm_v2_m2_memo_gate;
mod pm_v2_m2c_m3;
mod pm_v2_role_charter;
mod report;
mod work_d1_graph_budget;
mod work_d1_repair;
mod work_d1_routing;
mod work_d1_sync_mast;
mod work_d2_ablation;
mod work_d2_compiler_concord;
mod work_d2_invalidation_strategies;
mod work_d3_incumbent_composite;
mod work_d3_seeded_defects;
mod work_d3_verifier_conflict;
mod work_d4_egress_recovery;
mod work_d4_trust_approval;
mod work_research;
