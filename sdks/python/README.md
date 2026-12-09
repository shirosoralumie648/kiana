# `kiana-sdk` (Python)

Official pure-standard-library Python 3.10+ SDK for driving the `kiana` CLI programmatically over the headless `stream-json` JSONL protocol.

## Quickstart

By default, `KianaOptions()` enforces a **safe read-only baseline** (`--permission-mode read-only`). Pass `capabilities` or `permission_mode` explicitly to enable workspace writes or execution.

```python
from kiana_sdk import KianaClient, KianaOptions, assert_result_ok

answer = KianaClient.prompt(KianaOptions(), "Summarize this repository")
ok = assert_result_ok(answer.result)
print(ok.session_id, answer.text)
```

## Multi-Turn Session, Streaming & Permission Callbacks

```python
from kiana_sdk import (
    CapabilitiesConfig,
    KianaClient,
    KianaOptions,
    PermissionOutcome,
)

options = KianaOptions(
    cwd="/path/to/repo",
    capabilities=CapabilitiesConfig.workspace_execute(),
    on_permission=lambda req, _cancel: (
        PermissionOutcome.allow()
        if req.tool_name == "read"
        else PermissionOutcome.deny("Writes require manual review")
    ),
    on_stderr_line=lambda line: print("[kiana stderr]", line),
)

with KianaClient.connect(options) as session:
    print("Session ID:", session.session_id)
    query = session.query("Inspect README.md")
    for delta in query.iter_text_deltas():
        print(delta, end="", flush=True)
    result = query.result()
```

## Multimodal Input, Structured Output & Custom Tools

- Pass `[TextBlock("Explain screenshot"), ImageBlock.from_bytes("image/png", raw_bytes)]` to `query()` / `prompt()`.
- Call `KianaClient.prompt_structured(options, prompt, schema=...)` to assert success and extract `structured_output`.
- Declare host tools as `ToolDefinition` entries in `InitializeRequest(host_tools=[...])`. Supply callbacks under the same names in `tool_handlers` to handle `call_host_tool` requests.
- Call `session.run_turn(prompt)` (or `query.collect_turn()`) for an aggregated `TurnSummary`.

## Semantic Exceptions & `CiExitCode`

All exceptions inherit from `KianaSdkError` and expose `.ci_exit_code` (`CiExitCode` `IntEnum`: `0 / 2 / 3 / 4 / 5 / 130`):

- `0`: `CiExitCode.SUCCESS`
- `2`: `CiExitCode.USAGE_OR_CONFIG_ERROR` (`KianaConfigError`, `KianaBinaryNotFoundError`, `KianaProtocolError`, `KianaUnsupportedProtocolError`)
- `3`: `CiExitCode.AUTH_ERROR` (`KianaAuthError`)
- `4`: `CiExitCode.PERMISSION_DENIED` (`KianaPermissionError`)
- `5`: `CiExitCode.BUDGET_OR_TIMEOUT_EXCEEDED` (`KianaBudgetError`, `KianaTimeoutError`)
- `130`: `CiExitCode.INTERRUPTED` (`KianaCancelledError`)

## Tests

```bash
python3 -m unittest discover -s sdks/python/tests -v
```
