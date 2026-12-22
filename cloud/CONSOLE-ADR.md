# ADR: Static account console foundation

The account console remains a multipage site served by the Worker assets binding. Browser-native ES modules and semantic HTML provide the application shell. JSDoc and generated TypeScript declarations document the API boundary. Continue using Playwright for browser tests. The initial change adds no browser runtime dependency and keeps the deploy command's current asset directory.

Existing /pm, /pair, /backups and /usage entry points remain independent URLs. New pages include console.css, console-theme.js and console-shell.js, add a body data-console-page marker, and provide a main landmark. Preserve filter state in the URL. The shared request module accepts only same-origin /api/ URLs, includes same-origin credentials, forbids redirects and caches, and returns typed user-facing errors. Reuse the accessible table, bounded-status, native date range, chart and confirmation components. Represent unobserved data as unknown in views and aggregate counts.

Cloud /pm still consumes the same two embedded desk assets as the local service. Console CSS and scripts live exclusively under cloud/web. Locale and theme choices are browser-local. Legacy business and push copy still needs translation and account synchronization. The existing service worker never caches API responses and the installed application retains its /pm identity.

The Rust serde account bootstrap type is the source for the first generated TypeScript declaration. Update with `npm run console:types` and verify generated drift using `npm run console:types:check`. The browser validates the same response before interpreting the sign-in state. Full type-checking of the legacy scripts and generation for all service types are follow-up work.

The integration test uses same-origin local synthetic API fixtures. It verifies a bookmarked login URL, overview measurements, mobile layout, local language and theme changes, and CSP/static size. CI runs the same shell test in three engines. The existing Worker integration suite still covers real mocked OAuth, dispatch and approvals through Chromium. The first local verification uses installed Chrome and writes screenshots only when the caller supplies a target directory. Real Worker deployment, screen reader validation, browser support matrix and performance budgets require separate confirmation.

Run local checks from cloud:

```sh
npm run console:types:check
KIANA_CONSOLE_BROWSER=chromium KIANA_CHROME=/opt/google/chrome/chrome node --test test/console_shell.test.mjs
```

The shared modules now run a real compiler check with `npm run console:check`. Request log fields and device history fields are generated from their Rust projections, alongside the Rust account-status type. Runtime payload shape tests still belong with each API.

CI audits the tested shell and settings states with same-origin, test-only axe, and Chromium compares screenshots with the checked-in mobile-light and desktop-dark baselines. The tests also check that the overview keeps its layout at 320, 390, 768, 1024, 1440 and 2560 CSS pixels. To update the image baselines locally:

```sh
KIANA_UPDATE_CONSOLE_VISUAL=1 KIANA_CONSOLE_BROWSER=chromium   KIANA_CHROME=/opt/google/chrome/chrome node --test test/console_shell.test.mjs
```

The existing live local Worker test for browser OAuth, pairing, usage and backups is configured on Chromium, Firefox and WebKit in CI. The terminal-backed push/dispatch suite remains Chromium. The page command palette opens with Ctrl+K or Command+K and restores focus on close. Project and ticket search remain outside that first palette.

The language and theme settings synchronize explicitly to the signed-in browser account. A scoped response contains only the two enum choices and setup visibility. An unauthenticated visit to the public welcome page makes no account requests. The setup route derives steps from device registrations, observed executor capability and accepted read-only tasks. Platform-specific install commands are exposed as copyable instructions and have not been revalidated on clean operating systems in this change.

The standalone manifest keeps its existing application ID and entry URL. In addition to existing push scope, console routes can use a separate root-scope service worker. Its cache contains one public offline page. Account data is never handled by the cache. The offline page offers a reconnection link and intentionally contains no cached receipt timestamps or private data.
