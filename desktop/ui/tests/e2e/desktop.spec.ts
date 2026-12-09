import { resolve } from "node:path";
import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

async function capture(page: Page, basename: string) {
  if (!process.env.KIANA_CAPTURE_SCREENSHOTS) return;
  await page.screenshot({
    path: resolve("verification/u1-s2", basename + ".png"), fullPage: true, animations: "disabled",
  });
}

test("live welcome, model settings, and translated project controls", async ({ page }) => {
  const errors: Error[] = [];
  page.on("pageerror", error => errors.push(error));
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Welcome to Kiana" })).toBeVisible();
  await expect(page.getByText("Set the local daemon URL and token to connect.")).toBeVisible();
  await capture(page, "welcome");

  await page.getByRole("button", { name: "Configure models", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Models & Providers" });
  await expect(settings).toBeVisible();
  await settings.getByRole("button", { name: "Dismiss" }).click();

  await page.getByRole("button", { name: "Open local folder", exact: true }).click();
  const folder = page.getByRole("dialog", { name: "Open local folder" });
  await expect(folder.getByRole("textbox", { name: "Folder path" })).toBeVisible();
  await expect(folder.getByRole("button", { name: "Open folder" })).toBeDisabled();
  await folder.getByRole("button", { name: "Dismiss" }).click();

  await page.getByLabel("Language").selectOption("zh-CN");
  await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
  await page.getByLabel("主题").selectOption("nord");
  await expect(page.locator("html")).toHaveAttribute("data-kiana-theme", "nord");
  expect(errors).toEqual([]);
});

test("the fixture Lab renders six variants and preserves approval and verification semantics", async ({ page }) => {
  const errors: Error[] = [];
  page.on("pageerror", error => errors.push(error));
  await page.goto("/?lab=1");
  await expect(page.getByRole("heading", { name: "Cockpit Lab" })).toBeVisible();

  const variants = ["dark", "light", "cjk", "narrow", "loading", "offline"];
  const variantsBar = page.locator(".lab-controls .lab-segment").first();
  for (const [index, id] of variants.entries()) {
    await variantsBar.getByRole("button").nth(index).click();
    await expect(page.locator("[data-lab-variant]")).toHaveAttribute("data-lab-variant", id);
    if (id === "narrow") await page.setViewportSize({ width: 960, height: 900 });
    await capture(page, "lab-" + id);
    if (id === "narrow") await page.setViewportSize({ width: 1440, height: 900 });
  }

  await page.getByRole("button", { name: "Offline read-only", exact: true }).click();
  await expect(page.getByRole("button", { name: "Deny", exact: true })).toBeDisabled();
  await page.getByRole("button", { name: "Dark", exact: true }).click();
  await expect(page.getByText("Submitted", { exact: true }).first()).toBeVisible();
  await expect(page.getByText("Unverified", { exact: true }).first()).toBeVisible();
  await expect(page.getByText("Accepted", { exact: true })).toHaveCount(0);
  await expect(page.getByText("Error displaying this view", { exact: true })).toHaveCount(0);
  expect(errors).toEqual([]);
});
