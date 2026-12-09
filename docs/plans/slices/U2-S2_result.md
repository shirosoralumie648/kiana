# U2-S2 editor and shared LSP

## Delivered in the slice

- `SplitContainer` composes pinned file tabs, middle-click and keyboard closing, right and down splitting by command or drag, a symbol picker, and Structure and Problems & Verification. Open views of the same file share its buffer and one Monaco model. Monaco provides multi-cursor editing, folding, sticky scroll, and Islands theme colors. Binary files and truncated previews are read-only.
- `LspBridge` uses the U2-S1 ticket endpoint and sends the file URI handshake before WebSocket JSON-RPC frames. It falls back to bearer-authenticated HTTP, using the daemon's explicit URI wrapper for workspace symbols. Hover, definition, implementation, references, document symbols, and workspace symbols are wired. The UI keeps positional queries on saved buffers so results match the disk text.
- Monaco emits document notifications on the WebSocket. Changes are incremental and batch after 120 ms. The editor sends `didSave` after a successful ETag-protected PUT. Shared model ownership keeps the document open until the last view closes.
- The editor store refreshes clean files on filesystem and footprint events. Dirty buffers retain the original base, local draft, and current disk revision on conflict. The conflict controls load disk, rebase the local draft, or open an editable comparison against the disk and common base. A further revision change preserves the merge draft and requires a refreshed comparison before it can be applied.
- Agent decorations consume `agent_hunks` and `cockpit.file_touch`. The editor shows available worker and step information and can use a matching decision summary supplied by the caller. Selection and diagnostic actions construct inclusive `file_range` anchors for chat references, rewrite requests, review notes, and diagnostic repair.

## Integration and host limitations

- The live desktop still mounts `LiveFileEditor` through `desktop/ui/src/ide/liveWorkspace.tsx`. Both that factory and its caller, `desktop/ui/src/ide/LiveWorkbench.tsx`, are outside this slice's writable paths. The new `SplitContainer` was mounted in the focused component test. Desktop integration needs to mount it per Space, forward file-open requests and daemon events, and connect its reference and steering callbacks to the active session.
- U2-S1 computes all six queries from disk and ignores editor lifecycle notifications. Capability flags report completion and resolve, type definition, rename and prepare, code actions, and live diagnostics as unavailable. The Problems view shows that state. Its diagnostic rows and Monaco markers can consume supplied diagnostics.
- U2-S1 footprint records supply line ranges and optional worker, step, and decision identifiers. They carry neither a reversible patch identifier nor the decision summary text. The gutter's revert control requires a revision-checked callback supplied by the caller and is disabled without one. Direct footprint reversal is pending.

## Verification

| Check | Result |
| --- | --- |
| `npx tsc --noEmit && npx vite build --outDir /tmp/dist-u2-s2 && npx vitest run tests/unit/editor_lsp.test.ts` from `desktop/ui` | Passed. Vite reported chunk-size warnings. The focused suite passed 12 tests, covering all six request mappings, ticketed notification order, HTTP fallback, ETag transitions, gutter and anchor construction, and a mounted split/conflict flow with a Monaco test double. |
| Vite in-memory build using `SplitContainer.tsx` as the entry | Passed. This includes the new component graph independently of the existing live workbench entry. |
| `npm test` from `desktop/ui` | Passed. 84 Node tests and 67 Vitest tests. |
| `PYTHONDONTWRITEBYTECODE=1 python3 scripts/check_desktop_isolation.py` | Passed. |
| `PYTHONDONTWRITEBYTECODE=1 python3 crates/kiana-host/tests/http_lsp.py /data/cargo-target/debug/kiana-host` | Passed the host HTTP and ticketed WebSocket fixture. |
| TypeScript bridge against `/data/cargo-target/debug/kiana-host` with a disposable stdio LSP fixture | All six queries passed on both HTTP and WebSocket. WebSocket issued one ticket request and no HTTP query fallback. One language-server process handled both transports, and the server did not receive the unsaved edit. |

The new live workbench route and real browser interaction remain unverified.
