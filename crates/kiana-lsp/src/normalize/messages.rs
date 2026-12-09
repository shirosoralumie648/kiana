//! Names normalized LSP operations for request and error diagnostics.

use super::{LspOperation, LspResponse};

impl LspOperation {
    /// Returns the LSP JSON-RPC method name sent to the server.
    pub fn method(self) -> &'static str {
        self.names().0
    }

    /// Returns the operation name used in diagnostics.
    pub fn display_name(self) -> &'static str {
        self.names().1
    }

    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::GoToDefinition => ("textDocument/definition", "go to definition"),
            Self::FindReferences => ("textDocument/references", "find references"),
            Self::Hover => ("textDocument/hover", "show symbol information"),
            Self::DocumentSymbol => ("textDocument/documentSymbol", "list document symbols"),
            Self::WorkspaceSymbol => ("workspace/symbol", "search workspace symbols"),
            Self::GoToImplementation => ("textDocument/implementation", "go to implementation"),
            Self::PrepareCallHierarchy => (
                "textDocument/prepareCallHierarchy",
                "find the call hierarchy",
            ),
            Self::IncomingCalls => ("callHierarchy/incomingCalls", "find incoming calls"),
            Self::OutgoingCalls => ("callHierarchy/outgoingCalls", "find outgoing calls"),
        }
    }

    /// Explains an empty result and gives a next step without changing the response data.
    pub fn empty_result_message(self, response: &LspResponse) -> Option<&'static str> {
        let empty = match response {
            LspResponse::Locations(items) => items.is_empty(),
            LspResponse::Hover(item) => item.is_none(),
            LspResponse::DocumentSymbols(items) => items.is_empty(),
            LspResponse::WorkspaceSymbols(items) => items.is_empty(),
            LspResponse::CallHierarchyItems(items) => items.is_empty(),
            LspResponse::IncomingCalls(items) => items.is_empty(),
            LspResponse::OutgoingCalls(items) => items.is_empty(),
        };
        empty.then_some(match self {
            Self::GoToDefinition => "No definition found. The cursor may be off the symbol or its definition may be outside the index. Check the cursor position and try again after indexing.",
            Self::FindReferences => "No references found. The symbol may be unused or the index may still be loading. Check the cursor position and try again after indexing.",
            Self::Hover => "No information found at this position. The cursor may be off the symbol. Move it onto a symbol and try again.",
            Self::DocumentSymbol => "No symbols found in this file. The server may still be indexing it or the file may contain no declarations. Try again after indexing.",
            Self::WorkspaceSymbol => "No workspace symbols match. The query may be too specific or the index may still be loading. Try a shorter search after indexing.",
            Self::GoToImplementation => "No implementation found. The symbol may have no implementation in the index. Check the cursor position and try again after indexing.",
            Self::PrepareCallHierarchy => "No call hierarchy found. The cursor may be off a callable symbol. Move it onto a function or method and try again.",
            Self::IncomingCalls => "No callers found. The symbol may be unused or called only outside the index. Search for references to check other usages.",
            Self::OutgoingCalls => "No outgoing calls found. The symbol may make no indexed calls. Open its definition to inspect the body.",
        })
    }
}

pub(crate) fn operation_name(method: &str) -> &'static str {
    use LspOperation::*;

    [
        GoToDefinition,
        FindReferences,
        Hover,
        DocumentSymbol,
        WorkspaceSymbol,
        GoToImplementation,
        PrepareCallHierarchy,
        IncomingCalls,
        OutgoingCalls,
    ]
    .into_iter()
    .find(|operation| operation.method() == method)
    .map_or_else(
        || match method {
            "initialize" => "start the server",
            "shutdown" => "shut down the server",
            "textDocument/diagnostic" => "check file diagnostics",
            "textDocument/prepareRename" => "prepare a symbol rename",
            "textDocument/rename" => "rename a symbol",
            "textDocument/typeDefinition" => "go to a type definition",
            "textDocument/codeAction" => "list code actions",
            "codeAction/resolve" => "resolve a code action",
            _ => "complete the operation",
        },
        LspOperation::display_name,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn explains_empty_definition_without_altering_results() {
        let operation = LspOperation::GoToDefinition;
        let empty = operation
            .normalize(Value::Null, "file:///src/main.rs")
            .unwrap();
        let message = operation.empty_result_message(&empty).unwrap();
        assert!(message.starts_with("No definition found."));
        assert!(message.contains("Check the cursor position"));
        let found = operation.normalize(json!({"uri": "file:///src/lib.rs", "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}), "file:///src/main.rs").unwrap();
        assert!(operation.empty_result_message(&found).is_none());
    }
}
