import assert from "node:assert/strict";
import { readFileSync, rmSync, statSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { createAgentDirectory, startCredentialBroker } from "./credential-broker.ts";

test("agent credentials contain only the selected provider and a public placeholder", () => {
	const directory = createAgentDirectory(process.getuid(), process.getgid(), "fixture", "http://127.0.0.1:9000");
	try {
		const auth = join(directory, "auth.json");
		const models = join(directory, "models.json");
		assert.equal(statSync(auth).mode & 0o777, 0o600);
		assert.equal(statSync(models).mode & 0o777, 0o600);
		assert.deepEqual(JSON.parse(readFileSync(auth, "utf8")), {
			fixture: { type: "api_key", key: "kiana-eval-loopback" },
		});
		assert.deepEqual(JSON.parse(readFileSync(models, "utf8")), {
			providers: { fixture: { baseUrl: "http://127.0.0.1:9000", apiKey: "kiana-eval-loopback" } },
		});
	} finally {
		rmSync(directory, { recursive: true, force: true });
	}
});

test("broker requires an HTTPS chat endpoint without embedded authentication", async () => {
	for (const [api, baseUrl] of [
		["openai-completions", "http://provider.invalid/v1"],
		["openai-completions", "https://user:password@provider.invalid/v1"],
		["openai-completions", "https://provider.invalid/v1?credential=sample"],
		["unregistered-api", "https://provider.invalid/v1"],
	]) {
		await assert.rejects(startCredentialBroker({ id: "fixture", api, baseUrl }), /supported HTTPS API-key chat endpoint/);
	}
});

