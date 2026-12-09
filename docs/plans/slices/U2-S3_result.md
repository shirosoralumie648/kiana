# U2-S3 Desktop search, review, and context

## Implemented

- `WorkbenchSearch` bundles the six-category Search Everywhere palette and workspace find and replace. Search Everywhere highlights fuzzy matches, prioritizes recent selections, and uses the active source file or a discovered source file to call `workspace/symbol` in a trusted startup Space. Workspace find renders the daemon's grouped results, converts UTF-8 match offsets for editor navigation, and can load neighboring lines on demand.
- Workspace replace previews the daemon-generated patches and revalidates the preview with the source file ETags. Confirmation submits the reviewed files and ETags. The undo toast sends the daemon's `undo_token` to `/replace/undo`. Find supports regex, case, and glob filters. The daemon's replace contract performs literal, case-sensitive replacement, and the UI uses its search route to select files for a replacement glob.
- `ChangesDiffPanel` groups changes by logical area, Changelist, or Work. It shows unified and split diffs with `@pierre/diffs`, per-file additions and deletions, and file-level verification markers. Hunk accept, stage, revert, and unstage use the daemon's hunk IDs and return a ten-second undo action. Review comments include the old or new line and are batched with deduplicated `diff_hunk` anchors. Blame uses the daemon's line ranges. The local commit drawer sends explicit file selections with Secret Shield enabled and marks file or message locations returned in HTTP 422.
- Four-layer acceptance renders Build, Unit Test, Independent Verify, and Acceptance. Failed checks, a stale or failed independent verdict, and spec/test conflicts withhold Accepted. The panel can show both the frozen-spec references and test reproduction evidence. Context X-Ray projects the flattened daemon event into five token buckets, the cache hit rate, and seven prompt layers. It applies pin, unpin, and memory exclusion state after the daemon acknowledges each change, and exposes typed callbacks for `/compact` and `/handoff`.
- The keymap store defaults to JetBrains and can switch to VS Code during use. The complete double-Shift gesture must fit within 300 ms. A modified or repeated key, typing, pointer input, focus loss, or composition cancels the gesture. The store persists the selected keymap and layout preset, and the search wrapper exposes actions for the host to route to editor and tool windows.

## Desktop integration status

The current desktop shell still imports its legacy search component, and the live workspace still mounts its legacy Git panels. The new search, keymap, layout, and Git review components are available for those callers to mount. The existing acceptance panel is mounted, with legacy run and submission evidence shown as labeled fallbacks when explicit build and unit results are absent. The current Work projection supplies independent verdict and settlement, while explicit check evidence and spec/test references still need to reach the panel. The existing Context X-Ray call sites supply locale and availability. The active Space, live context event, and slash-command callbacks still need to reach the panel. The local IDE API has pin and memory exclusion routes, and the live RPC dispatcher has no equivalent built-in slash action for these two commands. Per-Work changes and file verification can be supplied from file-specific footprint evidence.

Those caller and projection files sit outside the U2-S3 writable paths. Component tests mounted the new surfaces directly and used recorded wire shapes and injected transports. Native desktop interaction and real Git mutations remain unverified for this slice.

## Verification

| Command | Result |
| --- | --- |
| `npx tsc --noEmit` from `desktop/ui` | Passed |
| `npx vite build --outDir /tmp/dist-u2-s3` from `desktop/ui` | Passed. Vite reported bundle-size and external-output-directory warnings. |
| `npx vitest run tests/unit/search_diff_keymap.test.ts` from `desktop/ui` | 21 passed |
| `npm test` from `desktop/ui` | 84 Node tests and 67 component tests passed |
| `PYTHONDONTWRITEBYTECODE=1 python3 scripts/check_desktop_isolation.py` | Passed |

The typecheck, build and focused tests passed in the requested order. An earlier typecheck caught concurrent U2-S2 editor changes in progress. The rerun cleared those diagnostics. Focused coverage includes shortcut boundaries, keymap and layout preferences, the acceptance gate, Context X-Ray updates, daemon search and replace payloads, undo actions, batched review comments, blame navigation, and Secret Shield locations.
