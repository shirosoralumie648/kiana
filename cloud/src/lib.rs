//! Account and PM services share wire types with Kiana devices. Execution
//! remains on the registered device, outside this Worker.
#[cfg(any(test, target_arch = "wasm32"))]
mod catalog;
#[cfg(any(test, target_arch = "wasm32"))]
mod domain;
#[cfg(any(test, target_arch = "wasm32"))]
mod phone_pair;
#[cfg(any(test, target_arch = "wasm32"))]
mod presence;
#[cfg(any(test, target_arch = "wasm32"))]
mod quota_clock;
#[cfg(any(test, target_arch = "wasm32"))]
mod route;

#[cfg(any(test, target_arch = "wasm32"))]
mod notice_quiet;
#[cfg(target_arch = "wasm32")]
mod service;
