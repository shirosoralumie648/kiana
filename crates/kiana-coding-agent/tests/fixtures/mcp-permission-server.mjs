import { createInterface } from "node:readline";

const mode = process.env.KIANA_MCP_PERM_MODE ?? "allow";
const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
const decide = {
	name: "decide",
	inputSchema: {
		type: "object",
		properties: {
			tool_name: { type: "string" },
			input: { type: "object" },
			tool_use_id: { type: "string" },
		},
		required: ["tool_name", "input"],
	},
};

function textResult(text) {
	return { content: [{ type: "text", text }] };
}

function permissionResult(input) {
	switch (mode) {
		case "allow":
			return textResult(JSON.stringify({ behavior: "allow", updatedInput: input ?? {} }));
		case "error_allow":
			return { ...textResult(JSON.stringify({ behavior: "allow", updatedInput: input ?? {} })), isError: true };
		case "allow_updated": {
			const updatedInput = JSON.parse(process.env.KIANA_MCP_PERM_UPDATED_INPUT ?? "{}");
			return textResult(JSON.stringify({ behavior: "allow", updatedInput }));
		}
		case "deny":
			return textResult(JSON.stringify({ behavior: "deny", message: "blocked by mcp", interrupt: false }));
		case "non_text":
			return {
				content: [{
					type: "image",
					mimeType: "image/png",
					data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYGAAAAAEAAH2FzhVAAAAAElFTkSuQmCC",
				}],
			};
		case "bad_json":
			return textResult("{not-json");
		default:
			throw new Error(`Unknown KIANA_MCP_PERM_MODE: ${mode}`);
	}
}

for await (const line of lines) {
	const message = JSON.parse(line);
	if (!("id" in message)) continue;
	const response = { jsonrpc: "2.0", id: message.id };
	if (message.method === "initialize") {
		response.result = {
			protocolVersion: "2025-06-18",
			capabilities: { tools: {} },
			serverInfo: { name: "mcp-permission-fixture", version: "1.0.0" },
		};
	} else if (message.method === "tools/list") {
		response.result = { tools: [decide] };
	} else if (message.method === "tools/call" && message.params?.name === decide.name) {
		response.result = permissionResult(message.params?.arguments?.input);
	} else if (message.method === "tools/call") {
		response.error = { code: -32602, message: "unknown tool" };
	} else if (message.method === "ping") {
		response.result = {};
	} else {
		response.error = { code: -32601, message: "not found" };
	}
	process.stdout.write(`${JSON.stringify(response)}\n`);
}
