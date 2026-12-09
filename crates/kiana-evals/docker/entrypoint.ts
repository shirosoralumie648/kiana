import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { chmodSync, existsSync, lchownSync, lstatSync, mkdtempSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createAgentDirectory, startCredentialBroker } from "./credential-broker.ts";

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const variant = process.env.KIANA_EVAL_VARIANT;

function parseId(name: string, minimum = 1): number {
	const value = Number(process.env[name]);
	if (!Number.isSafeInteger(value) || value < minimum) throw new Error(`${name} has an invalid user or group ID.`);
	return value;
}

const sandboxUid = parseId("KIANA_EVAL_SANDBOX_UID");
const sandboxGid = parseId("KIANA_EVAL_SANDBOX_GID");

function assertDirectoryEntries(path: string, expectedEntries: readonly string[]): void {
	const actual = readdirSync(path).sort();
	const expected = [...expectedEntries].sort();
	if (JSON.stringify(actual) !== JSON.stringify(expected)) {
		throw new Error(`Unexpected eval image contents in ${path}: ${actual.join(", ")}`);
	}
}

function assertWorkspace(): void {
	assertDirectoryEntries("/repo", ["node_modules", "package.json", "packages", "vitest.base.ts"]);
	assertDirectoryEntries("/repo/packages", ["evals"]);
	assertDirectoryEntries("/repo/packages/evals", ["docker", "evals", "package.json", "src", "vitest.evals.config.ts"]);
	const codingAgentDir = "/repo/node_modules/@earendil-works/kiana-coding-agent";
	for (const name of ["package.json", "dist/index.js"]) {
		if (!existsSync(join(codingAgentDir, name))) throw new Error(`Installed coding-agent is missing ${name}.`);
	}
	const internalScope = "/repo/node_modules/@earendil-works";
	for (const packageName of readdirSync(internalScope)) {
		if (packageName === "kiana-coding-agent") continue;
		const packageDirectory = join(internalScope, packageName);
		for (const entry of readdirSync(packageDirectory, { withFileTypes: true })) {
			if (
				(entry.isDirectory() && ["docs", "examples", "src", "test", "tests"].includes(entry.name)) ||
				(entry.isFile() && /^(?:readme|changelog)(?:\..+)?$/i.test(entry.name))
			) {
				throw new Error(`Internal dependency documentation is model-visible: ${packageName}/${entry.name}`);
			}
		}
	}
	if (variant === "without_docs") {
		for (const name of ["README.md", "CHANGELOG.md", "docs", "examples"]) {
			if (existsSync(join(codingAgentDir, name))) throw new Error(`without_docs contains coding-agent ${name}.`);
		}
		return;
	}
	if (variant !== "with_docs") throw new Error("Eval image has no valid KIANA_EVAL_VARIANT.");
	for (const path of [
		join(codingAgentDir, "README.md"),
		join(codingAgentDir, "CHANGELOG.md"),
		join(codingAgentDir, "docs/models.md"),
		join(codingAgentDir, "examples/README.md"),
	]) {
		if (!existsSync(path) || readFileSync(path).length === 0) throw new Error(`Missing documentation: ${path}`);
	}
}

function chownTree(path: string, uid: number, gid: number): void {
	const stats = lstatSync(path);
	if (stats.isDirectory() && !stats.isSymbolicLink()) {
		for (const entry of readdirSync(path)) chownTree(join(path, entry), uid, gid);
	}
	lchownSync(path, uid, gid);
}

function assertRootOnly(path: string): void {
	const stats = statSync(path);
	if (stats.uid !== 0 || (stats.mode & 0o077) !== 0) {
		throw new Error(`Evaluator source must be readable only by root: ${path}`);
	}
}

function assertSandboxCannotRead(path: string): void {
	const method = statSync(path).isDirectory() ? "readdirSync" : "readFileSync";
	const probe = spawnSync(process.execPath, ["--eval", `require("node:fs").${method}(${JSON.stringify(path)})`], {
		uid: sandboxUid,
		gid: sandboxGid,
		stdio: "ignore",
	});
	if (probe.status === 0) throw new Error(`The model-facing user can read evaluator source: ${path}`);
}

