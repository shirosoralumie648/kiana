import { chownSync, closeSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { request as httpsRequest } from "node:https";
import { join } from "node:path";

const requestLimit = 16 * 1024 * 1024;
const dummyKey = "kiana-eval-loopback";
const routes = new Map([
	["anthropic-messages", "/messages"],
	["openai-completions", "/chat/completions"],
	["openai-responses", "/responses"],
]);

export type BrokerModel = Readonly<{ id: string; api: string; baseUrl: string }>;

function readKey(): string {
	const bytes = readFileSync(0);
	try {
		if (bytes.length === 0 || bytes.length > 4096 || bytes.some((byte) => byte < 33 || byte > 126)) {
			throw new Error("Docker evaluation received an invalid API key.");
		}
		return bytes.toString("ascii");
	} finally {
		bytes.fill(0);
		closeSync(0);
	}
}

function endpointFor(model: BrokerModel): { route: string; upstream: URL } {
	const route = routes.get(model.api);
	const upstream = new URL(model.baseUrl);
	if (!route || upstream.protocol !== "https:" || upstream.username || upstream.password || upstream.search || upstream.hash) {
		throw new Error("Docker evaluation requires a supported HTTPS API-key chat endpoint.");
	}
	upstream.pathname = upstream.pathname.replace(/\/+$/, "") + route;
	return { route, upstream };
}

function reject(response: ServerResponse, status: number, message: string): void {
	if (response.headersSent) {
		response.destroy();
		return;
	}
	response.writeHead(status, { "content-type": "application/json" });
	response.end(JSON.stringify({ error: { message } }));
}

async function readBody(request: IncomingMessage): Promise<{ model?: unknown } | undefined> {
	const chunks: Buffer[] = [];
	let size = 0;
	for await (const chunk of request) {
		size += chunk.length;
		if (size > requestLimit) return undefined;
		chunks.push(chunk);
	}
	try {
		return JSON.parse(Buffer.concat(chunks).toString("utf8"));
	} catch {
		return undefined;
	}
}

function sendUpstream(upstream: URL, request: IncomingMessage, response: ServerResponse, api: string, key: string, body: Buffer): void {
	const headers: Record<string, string | number> = {
		"content-length": body.length,
		"content-type": "application/json",
		accept: "text/event-stream, application/json",
	};
	if (api === "anthropic-messages") {
		headers["x-api-key"] = key;
		headers["anthropic-version"] = "2023-06-01";
		const beta = request.headers["anthropic-beta"];
		if (typeof beta === "string") headers["anthropic-beta"] = beta;
	} else {
		headers.authorization = `Bearer ${key}`;
	}
	const upstreamRequest = httpsRequest(upstream, { method: "POST", headers, timeout: 120_000 }, (result) => {
		const status = result.statusCode ?? 502;
		if (status < 200 || status >= 300) {
			result.resume();
			reject(response, status >= 400 ? status : 502, "The selected upstream model rejected the evaluation request.");
			return;
		}
		response.writeHead(status, { "content-type": result.headers["content-type"] ?? "application/json" });
		result.on("error", () => response.destroy());
		result.pipe(response);
	});
	upstreamRequest.on("timeout", () => upstreamRequest.destroy());
	upstreamRequest.on("error", () => reject(response, 502, "The selected upstream model connection failed."));
	response.on("close", () => upstreamRequest.destroy());
	upstreamRequest.end(body);
}

/** Holds the key in the bootstrap process, with no key in files, environment or child stdio. */
export async function startCredentialBroker(model: BrokerModel) {
	const { route, upstream } = endpointFor(model);
	const key = readKey();
	const server = createServer((request, response) => {
		if (request.method !== "POST" || request.url !== route) {
			reject(response, 404, "This model route is unavailable.");
			return;
		}
		void readBody(request).then((value) => {
			if (!value || value.model !== model.id) {
				reject(response, 400, "Only the selected model can be evaluated.");
				return;
			}
			sendUpstream(upstream, request, response, model.api, key, Buffer.from(JSON.stringify(value)));
		}).catch(() => reject(response, 400, "Invalid model request."));
	});
	await new Promise<void>((resolve, reject) => {
		server.once("error", reject);
		server.listen(0, "127.0.0.1", resolve);
	});
	const address = server.address();
	if (!address || typeof address === "string") throw new Error("No credential broker address.");
	return {
		origin: `http://127.0.0.1:${address.port}`,
		route,
		upstream: upstream.href,
		close() {
			server.close();
			server.closeAllConnections();
		},
	};
}

/** Give the sandbox only public routing settings and a non-secret placeholder. */
export function createAgentDirectory(uid: number, gid: number, provider: string, origin?: string): string {
	const directory = mkdtempSync("/tmp/kiana-eval-agent-");
	if (origin) {
		const settings = {
			"auth.json": { [provider]: { type: "api_key", key: dummyKey } },
			"models.json": { providers: { [provider]: { baseUrl: origin, apiKey: dummyKey } } },
		};
		for (const [name, contents] of Object.entries(settings)) {
			const path = join(directory, name);
			writeFileSync(path, JSON.stringify(contents), { mode: 0o600, flag: "wx" });
			chownSync(path, uid, gid);
		}
	}
	chownSync(directory, uid, gid);
	return directory;
}
