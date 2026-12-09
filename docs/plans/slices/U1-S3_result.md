# U1-S3 live desktop workbench

The desktop workbench now connects to the staged U1-S1 HTTP host and opens native folders as Spaces. The live Chromium tests exercised the browser client, Monaco, Pierre diffs, two Ghostty PTYs, and a forced daemon restart. Work-free chat completion and Ghostty rendering under the native Tauri CSP remain blocked by the staged host and the existing native configuration, respectively.

## Implementation

- `src/api/kianaClient.ts` discovers the Tauri endpoint through `get_daemon_endpoint` or uses `VITE_KIANA_DAEMON_URL` and `VITE_KIANA_HOST_TOKEN` in browser development. The client checks `/healthz`, negotiates RPC schema 3, and implements Space listing and opening, tree, file reads and ETag writes, file operations, Git status and diff, and PTY creation. It uses short-lived tickets for event and PTY WebSockets and keeps the bearer out of WebSocket URLs.
- The IDE event socket resumes from its last applied sequence and reloads the foreground snapshot and latest IDE event page when the host requests a resnapshot. The authorized `sessions.subscribe` SSE response on `/rpc?stream=1` supplies a separate WP21 sequence for session events. The workbench is writable once both streams are ready and the selected Space is registered. It retains the editor draft, hunk notes, and conversation state during reconnect, with one read-only notice in the mission strip.
- The welcome screen opens a folder through the Tauri picker or the browser path dialog. The code workspace exposes the composer immediately after opening a Space. Agent Mode is the default, and Work Mode exposes projected Works and requests a focus lease when sending into a selected Work. The footer shows requested and effective thinking effort when the protocol reports those values. The non-blocking model panel gives host-side setup examples for Ollama, an OpenAI-compatible gateway, and provider credentials.
- The cockpit consumes flat `cockpit.exec_cell` and `cockpit.decision` events, folds consecutive exploration, marks stale decision evidence, and sends corrections with decision or diff-hunk anchors. Approval cards load the live `detail.read` view and use `approval.decide` with the displayed `decision_seq`, optional denial reason, and scope when supplied. The UI uses the host’s displayable preview fields and keeps tool arguments out of frontend logs.
- The IDE uses Monaco for editing, handles ETag conflicts without overwriting a dirty buffer, and renders grouped Git changes with `@pierre/diffs`. Hunk drafts retain their file and hunk identifiers. Ghostty opens multiple real shells through the ticketed PTY WebSockets and handles binary output, input, resize, and exit frames.

## Staged host limits

- A fresh host returns `focus.resolution: "none"` and an empty Work projection. Its reply to `session.prompt` at epoch `0` is `E_CONFLICT` with `data.reason: "focus_epoch_mismatch"`. The HTTP protocol requires an existing Work focus for that call. `focus.use` requires an existing Work, and `steer` queues input without starting an idle turn. The composer preserves the rejected draft and displays the host restriction. A successful assistant turn and a live pending approval decision were therefore outside the verified path. The Playwright probe sent the approval CAS request and got the expected `E_NOT_FOUND` for an absent approval.
- The HTTP agent session uses the host’s startup directory. Opening another Space enables its filesystem, Git, and terminal surfaces. Session prompts and workspace-relative steering in the UI require the known startup Space. The staged HTTP runtime exposes no provider mutation or Agent/Work mode setter. Model guidance uses the host’s configuration and credentials, and the effort display leaves unreported values blank.
- The native Tauri endpoint discovery was exercised with a browser IPC shim connected to the real host. In a Chromium reproduction of the checked-in native CSP, Ghostty’s `data:` WASM fetch and WebAssembly instantiation were blocked. Browser Ghostty worked against the real PTY. The native CSP is outside this slice’s writable paths.

## Verification

Host `/tmp/kiana-host-u1s1` SHA-256 `7692eb9d0180661de2598bb10040d0a86aefe75a4be6547eb6df152861fa93f2`. The tests started it on `127.0.0.1:0` with an isolated workspace, agent directory, and temporary bearer token. No Cargo command or Git write command was used.

| Command | Result |
| --- | --- |
| `npm run build` | Exit 0. Vite reported its chunk-size warning. |
| `npm test` | Exit 0. 84 Node tests and 34 component tests passed. |
| `npm run check:branding` | Exit 0. Zero upstream branding or telemetry matches in `src` or `dist`. |
| `python3 scripts/check_desktop_isolation.py` | Exit 0. `OK: desktop remains isolated` |
| `python3 scripts/check_i18n_catalog.py` | Exit 0. `OK: i18n catalogs agree` |
| `python3 crates/kiana-host/tests/http_live.py /tmp/kiana-host-u1s1` | Exit 0. Five real-process checks passed. |
| `env -u NO_COLOR PLAYWRIGHT_BROWSERS_PATH=/tmp/kiana-u1s3-playwright npm run test:e2e -- --reporter=line` | Exit 0. Seven passed in 42.1 seconds, including four tests against the staged host. |

### Real-process smoke output

```text
PASS exact real-process handshake and non-loopback bind rejection
PASS local pairing and single-use code
PASS health, bearer and Origin checks, CORS, v3 handshake and anchored steer
PASS Space metadata, Git status/diff, atomic save, ETag conflict, file ops, path isolation, WS and SSE replay
PASS PTY ticket, cwd confinement, input/output, resize, secret filtering and exit status
```

The browser transport test opened a Space, listed its tree, read and saved a file, got `E_ETAG_CONFLICT` for a stale write, received a positive `workspace.fs_changed` sequence, exercised all file operations, read Git status and diff hunks, received anchored `steer` acknowledgement, resized a PTY to 33 rows × 99 columns, and received exit code 7. The workbench test rendered a real hunk, drove two Ghostty tabs, killed the daemon, verified a single read-only notice and disabled writes, observed resnapshot and reconnect, then saved the retained Monaco draft to disk. It also confirmed the hunk note survived the outage.
