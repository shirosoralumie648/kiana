use super::*;

#[test]
fn tool_factories_return_the_typescript_agent_tool_shape() {
    let harness = VirtualHarness::with_host_config(&JsHostConfig::trusted_compatibility());
    let expected = tool_fixture();
    let product_tools: Value = serde_json::from_str(include_str!(
        "../../../kiana-tools/tests/fixtures/tool-definitions.golden.json"
    ))
    .expect("product tool definitions");
    let actual = harness.eval_json(
        r#"(() => {
            const ca = globalThis.__kiana_virtual["@earendil-works/kiana-coding-agent"];
            const strip = (tool) => ({
                name: tool.name,
                label: tool.label,
                description: tool.description,
                parameters: tool.parameters,
                outputSchema: tool.outputSchema === undefined ? "<undefined>" : tool.outputSchema,
                constrainedSampling: tool.constrainedSampling === undefined ? "<undefined>" : tool.constrainedSampling,
                prepareArguments: tool.prepareArguments === undefined ? "<undefined>" : typeof tool.prepareArguments,
                executionMode: tool.executionMode === undefined ? "<undefined>" : tool.executionMode,
                promptSnippet: tool.promptSnippet,
                promptGuidelines: tool.promptGuidelines,
            });
            return {
                read: strip(ca.createReadTool("/tmp/kiana-tools-probe")),
                bash: strip(ca.createBashTool("/tmp/kiana-tools-probe")),
                edit: strip(ca.createEditTool("/tmp/kiana-tools-probe")),
                write: strip(ca.createWriteTool("/tmp/kiana-tools-probe")),
                find: strip(ca.createFindTool("/tmp/kiana-tools-probe")),
                grep: strip(ca.createGrepTool("/tmp/kiana-tools-probe")),
                ls: strip(ca.createLsTool("/tmp/kiana-tools-probe")),
            };
        })()"#,
    );
    for family in ["read", "bash", "edit", "write", "find", "grep", "ls"] {
        let expected_tool = &expected[family];
        let actual_tool = &actual[family];
        for field in [
            "name",
            "label",
            "description",
            "parameters",
            "outputSchema",
            "constrainedSampling",
            "prepareArguments",
        ] {
            let expected_field = match (family, field) {
                // Kiana adds Office support, PDF image selection and edit pair descriptions.
                // All other fields remain compared with the upstream TS fixture.
                ("read", "description" | "parameters") | ("edit", "parameters") => {
                    &product_tools[family][field]
                }
                _ => &expected_tool[field],
            };
            assert_eq!(&actual_tool[field], expected_field, "{family}.{field}");
        }
        // W17-S2 explicitly schedules the built-in read-only tools in parallel.
        let execution_mode = match family {
            "read" | "find" | "grep" | "ls" => "parallel",
            _ => expected_tool["executionMode"]
                .as_str()
                .expect("fixture mode"),
        };
        assert_eq!(
            actual_tool["executionMode"], execution_mode,
            "{family}.executionMode"
        );
    }
    // TS `createBashTool` 在 wrapToolDefinition 之后 Object.assign 了 prompt 元数据。
    assert_eq!(
        actual["bash"]["promptSnippet"],
        expected["bash"]["promptSnippet"]
    );
    assert_eq!(
        actual["bash"]["promptGuidelines"],
        expected["bash"]["promptGuidelines"]
    );

    let definition = harness.eval_json(
        r#"(() => {
            const ca = globalThis.__kiana_virtual["@earendil-works/kiana-coding-agent"];
            const tool = ca.createReadToolDefinition("/tmp/kiana-tools-probe");
            return {
                name: tool.name,
                promptSnippet: tool.promptSnippet,
                promptGuidelines: tool.promptGuidelines,
                parameters: tool.parameters,
                outputSchema: tool.outputSchema,
                constrainedSampling: tool.constrainedSampling,
                hasExecute: typeof tool.execute === "function",
                renderCall: tool.renderCall === undefined ? "<undefined>" : typeof tool.renderCall,
            };
        })()"#,
    );
    let expected_definition = &expected["readDefinition"];
    assert_eq!(definition["name"], expected_definition["name"]);
    assert_eq!(
        definition["promptSnippet"],
        expected_definition["promptSnippet"]
    );
    assert_eq!(
        definition["promptGuidelines"],
        expected_definition["promptGuidelines"]
    );
    assert_eq!(
        definition["parameters"],
        product_tools["read"]["parameters"]
    );
    assert_eq!(
        definition["outputSchema"],
        expected_definition["outputSchema"]
    );
    assert_eq!(
        definition["constrainedSampling"],
        expected_definition["constrainedSampling"]
    );
    assert_eq!(definition["hasExecute"], json!(true));
    assert_eq!(definition["renderCall"], json!("<undefined>"));
}
