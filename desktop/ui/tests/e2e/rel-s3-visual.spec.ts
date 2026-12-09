import { expect, test } from "@playwright/test";
import { createRelS3Fixture } from "./rel-s3-fixture.ts";

test("UI-11 live welcome matches dark and light Chromium baselines", async ({ page }, testInfo) => {
  const fixture = await createRelS3Fixture();
  try {
    await fixture.openPage(page);
    await expect(page.locator(".cockpit-connection-notice")).toHaveCount(0, { timeout: 15_000 });
    const welcome = page.locator(".wb-welcome");
    const html = page.locator("html");
    await expect(html).toHaveAttribute("data-kiana-theme", "kiana-islands");
    const results = [];
    for (const mode of ["dark", "light"]) {
      if (mode === "light") await page.getByRole("button", { name: "Color mode" }).click();
      await expect(html).toHaveAttribute("data-kiana-mode", mode);
      const contrast = await welcome.locator("h1").evaluate(heading => {
        function luminance(color: string) {
          const components = color.match(/\d+(?:\.\d+)?/g)?.slice(0, 3).map(Number);
          if (components?.length !== 3) throw new Error(`Expected RGB color, got ${color}`);
          return components.reduce((result, channel, index) => {
            const value = channel / 255;
            const linear = value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
            return result + linear * [0.2126, 0.7152, 0.0722][index];
          }, 0);
        }
        let element: Element | null = heading;
        let surface = "rgba(0, 0, 0, 0)";
        while (element && surface === "rgba(0, 0, 0, 0)") {
          surface = getComputedStyle(element).backgroundColor;
          element = element.parentElement;
        }
        const text = getComputedStyle(heading).color;
        const colors = [luminance(text), luminance(surface)];
        return { text, surface, ratio: (Math.max(...colors) + 0.05) / (Math.min(...colors) + 0.05) };
      });
      results.push({ mode, ...contrast });
      expect.soft(contrast.ratio, `${mode} welcome heading contrast`).toBeGreaterThanOrEqual(4.5);
      await expect(welcome).toHaveScreenshot(`rel-s3-welcome-${mode}.png`, {
        animations: "disabled", mask: [welcome.locator(".wb-recent small")], maxDiffPixelRatio: 0.001,
      });
    }
    await testInfo.attach("welcome-heading-contrast", { body: JSON.stringify(results, null, 2), contentType: "application/json" });
  } finally {
    await fixture.dispose();
  }
});
