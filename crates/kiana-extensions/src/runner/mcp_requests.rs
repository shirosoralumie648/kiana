//! Request-time access to session services from native MCP connections.

use std::sync::{Arc, Weak};

use kiana_ai::types::Model;
use kiana_ext_api::{ExtensionContextApi, ExtensionUiContext};

use super::{CONTEXT_VALUE_FACTORIES, ExtensionRunner, RunnerCore, context_key, lock, noop_ui};
use crate::builtins::mcp::modern::McpSamplingFn;

#[derive(Clone)]
pub(crate) struct McpSession(Weak<RunnerCore>);

impl McpSession {
    pub(crate) fn from_context(context: &Arc<dyn ExtensionContextApi>) -> Option<Self> {
        let factories = lock(&CONTEXT_VALUE_FACTORIES);
        let entry = factories.get(&context_key(context))?;
        Some(Self(entry.runner.clone()))
    }

    fn active_runner(&self) -> Option<Arc<RunnerCore>> {
        let runner = self.0.upgrade()?;
        runner.assert_active().ok()?;
        Some(runner)
    }

    pub(crate) fn ui(&self) -> Option<Arc<dyn ExtensionUiContext>> {
        let ui = self.active_runner()?.ui();
        (!noop_ui::is_no_op_ui_context(&ui)).then_some(ui)
    }

    pub(crate) fn model(&self) -> Option<Model> {
        (self.active_runner()?.context_actions()?.get_model)()
    }

    pub(crate) fn sampler(&self) -> Option<McpSamplingFn> {
        lock(&self.active_runner()?.mcp_sampler).clone()
    }
}

impl ExtensionRunner {
    /// Bind the isolated model request used after the user approves MCP sampling.
    pub fn bind_mcp_sampling(&self, sample: McpSamplingFn) {
        *lock(&self.core.mcp_sampler) = Some(sample);
    }
}
