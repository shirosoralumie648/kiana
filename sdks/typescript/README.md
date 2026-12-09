# `@kiana/sdk` (TypeScript)

Official zero-dependency TypeScript SDK for driving the `kiana` CLI programmatically over the headless `stream-json` JSONL protocol (Node.js 22+).

## Quickstart

By default, `@kiana/sdk` enforces a **safe read-only baseline** (`--permission-mode read-only`). Pass `capabilities` or `permissionMode` explicitly to enable workspace writes or execution.

```ts
import { assertResultOk, KianaClient } from "@kiana/sdk";

const answer = await KianaClient.prompt({}, "Summarize this codebase");
const ok = assertResultOk(answer.result);
console.log(ok.session_id, answer.text);
```

## Streaming `textDeltas()` & Session Control

```ts
import { KianaClient, denyPermission, allowPermission } from "@kiana/sdk";

const session = await KianaClient.connect({
  cwd: process.cwd(),
  capabilities: { writeWorkspace: true, execute: true },
  onPermission: async (req) =>
    req.tool_name === "read" ? allowPermission() : denyPermission("Writes need review"),
  onStderrLine: (line) => console.error("[kiana stderr]", line),
});

try {
  console.log("Session ID:", session.sessionId);

  const query = await session.query("Explain src/index.ts");
  for await (const delta of query.textDeltas()) {
    process.stdout.write(delta);
  }
  await query.result();
} finally {
  await session.close();
}
```

## Structured Output, Multimodal Blocks & Custom Tools

- `KianaClient.promptStructured<T>(options, input, schema)` parses `structured_output` and throws a semantic `KianaSdkError` if `result.is_error` is true.
- Pass `[{ type: "text", text: "..." }, { type: "image", media_type: "image/png", data: base64 }]` as `input`.
- Declare host tools in `initialize.host_tools` with a name, description, and `inputSchema`. Supply callbacks under the same names in `toolHandlers` to handle `call_host_tool` requests.
- Call `session.runTurn(input)` (or `query.collectTurn()`) for an aggregated `TurnSummary` (`text`, `thinking`, `bashOutput`, `toolCalls`, `permissionEvents`, `result`).

## Semantic Errors & `CiExitCode`

All errors inherit from `KianaSdkError` and expose `.ciExitCode` aligned with the headless CI contract:

| Exit Code | Enum | Error Class |
| :---: | --- | --- |
| `0` | `CiExitCode.Success` | — |
| `2` | `CiExitCode.UsageOrConfigError` | `KianaConfigError`, `KianaBinaryNotFoundError`, `KianaProtocolError`, `KianaUnsupportedProtocolError` |
| `3` | `CiExitCode.AuthError` | `KianaAuthError` |
| `4` | `CiExitCode.PermissionDenied` | `KianaPermissionError` |
| `5` | `CiExitCode.BudgetOrTimeoutExceeded` | `KianaBudgetError`, `KianaTimeoutError` |
| `130` | `CiExitCode.Interrupted` | `KianaCancelledError` |

## Build & Tests

```bash
npm run build
npm test
```
