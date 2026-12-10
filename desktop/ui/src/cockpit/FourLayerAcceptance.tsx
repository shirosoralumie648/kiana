import { createMemo, createSignal, For, Show } from "solid-js";
import type { SpecTestConflict, WorkCommand } from "../api/schema.ts";
import type { MessageKey } from "../i18n/index.ts";
import { Button } from "../kit/index.ts";
import { currentAcceptance } from "./model.ts";
import type { AcceptanceState, FileReference, VerificationEvidence } from "./model.ts";
import { FileChip, Panel, count, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";

export type CheckState = "pending" | "running" | "passed" | "failed" | "unverifiable";

export interface AcceptancePanelState extends AcceptanceState {
  build?: CheckState;
  unitTest?: CheckState;
  buildEvidence?: readonly VerificationEvidence[];
  unitTestEvidence?: readonly VerificationEvidence[];
  specTestConflict?: SpecTestConflict;
}

function currentCheck(state?: CheckState, evidence?: readonly VerificationEvidence[]): CheckState | undefined {
  return evidence?.some(item => item.exitCode !== undefined && item.exitCode !== 0) ? "failed" : state;
}

export function FourLayerAcceptance(props: CockpitProps & {
  data?: AcceptancePanelState;
  onOpenFile?: (reference: FileReference) => void;
  readError?: string;
  commandError?: string;
  actions?: readonly { command: WorkCommand; label: MessageKey }[];
  actionsDisabled?: boolean;
  acceptanceScope?: string;
  onCommand?: (command: WorkCommand, reasonCode?: string) => void;
}) {
  const t = () => translator(props.locale);
  const projected = createMemo(() => {
    const data = props.data ?? {};
    const current = currentAcceptance(data);
    const build = currentCheck(data.build, data.buildEvidence);
    const unitTest = currentCheck(data.unitTest, data.unitTestEvidence);
    const conflict = current.currentEvidence && (Boolean(data.specTestConflict) || current.verification === "specTestConflict");
    const failedCheck = build === "failed" || unitTest === "failed";
    return {
      ...current,
      build, unitTest,
      verification: conflict ? "specTestConflict" as const : current.verification,
      settlement: current.settlement === "accepted" && (conflict || failedCheck) ? "open" as const : current.settlement,
      showPass: !conflict && !failedCheck && current.verification === "passed",
    };
  });
  const checkStatus = (status: CheckState) => status === "pending" ? t()("cockpit.run.pending") : t()(`cockpit.verification.${status}`);
  const conflict = () => props.data?.specTestConflict;
  return <Panel id="acceptance" title={t()("cockpit.acceptance")} icon="circle-check" availability={props.availability} locale={props.locale} hasData={Boolean(props.data)}>
    <dl class="cockpit-acceptance-strip">
      <div data-layer="build" data-state={projected().build ?? "unreported"}>
        <dt>{t()("cockpit.acceptance.build")}<Show when={!projected().build && props.data?.run}>
          <br /><small>{t()("cockpit.acceptance.unreported")} · {t()("cockpit.layer.run")}</small>
        </Show></dt>
        <dd><Show when={projected().build} fallback={props.data?.run ? t()(`cockpit.run.${props.data.run}`) : t()("cockpit.acceptance.unreported")}>{build => checkStatus(build())}</Show></dd>
      </div>
      <div data-layer="unit-test" data-state={projected().unitTest ?? "unreported"}>
        <dt>{t()("cockpit.acceptance.unit_test")}<Show when={!projected().unitTest && props.data?.receipt}>
          <br /><small>{t()("cockpit.acceptance.unreported")} · {t()("cockpit.layer.receipt")}</small>
        </Show></dt>
        <dd><Show when={projected().unitTest} fallback={props.data?.receipt ? t()(`cockpit.receipt.${props.data.receipt}`) : t()("cockpit.acceptance.unreported")}>{test => checkStatus(test())}</Show></dd>
      </div>
      <div data-layer="verification" data-state={projected().verification}>
        <dt>{t()("cockpit.acceptance.verification")}</dt><dd><Show when={projected().verification !== "passed" || projected().showPass}><span class="cockpit-acceptance-dot" aria-hidden="true" /></Show>{t()(`cockpit.verification.${projected().verification}`)}</dd>
      </div>
      <div data-layer="acceptance" data-state={projected().settlement}>
        <dt>{t()("cockpit.acceptance.settlement")}</dt><dd><span class="cockpit-acceptance-dot" aria-hidden="true" />{t()(`cockpit.settlement.${projected().settlement}`)}</dd>
      </div>
    </dl>
    <Show when={projected().verification === "specTestConflict"}>
      <div class="cockpit-state" data-state="error" role="alert" style={{ display: "grid" }}>
        <strong>{t()("status.verdict.SpecTestConflict")}</strong>
        <section>
          <h3>{t()("cockpit.acceptance.frozen_spec")}</h3>
          <ConflictRefs refs={conflict()?.frozen_clause_refs} fallback={t()("cockpit.acceptance.unreported")} />
        </section>
        <section>
          <h3>{t()("cockpit.acceptance.test_reproduction")}</h3>
          <ConflictRefs refs={conflict()?.reproduction_evidence_refs} fallback={t()("cockpit.acceptance.unreported")} />
        </section>
      </div>
    </Show>
    <Show when={!projected().currentEvidence}><p class="cockpit-secondary">{t()("cockpit.superseded_verification")}</p></Show>
    <Show when={projected().currentEvidence && props.data?.summary}><p class="cockpit-secondary">{props.data?.summary}</p></Show>
    <Evidence title={t()("cockpit.acceptance.build_evidence")} items={props.data?.buildEvidence} locale={props.locale} onOpenFile={props.onOpenFile} />
    <Evidence title={t()("cockpit.acceptance.unit_test_evidence")} items={props.data?.unitTestEvidence} locale={props.locale} onOpenFile={props.onOpenFile} />
    <Evidence title={t()("cockpit.verification_evidence")} items={projected().currentEvidence ? props.data?.evidence : undefined} locale={props.locale} onOpenFile={props.onOpenFile} />
    <Show when={props.readError}>{message => <p role="alert">{message()}</p>}</Show>
    <Show when={props.actions?.length}>
      <div class="cockpit-card-line"><For each={props.actions}>{action =>
        action.command === "acceptance.accept_unverified"
          ? <Show when={props.acceptanceScope} keyed>{_scope =>
            <AcceptUnverified locale={props.locale} label={action.label} disabled={props.actionsDisabled}
              onAccept={reason => props.onCommand?.(action.command, reason)} />
          }</Show>
          : <Button type="button" variant="secondary" size="sm" disabled={props.actionsDisabled}
            onClick={() => props.onCommand?.(action.command)}>{t()(action.label)}</Button>
      }</For></div>
    </Show>
    <Show when={props.commandError}>{message => <p role="alert">{message()}</p>}</Show>
  </Panel>;
}

function AcceptUnverified(props: Pick<CockpitProps, "locale"> & {
  label: MessageKey;
  disabled?: boolean;
  onAccept: (reasonCode: string) => void;
}) {
  const t = () => translator(props.locale);
  const [reason, setReason] = createSignal("");
  const [confirming, setConfirming] = createSignal(false);
  return <Show when={confirming()} fallback={<Button type="button" variant="secondary" size="sm"
    disabled={props.disabled} onClick={() => setConfirming(true)}>{t()(props.label)}</Button>}>
    <form class="fleet-fields" onSubmit={event => {
      event.preventDefault();
      if (reason().trim() && !props.disabled) props.onAccept(reason().trim());
    }}>
      <p>{t()("acceptance.accept_unverified_confirm")}</p>
      <label>{t()("acceptance.accept_unverified_reason")}<input required disabled={props.disabled}
        value={reason()} onInput={event => setReason(event.currentTarget.value)} /></label>
      <div class="cockpit-button-row">
        <Button type="submit" variant="secondary" size="sm" disabled={props.disabled || !reason().trim()}>{t()(props.label)}</Button>
        <Button type="button" variant="ghost" size="sm" disabled={props.disabled} onClick={() => {
          setReason("");
          setConfirming(false);
        }}>{t()("cockpit.cancel")}</Button>
      </div>
    </form>
  </Show>;
}

function ConflictRefs(props: { refs?: readonly string[]; fallback: string }) {
  return <Show when={props.refs?.length} fallback={<p>{props.fallback}</p>}>
    <ul><For each={props.refs}>{ref => <li><code>{ref}</code></li>}</For></ul>
  </Show>;
}

function Evidence(props: CockpitProps & { title: string; items?: readonly VerificationEvidence[]; onOpenFile?: (reference: FileReference) => void }) {
  const t = () => translator(props.locale);
  return <Show when={props.items?.length}>
    <details class="cockpit-details"><summary>{props.title}</summary>
      <ol class="cockpit-tool-events"><For each={props.items}>{(item) => <li>
        <div class="cockpit-card-line"><code>{item.command}</code><Show when={item.exitCode !== undefined}><span class="cockpit-marker" data-tone={item.exitCode === 0 ? undefined : "error"}>{t()("cockpit.exit_code", { value: item.exitCode! })}</span></Show></div>
        <Show when={item.durationMs !== undefined}><p class="cockpit-secondary">{t()("cockpit.milliseconds", { value: count(item.durationMs!, props.locale) })}</p></Show>
        <Show when={item.detail}><pre>{item.detail}</pre></Show>
        <Show when={item.reference}>{(reference) => <FileChip reference={reference()} locale={props.locale} onOpen={props.onOpenFile} />}</Show>
      </li>}</For></ol>
    </details>
  </Show>;
}
