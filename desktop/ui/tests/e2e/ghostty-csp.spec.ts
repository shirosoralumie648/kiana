import { readFile } from "node:fs/promises";
import { expect, test } from "@playwright/test";

test("Ghostty initializes under the desktop content security policy", async ({ page }) => {
  const [config, ghostty] = await Promise.all([
    readFile(new URL("../../../src-tauri/tauri.conf.json", import.meta.url), "utf8"),
    readFile(new URL(import.meta.resolve("ghostty-web")), "utf8"),
  ]);
  const csp: string = JSON.parse(config).app.security.csp;
  await page.addInitScript(() => {
    const violations: string[] = [];
    Object.defineProperty(window, "__relS3CspViolations", { value: violations });
    document.addEventListener("securitypolicyviolation", event => {
      violations.push(`${event.effectiveDirective}:${event.blockedURI}`);
    });
  });
  await page.route("**/ghostty-csp/", route => route.fulfill({
    contentType: "text/html",
    headers: { "Content-Security-Policy": csp },
    body: `<div id="terminal"></div>
      <script>document.documentElement.dataset.inlineProbe = 'executed'</script>
      <script type="module" src="/ghostty-csp/init.js"></script>`,
  }));
  await page.route("**/ghostty-csp/init.js", route => route.fulfill({
    contentType: "text/javascript",
    body: `import { init, Terminal } from './ghostty.js';
      await init();
      const terminal = new Terminal();
      terminal.open(document.getElementById('terminal'));
      document.title = 'Ghostty initialized';`,
  }));
  await page.route("**/ghostty-csp/ghostty.js", route => route.fulfill({ contentType: "text/javascript", body: ghostty }));
  await page.goto("/ghostty-csp/");
  await expect(page).toHaveTitle("Ghostty initialized");
  await expect(page.locator("#terminal canvas")).toBeAttached();
  await expect(page.locator("html[data-inline-probe]")).toHaveCount(0);
  await expect.poll(() => page.evaluate(() =>
    (window as Window & { __relS3CspViolations?: string[] }).__relS3CspViolations ?? [],
  )).toContain("script-src-elem:inline");
});
