import { For, Show, createMemo, createSignal } from "solid-js";
import { Button, Icon } from "../kit/index.ts";
import { themeStyle } from "../kit/theme/index.ts";
import {
  ContextXRayPanel, DecisionCard, ExecCellGroup, FourLayerAcceptance,
  InlineApprovalCard, MissionPulseBar, PlanDagDrawer,
} from "../cockpit/index.ts";
import type { ApprovalInput, CockpitAvailability, FileReference, PulseStatus } from "../cockpit/index.ts";
import { InlineNote, translator } from "../cockpit/shared.tsx";
import type { Locale } from "../i18n/index.ts";
import { labData } from "./fixtures.ts";
import "./lab.css";

export const LAB_VARIANTS = ["dark", "light", "cjk", "narrow", "loading", "offline"] as const;
export type LabVariant = typeof LAB_VARIANTS[number];

function initialVariant(): LabVariant {
  if (typeof window === "undefined") return "dark";
  const value = new URLSearchParams(window.location.search).get("state");
  return LAB_VARIANTS.find(variant => variant === value) ?? "dark";
}

export function CockpitLab(props: { locale?: Locale; onExit?: () => void }) {
  const initial = initialVariant();
  const [variant, setVariant] = createSignal(initial);
  const [contextVariant, setContextVariant] = createSignal<"loading" | "empty" | "error" | "offline">(initial === "offline" ? "offline" : "loading");
  const [planOpen, setPlanOpen] = createSignal(true);
  const [activeWorker, setActiveWorker] = createSignal<string>();
  const [missionStatus, setMissionStatus] = createSignal<PulseStatus>();
  const [showMissionSteering, setShowMissionSteering] = createSignal(false);
  const [stepNotes, setStepNotes] = createSignal<Readonly<Record<string, readonly string[]>>>({});
  const [steeringNotes, setSteeringNotes] = createSignal<readonly string[]>([]);
  const [excluded, setExcluded] = createSignal<readonly string[]>([]);
  const [pinned, setPinned] = createSignal<readonly string[]>([]);
  const [approvalDecision, setApprovalDecision] = createSignal<ApprovalInput>();
  const [notice, setNotice] = createSignal("");
  const started = Date.now();
  const locale = () => variant() === "cjk" ? "zh-CN" : props.locale ?? "en";
  const t = () => translator(locale());
  const caseAvailability = (): CockpitAvailability => {
    if (variant() !== "loading" && variant() !== "offline") return "ready";
    const state = contextVariant();
    return state === "empty" ? "ready" : state;
  };
  const hasFixture = () => variant() !== "loading";
  const theme = () => variant() === "light" ? "light" : "dark";
  const sample = createMemo(() => labData(locale(), started));
  const current = createMemo(() => hasFixture() ? sample() : {});
  const chooseVariant = (next: LabVariant) => {
    setContextVariant(next === "offline" ? "offline" : "loading");
    setVariant(next);
    setPlanOpen(true);
    setNotice("");
  };
  const focusPreview = () => requestAnimationFrame(() => document.querySelector<HTMLElement>(".lab-alert")?.focus());
  const openReference = (file: FileReference) => {
    setNotice(t()("lab.opened_file", { path: file.path, line: file.line }));
    focusPreview();
  };
  const selectWorker = (id: string) => {
    if (activeWorker() === id) {
      setActiveWorker(undefined);
      setNotice("");
      return;
    }
    setActiveWorker(id);
    const worker = sample().mission?.workers?.find(item => item.id === id);
    if (worker) setNotice(t()("lab.selected_worker", { worker: worker.label }));
  };
  const recordSteering = (note: string) => {
    setSteeringNotes(previous => [...previous, note]);
    setNotice(t()("lab.steer_notice"));
  };
  const mission = createMemo(() => {
    const missionData = current().mission;
    if (!missionData) return undefined;
    const selected = missionData.workers?.find(worker => worker.id === activeWorker());
    const override = missionStatus();
    const sampleStopped = override === "failed" || override === "waiting";
    return { ...missionData, status: override ?? selected?.status ?? missionData.status,
      detail: sampleStopped ? t()(override === "failed" ? "lab.stop_notice" : "lab.pause_notice") : selected?.summary ?? missionData.detail };
  });
  const plan = createMemo(() => {
    const data = current().plan;
    return data && { ...data, steps: data.steps.map(step => ({ ...step, comments: stepNotes()[step.id] })) };
  });
  const context = createMemo(() => {
    const data = current().context;
    return data && { ...data,
      memories: data.memories?.map(memory => ({ ...memory, excluded: excluded().includes(memory.id) })),
      files: data.files?.map(file => ({ ...file, pinned: pinned().includes(file.path) })) };
  });
  const approval = createMemo(() => {
    const data = current().approval;
    return data && approvalDecision() ? { ...data, status: "decided" as const, decisionSeq: data.decisionSeq + 1 } : data;
  });
  const decision = createMemo(() => {
    const data = current().decisions?.[0];
    return data && { ...data, steering: steeringNotes() };
  });
  const execution = createMemo(() => current().execution?.filter(phase => phase.workerId === (activeWorker() ?? "auth")));

  return <main class="cockpit-lab" data-lab-variant={variant()} data-color-scheme={theme()} lang={locale()} style={themeStyle("kiana-islands", theme())}>
    <header class="lab-header">
      <div>
        <h1>{t()("lab.title")}</h1>
        <p>{t()("lab.description")}</p>
      </div>
      <Show when={props.onExit} fallback={<a class="lab-return" href="/">{t()("lab.back")}</a>}>
        <Button variant="secondary" size="sm" onClick={() => props.onExit?.()}>{t()("lab.back")}</Button>
      </Show>
    </header>
    <nav class="lab-controls" aria-label={t()("lab.appearance")}>
      <div class="lab-segment" aria-label={t()("lab.appearance")} role="group">
        <For each={LAB_VARIANTS}>{(state) => <Button variant={state === variant() ? "secondary" : "ghost"} size="sm" aria-pressed={state === variant()} onClick={() => chooseVariant(state)}>{t()(`lab.variant.${state}`)}</Button>}</For>
      </div>
      <Show when={variant() === "loading"}>
        <div class="lab-segment" aria-label={t()("lab.variant.loading")} role="group">
          <Button variant="ghost" size="sm" aria-pressed={contextVariant() === "loading"} onClick={() => setContextVariant("loading")}>{t()("lab.variant.loadingState")}</Button>
          <Button variant="ghost" size="sm" aria-pressed={contextVariant() === "empty"} onClick={() => setContextVariant("empty")}>{t()("lab.variant.emptyState")}</Button>
        </div>
      </Show>
      <Show when={variant() === "offline"}>
        <div class="lab-segment" aria-label={t()("lab.variant.offline")} role="group">
          <Button variant="ghost" size="sm" aria-pressed={contextVariant() === "error"} onClick={() => setContextVariant("error")}>{t()("lab.variant.errorState")}</Button>
          <Button variant="ghost" size="sm" aria-pressed={contextVariant() === "offline"} onClick={() => setContextVariant("offline")}>{t()("lab.variant.offlineState")}</Button>
        </div>
      </Show>
    </nav>
    <section class="lab-stage" aria-label={t()("lab.preview")}>
      <div class="lab-stage-label"><Icon name="panel" size={15} />{t()("lab.preview")}<div class="lab-alert" role="status" tabindex="-1">{notice()}</div></div>
      <MissionPulseBar data={mission()} locale={locale()} availability={caseAvailability()} planOpen={planOpen()} selectedWorker={activeWorker()} onOpenPlan={() => setPlanOpen(!planOpen())}
        onOpenDecision={() => document.getElementById("lab-approval")?.focus()}
        onSelectWorker={selectWorker} onPause={() => { setMissionStatus("waiting"); setNotice(t()("lab.pause_notice")); }}
        onStop={() => { setMissionStatus("failed"); setNotice(t()("lab.stop_notice")); }} onSteer={() => setShowMissionSteering(!showMissionSteering())} />
      <Show when={showMissionSteering()}>
        <div class="cockpit-panel"><InlineNote defaultOpen trigger={t()("cockpit.steer")} label={t()("cockpit.steering_note")} locale={locale()} availability={caseAvailability()} onSend={(note) => { recordSteering(note); setShowMissionSteering(false); }} /></div>
      </Show>
      <div class="lab-grid" data-plan-open={planOpen()}>
        <Show when={planOpen()}>
          <PlanDagDrawer data={plan()} locale={locale()} availability={caseAvailability()} onComment={(id, note) => {
            setStepNotes(notes => ({ ...notes, [id]: [...(notes[id] ?? []), note] }));
            setNotice(t()("lab.plan_notice"));
          }} />
        </Show>
        <div class="lab-column">
          <DecisionCard data={decision()} locale={locale()} availability={caseAvailability()} onOpenFile={openReference} onSteer={recordSteering} />
          <ExecCellGroup data={execution()} locale={locale()} availability={caseAvailability()} onSteer={recordSteering} />
          <div id="lab-approval" tabindex="-1">
            <InlineApprovalCard data={approval()} locale={locale()} availability={caseAvailability()} onDecision={(input) => {
              if (approvalDecision() || input.decisionSeq !== approval()?.decisionSeq || input.id !== approval()?.id) return "conflict";
              setApprovalDecision(input);
              setNotice(t()("lab.approval_notice"));
              return "applied";
            }} />
          </div>
        </div>
        <div class="lab-column">
          <FourLayerAcceptance data={current().acceptance} locale={locale()} availability={caseAvailability()} onOpenFile={openReference} />
          <ContextXRayPanel data={context()} locale={locale()} availability={caseAvailability()}
            onExcludeMemory={(id) => setExcluded(previous => [...previous, id])} onPinFile={(path) => setPinned(previous => [...previous, path])} />
        </div>
      </div>
    </section>
  </main>;
}
