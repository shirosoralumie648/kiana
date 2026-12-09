import { createSignal } from "solid-js";
import type { JSX } from "solid-js";
import { render } from "solid-js/web";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FourLayerAcceptance, InlineApprovalCard, MissionPulseBar, canDecide, currentAcceptance, groupExecEvents } from "../cockpit/index.ts";
import type { AcceptanceState, ExecEvent, InlineApproval } from "../cockpit/index.ts";
import { CockpitLab } from "./CockpitLab.tsx";

const mounted: Array<() => void> = [];

function mount(view: () => JSX.Element) {
  const host = document.createElement("div");
  document.body.append(host);
  const dispose = render(view, host);
  mounted.push(() => { dispose(); host.remove(); });
  return host;
}

function click(host: ParentNode, label: string) {
  const button = [...host.querySelectorAll("button")].find(item => item.textContent?.trim() === label);
  expect(button, label).toBeDefined();
  button!.click();
}

afterEach(() => {
  for (const dispose of mounted.splice(0)) dispose();
  window.history.replaceState(null, "", "/");
});

describe("cockpit models", () => {
  it("groups consecutive read-only events without hiding a write or external side effect", () => {
    const events: ExecEvent[] = [
      { id: "a", tool: "read", kind: "read" }, { id: "b", tool: "grep", kind: "search" },
      { id: "c", tool: "edit", kind: "write" }, { id: "d", tool: "lsp_hover", kind: "inspect" },
      { id: "e", tool: "exec", kind: "side-effect" },
    ];
    expect(groupExecEvents(events)).toEqual([
      { kind: "explore", events: events.slice(0, 2) }, { kind: "effect", event: events[2] },
      { kind: "explore", events: [events[3]] }, { kind: "effect", event: events[4] },
    ]);
  });

  it("does not enable approval on expired, conflicted, or unpreviewed requests", () => {
    const input: InlineApproval = { id: "test", title: "Approval", displayCommand: "npm test", displayPaths: ["test/"], risk: "low", status: "pending", decisionSeq: 2, expiresAtMs: 1000, actions: ["approve", "deny"] };
    expect(canDecide(input, "approve", 999)).toBe(true);
    expect(canDecide(input, "approve", 1000)).toBe(false);
    expect(canDecide({ ...input, status: "conflict" }, "approve", 999)).toBe(false);
    expect(canDecide({ ...input, displayCommand: undefined }, "approve", 999)).toBe(false);
    expect(canDecide({ ...input, displayCommand: undefined }, "deny", 999)).toBe(true);
    expect(canDecide({ ...input, decisionSeq: Number.NaN }, "deny", 999)).toBe(false);
  });

  it("requires current verification for accepted settlement", () => {
    expect(currentAcceptance({ receipt: "submitted", settlement: "accepted" })).toMatchObject({ verification: "unverified", settlement: "open" });
    expect(currentAcceptance({ verification: "passed", settlement: "accepted", submissionSeq: 12, verificationSubmissionSeq: 11 })).toMatchObject({ currentEvidence: false, verification: "unverified", settlement: "open" });
    expect(currentAcceptance({ verification: "passed", settlement: "accepted", submissionSeq: 12, verificationSubmissionSeq: 12 })).toMatchObject({ currentEvidence: true, verification: "passed", settlement: "accepted" });
    expect(currentAcceptance({ settlement: "userAcceptedUnverified" })).toMatchObject({ verification: "unverified", settlement: "userAcceptedUnverified" });
  });
});

