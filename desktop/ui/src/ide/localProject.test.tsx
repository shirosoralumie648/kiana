import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { render } from "solid-js/web";
import { createTranslator } from "../i18n/index.ts";
import { attachMonaco } from "../session/editor.ts";
import { FilePreview } from "./localProject.tsx";

vi.mock("../session/editor.ts", () => ({ attachMonaco: vi.fn() }));
const monaco = vi.mocked(attachMonaco);
const editor = () => ({ dispose: vi.fn(), focus: vi.fn(), setThemeMode: vi.fn(), setReadOnly: vi.fn(),
  setText: vi.fn(), revealLine: vi.fn() });
const translate = createTranslator("en");
let host: HTMLDivElement;
let dispose: (() => void) | undefined;

beforeEach(() => {
  monaco.mockReset();
  host = document.createElement("div");
  document.body.append(host);
});
afterEach(() => {
  dispose?.();
  dispose = undefined;
  host.remove();
});

async function renderFile() {
  const file = new File(["const answer = 42;"], "main.ts");
  dispose = render(() => <FilePreview entry={{ path: "src/main.ts", file }} mode="dark"
    t={(key, args) => translate.t(key as Parameters<typeof translate.t>[0], args)} />, host);
  await vi.waitFor(() => expect(host.querySelector("pre")?.textContent).toBe("const answer = 42;"));
}

it("lazy-loads a read-only local editor and restores the text preview on request", async () => {
  const instance = editor();
  monaco.mockResolvedValue(instance);
  await renderFile();
  expect(monaco).not.toHaveBeenCalled();
  expect(host.querySelector("button")?.textContent).toBe("Open in editor");
  host.querySelector("button")?.click();
  await vi.waitFor(() => expect(instance.focus).toHaveBeenCalledOnce());
  expect(monaco).toHaveBeenCalledWith(expect.any(HTMLElement), {
    path: "src/main.ts", text: "const answer = 42;", readOnly: true, themeMode: "dark",
  });
  expect(host.querySelector("button")?.textContent).toBe("Show text preview");
  host.querySelector("button")?.click();
  expect(host.querySelector("pre")?.textContent).toBe("const answer = 42;");
  expect(instance.dispose).toHaveBeenCalledOnce();
});

it("keeps the text preview when the editor cannot initialize", async () => {
  monaco.mockRejectedValue(new Error("initialization failed"));
  await renderFile();
  host.querySelector("button")?.click();
  await vi.waitFor(() => expect(host.querySelector('[role="alert"]')?.textContent).toContain("could not load"));
  expect(host.querySelector("pre")?.textContent).toBe("const answer = 42;");
});

it("disposes an editor that resolves after the user returns to text", async () => {
  const instance = editor();
  let resolve!: (instance: ReturnType<typeof editor>) => void;
  const pending = new Promise<ReturnType<typeof editor>>(settle => { resolve = settle; });
  monaco.mockReturnValue(pending);
  await renderFile();
  host.querySelector("button")?.click();
  expect(host.querySelector('[role="status"]')?.textContent).toBe("Loading editor…");
  host.querySelector("button")?.click();
  resolve(instance);
  await vi.waitFor(() => expect(instance.dispose).toHaveBeenCalledOnce());
  expect(instance.focus).not.toHaveBeenCalled();
});