assertWorkspace();
const evalRoot = "/repo/packages/evals/evals";
for (const path of [
	evalRoot,
	"/repo/packages/evals/src",
	"/repo/packages/evals/docker",
	"/repo/packages/evals/vitest.evals.config.ts",
	"/repo/vitest.base.ts",
]) {
	assertRootOnly(path);
	assertSandboxCannotRead(path);
}
const codingAgentEntry = fileURLToPath(import.meta.resolve("@earendil-works/kiana-coding-agent"));
if (codingAgentEntry !== "/repo/node_modules/@earendil-works/kiana-coding-agent/dist/index.js") {
	throw new Error(`Eval does not resolve kiana-coding-agent from dist: ${codingAgentEntry}`);
}

const require = createRequire(import.meta.url);
const vitestCli = resolve(dirname(require.resolve("vitest/package.json")), "vitest.mjs");
const inputArgs = process.argv.slice(2);
const discover = inputArgs.includes("--discover");
const vitestArgs = inputArgs.filter((argument) => argument !== "--discover");
const evalFiles = vitestArgs.filter((argument) => argument.endsWith(".eval.ts"));
if (evalFiles.length === 0) throw new Error("The container runner requires an explicit eval file.");

for (const evalFile of evalFiles) {
	assertRootOnly(evalFile);
	assertSandboxCannotRead(evalFile);
}

const commandArgs = discover
	? [vitestCli, "list", "--config", "vitest.evals.config.ts", ...vitestArgs, "--json=/artifacts/discovered-tests.json"]
	: [
			vitestCli,
			"run",
			"--config",
			"vitest.evals.config.ts",
			...vitestArgs,
			"--reporter=vitest-evals/reporter",
			"--reporter=json",
			"--outputFile=/artifacts/vitest.json",
		];
async function main(): Promise<number> {
	const provider = process.env.KIANA_PROVIDER;
	const modelId = process.env.KIANA_MODEL;
	if (!provider || !modelId) throw new Error("Legacy evaluation requires a provider and model.");
	let broker: Awaited<ReturnType<typeof startCredentialBroker>> | undefined;
	try {
		if (!discover) {
			const { ModelRuntime } = await import("@earendil-works/kiana-coding-agent");
			const catalog = await ModelRuntime.create({ modelsPath: null, allowModelNetwork: false });
			const model = catalog.getModel(provider, modelId);
			if (!model) throw new Error(`Legacy evaluation model not found: ${provider}/${modelId}`);
			broker = await startCredentialBroker(model);
		}
		const agentDir = createAgentDirectory(sandboxUid, sandboxGid, provider, broker?.origin);
		chownTree("/artifacts", sandboxUid, sandboxGid);
		const env = {
			...process.env,
			HOME: "/tmp/kiana-eval-bootstrap",
			USERPROFILE: "/tmp/kiana-eval-bootstrap",
			KIANA_CODING_AGENT_DIR: agentDir,
			KIANA_EVAL_CONTAINER: "1",
		};
		if (broker) Object.assign(env, legacyFetchEnvironment(broker));
		process.umask(0o022);
		// The retired harness starts with privilege to load the judges, then drops permanently.
		const child = spawn(process.execPath, commandArgs, {
			cwd: packageRoot,
			stdio: ["ignore", "inherit", "inherit"],
			env,
		});
		const [status] = await once(child, "close");
		return status ?? 1;
	} finally {
		broker?.close();
	}
}

function legacyFetchEnvironment(broker: { origin: string; route: string; upstream: string }) {
	const directory = mkdtempSync("/tmp/kiana-eval-hook-");
	const hook = join(directory, "legacy-fetch.ts");
	writeFileSync(hook, readFileSync(new URL("./legacy-fetch.ts", import.meta.url)), { mode: 0o444, flag: "wx" });
	chmodSync(directory, 0o755);
	return {
		NODE_OPTIONS: `--import=${hook}`,
		KIANA_EVAL_LEGACY_UPSTREAM: broker.upstream,
		KIANA_EVAL_LEGACY_BROKER: broker.origin + broker.route,
	};
}

const status = await main();

const artifactUid = process.env.KIANA_EVAL_ARTIFACT_UID;
const artifactGid = process.env.KIANA_EVAL_ARTIFACT_GID;
if (artifactUid !== undefined && artifactGid !== undefined) {
	chownTree("/artifacts", parseId("KIANA_EVAL_ARTIFACT_UID", 0), parseId("KIANA_EVAL_ARTIFACT_GID", 0));
}
process.exit(status);
