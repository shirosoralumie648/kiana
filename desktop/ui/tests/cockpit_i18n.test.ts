import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";
import en from "../src/i18n/en.json" with { type: "json" };
import zh from "../src/i18n/zh-CN.json" with { type: "json" };
import { CONTEXT_BUCKETS } from "../src/cockpit/model.ts";
import { EDITOR_TABS, PRESETS } from "../src/ide/layout.ts";

test("both catalogs cover the workbench and cockpit controls", () => {
  const keys = new Set<string>([
    ...PRESETS.map(key => `ide.${key}`),
    ...EDITOR_TABS.map(key => `ide.${key}`),
    ...CONTEXT_BUCKETS.map(key => `cockpit.context_bucket.${key}`),
  ]);
  for (const directory of ["ide", "cockpit", "lab", "session"]) {
    const path = new URL(`../src/${directory}/`, import.meta.url);
    for (const file of readdirSync(path).filter(name => /(?<!\.test)\.tsx?$/.test(name))) {
      const source = readFileSync(new URL(file, path), "utf8");
      for (const match of source.matchAll(/\b(?:t|translate)(?:\(\))?\("(ide|cockpit|lab|session)\.([\w.]+)"/g)) {
        keys.add(`${match[1]}.${match[2]}`);
      }
    }
  }
  assert.ok(keys.size > 60);
  for (const key of keys) {
    assert.ok(en[key as keyof typeof en]?.trim(), `Missing en key ${key}`);
    assert.ok(zh[key as keyof typeof zh]?.trim(), `Missing zh-CN key ${key}`);
  }
});
