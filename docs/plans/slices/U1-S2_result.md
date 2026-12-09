# U1-S2 result

Implemented the SolidJS desktop workbench, Islands design kit, and seven Glass-Box Cockpit components. The workbench opens on a welcome page when it has no project or Work to display. The isolated Component Lab is available at `/?lab=1`.

## Implementation

- **Design system.** Ported the MIT theme resolver, palette data, and selected component primitives from `reference_project/opencode/packages/ui`. The [Kiana Islands theme](../../../desktop/ui/src/kit/theme/themes/kiana-islands.json) contains the §10.1 semantic tokens for both modes. Dark is the default. The picker includes Catppuccin, TokyoNight, GitHub, Nord, One Dark Pro, Gruvbox, Vesper, and Flexoki, plus high-contrast and color-vision-accessible palettes. Theme and language preferences persist locally. The kit includes Button, Badge, Card, Collapsible, Dialog, Tooltip, Tabs, ContextMenu, Toast, SplitPane, and Icon.
- **Workbench.** Added the main toolbar and left, right, and bottom tool strips, three keyboard-selectable layouts, docked drawers with pointer and keyboard resizing, and Code, Diff, and Review tabs. Search Everywhere opens with double Shift and filters files, Works, actions, and settings in the current context. The welcome page supports local folder selection, recent projects from the current session, and settings and daemon entry points. The folder contents can be read offline with a plain text preview and an optional read-only Monaco view. Existing Work, inbox, approvals, settings, sidecar recovery, artifact feedback, and diff review remain available through the Solid shell.
- **Cockpit and Lab.** Implemented Mission Pulse Bar, Plan and DAG, ExecCell grouping, Decision Card, Inline Approval Card, Four-Layer Acceptance, and Context X-Ray. The Lab exercises Dark, Light, long Chinese, 960 px, loading and empty, and error and offline. It contains interactions for plan notes, steering, reference navigation, approval and denial, and context pinning and exclusion. Run, Receipt, Verification, and Settlement have separate state. Acceptance requires a passing verdict for the current submission when versioned evidence is present.
- **Session surfaces.** Added cached Markdown rendering with escaped raw HTML and restricted link schemes, plus lazy unified and side-by-side syntax diff previews. The existing hunk-review and line-comment surface stays available. Monaco and Ghostty load on demand. Ghostty expects a terminal channel from the host integration.
- **Approvals and attribution.** The cockpit and approval center accept an approved command display string and relevant paths. Approval decisions carry the displayed decision sequence, and a conflict requires a fresh request review. Raw arguments do not appear in either view. The [desktop NOTICE](../../../desktop/ui/public/NOTICE) and bundled [dependency notices](../../../desktop/ui/public/licenses/) supply attribution within this slice's writable paths. The source and distribution scan checks the required upstream branding and telemetry signatures.

## Dependencies

| Purpose | Resolved packages |
| --- | --- |
| Application and design kit | `solid-js` 1.9.20, `vite-plugin-solid` 2.11.17, `tailwindcss` and `@tailwindcss/vite` 4.3.5, `@kobalte/core` 0.13.15 |
| Search, diff, and Markdown | `fuzzysort` 4.0.2, `@pierre/diffs` 1.7.2, `marked` 18.4.0 |
| Editor and terminal | `monaco-editor` 0.58.0, `ghostty-web` 0.4.0 |
| Test environments | `jsdom` 31.0.1, `@playwright/test` 1.65.2, existing Vitest 4.1.12 |

Removed the direct React and React DOM dependencies and their types. The desktop lockfile records the resolved dependencies. The production build emits a Vite size warning for some lazy editor, terminal, and syntax-highlighting chunks.

## Verification

| Check | Result |
| --- | --- |
| `cd desktop/ui && npm run build && npm test` | Passed. TypeScript and Vite production build, 77 Node tests, and 33 Vitest tests. |
| `cd desktop/ui && KIANA_CAPTURE_SCREENSHOTS=1 PLAYWRIGHT_BROWSERS_PATH=0 npm run test:e2e` | 3 Chromium tests passed against Vite preview. |
| `python3 scripts/check_desktop_isolation.py` | Passed. |
| `python3 scripts/check_i18n_catalog.py` | Passed. The English and Simplified Chinese keys and placeholders agree. |
| `python3 scripts/check_no_approve_in_shell.py` | Passed. |
| Slice source scan and `cd desktop/ui && npm run check:branding` | Passed. Zero matching upstream signatures in `src` and `dist`. |

Browser coverage includes the first run, local folder selection, read-only Monaco, Search Everywhere, layout and tool shortcuts, theme and locale switching, and all six Lab variants. A recorded foreground snapshot exercised the native-event adapter in Chromium and confirmed that a Work can open without optional project metadata. That test also covered safe Markdown, the split diff renderer, and the Review tab. The Lab and the recorded native snapshot supply fixture evidence.

### Screenshots

- Workbench [welcome](../../../desktop/ui/verification/u1-s2/welcome.png), [local folder](../../../desktop/ui/verification/u1-s2/workbench-local.png), and [read-only Monaco](../../../desktop/ui/verification/u1-s2/workbench-editor.png).
- Cockpit Lab [dark](../../../desktop/ui/verification/u1-s2/lab-dark.png), [light](../../../desktop/ui/verification/u1-s2/lab-light.png), [long Chinese](../../../desktop/ui/verification/u1-s2/lab-cjk.png), and [960 px](../../../desktop/ui/verification/u1-s2/lab-narrow.png).
- Cockpit Lab [loading](../../../desktop/ui/verification/u1-s2/lab-loading.png) and [offline read-only](../../../desktop/ui/verification/u1-s2/lab-offline.png). The empty and error substates are separately exercised in component tests.

## Host integration scope

The current native contract provides foreground Work, budget, receipt, verification, and recovery data. The workbench exposes UI and adapter slots for host-supplied worktrees, IDE and terminal data, structured cockpit projections, and their actions. The Lab exercises those controls with fixtures. The current desktop bridge provides raw approval arguments without a separate approved command preview, so native Allow Once remains disabled until the host supplies that preview. The Approval Center can still record a denial with a reason. Some pre-existing detailed Work and diagnostic labels retain their original copy.

Tauri packaging, a live daemon, and a live PTY were outside this browser validation. The work was confined to `desktop/ui/` and this report. No Git write commands were issued.