describe("cockpit rendering", () => {
  it("keeps all four layers distinct when real evidence is late", () => {
    const [data, setData] = createSignal<AcceptanceState>({ run: "done", receipt: "submitted", verification: "passed", settlement: "accepted", submissionSeq: 2, verificationSubmissionSeq: 1 });
    const host = mount(() => <FourLayerAcceptance data={data()} />);
    const labels = () => [...host.querySelectorAll("[data-layer] dd")].map(item => item.textContent);
    expect(labels()).toEqual(["Done", "Submitted", "Unverified", "Open"]);
    setData({ ...data(), verificationSubmissionSeq: 2 });
    expect(labels()).toEqual(["Done", "Submitted", "Passed", "Accepted"]);
    setData({ ...data(), verification: "failed", settlement: "userAcceptedUnverified" });
    expect(labels()).toEqual(["Done", "Submitted", "Failed", "User accepted · Unverified"]);
    expect(host.querySelector('[data-state="accepted"]')).toBeNull();
  });

  it("uses reported spend without inventing a token limit", () => {
    const host = mount(() => <MissionPulseBar data={{ goal: "Test", status: "verifying", spend: { usedUsd: 0.15 } }} />);
    expect(host.textContent).toContain("$0.15");
    expect(host.textContent).not.toContain("Token budget");
    expect(host.querySelector("progress")).toBeNull();
  });

  it("sends one reason-bearing CAS decision and never renders raw inputs", async () => {
    const decide = vi.fn(() => "conflict" as const);
    const input: InlineApproval & { args: object } = {
      id: "approval-case", title: "Run tests", displayCommand: "npm test", displayPaths: ["tests/"], risk: "high", status: "pending",
      decisionSeq: 43, expiresAtMs: Date.now() + 60000, actions: ["approve", "deny"], args: { credential: "secret-should-never-render" },
    };
    const host = mount(() => <InlineApprovalCard data={input} onDecision={decide} />);
    expect(host.innerHTML).not.toContain("secret-should-never-render");
    expect(host.textContent).toContain("npm test");
    const allow = [...host.querySelectorAll("button")].find(item => item.textContent === "Approve this request");
    expect(allow?.disabled).toBe(true);
    const note = host.querySelector("textarea")!;
    note.value = "Use the isolated workspace";
    note.dispatchEvent(new Event("input", { bubbles: true }));
    click(host, "Deny");
    click(host, "Deny");
    expect(decide).toHaveBeenCalledExactlyOnceWith({ id: "approval-case", decisionSeq: 43, choice: "deny", reason: "Use the isolated workspace" });
    await vi.waitFor(() => expect(host.querySelector('[role="alert"]')?.textContent).toContain("approval changed"));
    expect(host.querySelector("textarea")).toBeNull();
  });

  it("enables approval for non-command tools via safe JSON args preview and exposes allow_always", () => {
    const decide = vi.fn(() => "applied" as const);
    const input: InlineApproval = {
      id: "approval-json", title: "Call webhook tool", displayArgs: '{\n  "url": "https://example.test/hook"\n}',
      displayPaths: [], risk: "medium", status: "pending", decisionSeq: 7, expiresAtMs: Date.now() + 60000,
      actions: ["approve", "allow_always", "deny"],
    };
    expect(canDecide(input, "approve", Date.now())).toBe(true);
    expect(canDecide(input, "allow_always", Date.now())).toBe(true);
    const host = mount(() => <InlineApprovalCard data={input} onDecision={decide} />);
    expect(host.querySelector(".cockpit-approval-args")?.textContent).toContain("https://example.test/hook");
    const allow = [...host.querySelectorAll("button")].find(item => item.textContent === "Approve this request");
    const allowAlways = [...host.querySelectorAll("button")].find(item => item.textContent === "Remember permission");
    expect(allow?.disabled).toBe(false);
    expect(allowAlways?.disabled).toBe(false);
    allowAlways!.click();
    expect(decide).toHaveBeenCalledExactlyOnceWith({ id: "approval-json", decisionSeq: 7, choice: "allow_always" });
  });

  it("renders all seven components in all six Lab scenarios with real empty and offline behavior", () => {
    const host = mount(() => <CockpitLab />);
    const panels = () => [...host.querySelectorAll("[data-cockpit]")];
    const root = host.querySelector("main")!;
    const labels = ["approval", "context", "decision", "execution", "mission", "plan", "acceptance"].sort();
    expect(panels().map(panel => panel.getAttribute("data-cockpit")).sort()).toEqual(labels);
    expect(root.dataset.colorScheme).toBe("dark");
    click(host, "Light");
    expect(root.dataset.colorScheme).toBe("light");
    expect(panels()).toHaveLength(7);
    click(host, "Long CJK");
    expect(root.lang).toBe("zh-CN");
    expect(host.textContent).toContain("修复多工作区并发登录令牌刷新竞态");
    expect(panels()).toHaveLength(7);
    click(host, "960 像素");
    expect(root.dataset.labVariant).toBe("narrow");
    expect(panels()).toHaveLength(7);
    click(host, "Loading & empty");
    expect(panels().every(panel => panel.getAttribute("data-availability") === "loading")).toBe(true);
    click(host, "Empty");
    expect(host.querySelectorAll(".cockpit-empty")).toHaveLength(7);
    click(host, "Error & offline");
    expect(panels().every(panel => panel.getAttribute("data-availability") === "offline")).toBe(true);
    expect(panels().every(panel => panel.textContent?.includes("Read-only"))).toBe(true);
    const approval = host.querySelector('[data-cockpit="approval"]')!;
    expect(approval.textContent).toContain("cargo test --locked refresh_race");
    expect([...approval.querySelectorAll("button")].every(button => button.disabled)).toBe(true);
    click(host, "Error");
    expect(panels().every(panel => panel.querySelector('[role="alert"]'))).toBe(true);
  });

  it("responds to plan, steering, file references and context actions", () => {
    const host = mount(() => <CockpitLab />);
    const file = host.querySelector<HTMLButtonElement>('[data-cockpit="decision"] .cockpit-file-link')!;
    file.click();
    expect(host.textContent).toContain("Opened src/auth/refresh.rs:84 in the sample workspace.");
    click(host.querySelector('[data-cockpit="plan"]')!, "Comment on step");
    const note = host.querySelector<HTMLTextAreaElement>('[data-cockpit="plan"] textarea')!;
    note.value = "Keep the old callers";
    note.dispatchEvent(new Event("input", { bubbles: true }));
    click(host, "Send note");
    expect(host.querySelector('[data-cockpit="plan"] .cockpit-note-history')?.textContent).toBe("Keep the old callers");
    const context = host.querySelector('[data-cockpit="context"]')!;
    click(context, "Exclude for this run");
    click(context, "Pin file");
    expect(context.textContent).toContain("Excluded for this run");
    expect(context.textContent).toContain("Pinned");
    expect(context.querySelectorAll(".cockpit-prompt-layers li")).toHaveLength(7);
  });
});
