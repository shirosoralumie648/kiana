/// Full name of a test in the calling file, for a test that starts this program again to run only that one.
macro_rules! test_name {
    ($name:expr) => {
        &*format!("{}::{}", module_path!().split_once("::").unwrap().1, $name).leak()
    };
}

mod env_policy;
mod execution_policy;
mod landlock_usability;
mod managed_proxy_launch;
mod platform_support;
mod sandbox;
mod sandbox_toml;
mod seatbelt_fake_exec;
mod security_redteam;
mod traceparent;
mod violation_live;
