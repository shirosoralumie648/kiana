import { readFile, readdir } from "node:fs/promises";
import { join } from "node:path";

const branding = /opencode\.ai|@opencode\/|sst\.dev|sentry\.io|\bOpenCode\b/;
const found = [];
for (const directory of ["src", "dist"]) {
  const root = new URL(`../${directory}/`, import.meta.url);
  for (const entry of await readdir(root, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue;
    const path = join(entry.parentPath, entry.name);
    if (branding.test(await readFile(path, "utf8"))) found.push(path);
  }
}
if (found.length) {
  console.error(found.join("\n"));
  process.exitCode = 1;
} else console.log("OK: 0 upstream branding or telemetry matches in src or dist.");
