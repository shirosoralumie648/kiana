import { spawn } from "node:child_process";
import { once } from "node:events";
import { createAgentDirectory, startCredentialBroker } from "./credential-broker.ts";

const uid = 65532;
const gid = 65532;
const binary = "/usr/local/bin/kiana";
const provider = process.env.KIANA_PROVIDER;
const id = process.env.KIANA_MODEL;
const api = process.env.KIANA_EVAL_API;
const baseUrl = process.env.KIANA_EVAL_UPSTREAM;
const live = provider && id && api && baseUrl;

async function main(): Promise<number> {
	if (!live) {
		const child = spawn(binary, ["--version"], { uid, gid, stdio: ["ignore", "inherit", "inherit"] });
		const [code] = await once(child, "close");
		return code ?? 1;
	}
	const broker = await startCredentialBroker({ id, api, baseUrl });
	try {
		const directory = createAgentDirectory(uid, gid, provider, broker.origin);
		const args = ["--print", "--no-session", "--no-tools", "--no-skills", "--no-extensions", "--offline", "--provider", provider, "--model", id];
		const thinking = process.env.KIANA_EVAL_THINKING;
		if (thinking) args.push("--thinking", thinking);
		const child = spawn(binary, args, {
			uid,
			gid,
			cwd: directory,
			stdio: ["pipe", "inherit", "inherit"],
			env: { PATH: process.env.PATH, HOME: directory, KIANA_CODING_AGENT_DIR: directory },
		});
		child.stdin.on("error", () => child.kill());
		child.stdin.end("Reply with exactly the single word Kiana. Do not use punctuation or formatting.\n");
		const [code] = await once(child, "close");
		return code ?? 1;
	} finally {
		broker.close();
	}
}

process.exitCode = await main();
