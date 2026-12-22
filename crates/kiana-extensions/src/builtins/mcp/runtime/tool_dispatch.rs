//! Validate a registered tool against the live catalog on every dispatch, including reconnects.

use super::*;

type ContractCheck = dyn Fn(&Tool) -> Result<(), McpTransportError> + Send + Sync;

struct RegisteredCaller {
    connection: Arc<McpServerConnection>,
    check: Box<ContractCheck>,
}

impl McpServerConnection {
    pub(in crate::builtins::mcp) fn registered_caller(
        self: Arc<Self>,
        check: impl Fn(&Tool) -> Result<(), McpTransportError> + Send + Sync + 'static,
    ) -> Arc<dyn McpToolCaller> {
        Arc::new(RegisteredCaller {
            connection: self,
            check: Box::new(check),
        })
    }

    async fn dispatch_tool(
        &self,
        name: &str,
        args: Value,
        options: &McpRequestOptions,
        check: Option<&ContractCheck>,
        dispatched: &(dyn Fn() + Send + Sync),
    ) -> Result<CallToolResult, McpTransportError> {
        let arguments = args.as_object().cloned();
        self.with_client(
            |client| {
                let arguments = arguments.clone();
                async move {
                    // with_client can replace the connection after the initial policy check.
                    // Never hold a catalog lock across network I/O.
                    if let Some(check) = check {
                        let tools = read_lock(&self.fields.tools);
                        let offered =
                            tools.iter().find(|tool| tool.name == name).ok_or_else(|| {
                                McpTransportError::new(format!(
                                    "MCP tool \"{}/{name}\" is no longer available.",
                                    self.name()
                                ))
                            })?;
                        check(offered)?;
                    }
                    if options
                        .signal
                        .as_ref()
                        .is_some_and(tokio_util::sync::CancellationToken::is_cancelled)
                    {
                        return Err(McpTransportError::aborted());
                    }
                    dispatched();
                    client.call_tool(name, arguments, options).await
                }
            },
            false,
        )
        .await
    }
}

#[async_trait]
impl McpToolCaller for RegisteredCaller {
    async fn call_tool(
        &self,
        name: &str,
        args: Value,
        options: &McpRequestOptions,
    ) -> Result<CallToolResult, McpTransportError> {
        self.connection
            .dispatch_tool(name, args, options, Some(&*self.check), &|| {})
            .await
    }
    async fn call_tool_tracked(
        &self,
        name: &str,
        args: Value,
        options: &McpRequestOptions,
        dispatched: &(dyn Fn() + Send + Sync),
    ) -> Result<CallToolResult, McpTransportError> {
        self.connection
            .dispatch_tool(name, args, options, Some(&*self.check), dispatched)
            .await
    }
}

// Low-level callers without a registered definition keep the raw protocol interface.
#[async_trait]
impl McpToolCaller for McpServerConnection {
    async fn call_tool(
        &self,
        name: &str,
        args: Value,
        options: &McpRequestOptions,
    ) -> Result<CallToolResult, McpTransportError> {
        self.dispatch_tool(name, args, options, None, &|| {}).await
    }
}
