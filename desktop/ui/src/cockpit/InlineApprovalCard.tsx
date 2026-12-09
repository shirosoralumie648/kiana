import { For, Show, createSignal, onCleanup, onMount } from "solid-js";
import { Button } from "../kit/index.ts";
import { canDecide } from "./model.ts";
import type { ApprovalChoice, ApprovalInput, ApprovalResult, InlineApproval } from "./model.ts";
import { Panel, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";

type DecisionFeedback = "sending" | "applied" | "conflict" | "error";

export function InlineApprovalCard(props: CockpitProps & {
  data?: InlineApproval;
  onDecision?: (input: ApprovalInput) => ApprovalResult | Promise<ApprovalResult>;
}) {
  const t = () => translator(props.locale);
  const [now, setNow] = createSignal(Date.now());
  const [feedback, setFeedback] = createSignal<{ id: string; seq: number; state: DecisionFeedback }>();
  const [confirmed, setConfirmed] = createSignal<{ id: string; seq: number }>();
  const [denial, setDenial] = createSignal<{ id: string; seq: number; reason: string }>();
  const applies = (state: { id: string; seq: number } | undefined) =>
    state !== undefined && state.id === props.data?.id && state.seq === props.data?.decisionSeq;
  const state = () => applies(feedback()) ? feedback()?.state : undefined;
  const needsConfirm = () => props.data?.risk === "high" || props.data?.risk === "critical";
  const reason = () => applies(denial()) ? denial()?.reason ?? "" : "";
  const available = (choice: ApprovalChoice, time = now()) => props.data && Boolean(props.onDecision)
    && (props.availability ?? "ready") === "ready" && canDecide(props.data, choice, time)
    && feedback()?.state !== "sending" && state() !== "applied" && state() !== "conflict";

  onMount(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => clearInterval(timer));
  });

  async function decide(choice: ApprovalChoice) {
    const request = props.data;
    const isAllow = choice === "approve" || choice === "allow_always";
    if (!request || !available(choice, Date.now()) || (isAllow && needsConfirm() && !applies(confirmed()))) return;
    const { id, decisionSeq } = request;
    const comment = choice === "deny" ? reason().trim() : "";
    setFeedback({ id, seq: decisionSeq, state: "sending" });
    try {
      const decision = await props.onDecision!({ id, decisionSeq, choice, ...(comment ? { reason: comment } : {}) });
      setFeedback({ id, seq: decisionSeq, state: decision === "applied" ? "applied" : "conflict" });
      if (decision === "applied") setDenial(undefined);
    } catch {
      setFeedback({ id, seq: decisionSeq, state: "error" });
    }
  }

  return <Panel id="approval" title={t()("cockpit.approval")} icon="warning" class="cockpit-approval" availability={props.availability} locale={props.locale} hasData={Boolean(props.data)}>
    <Show when={props.data}>{(request) => <div class="cockpit-approval-body">
      <div class="cockpit-card-line"><h3>{request().title}</h3><span class="cockpit-marker" data-tone={needsConfirm() ? "error" : request().risk === "medium" ? "warning" : undefined}>{t()(`cockpit.risk.${request().risk}`)}</span></div>
      <dl class="cockpit-fields">
        <Show when={request().displayCommand || !request().displayArgs}>
          <dt>{t()("cockpit.command")}</dt><dd><Show when={request().displayCommand} fallback={t()("cockpit.preview_unavailable")}><code>{request().displayCommand}</code></Show></dd>
        </Show>
        <Show when={request().displayArgs}>{(args) => <>
          <dt>{t()("cockpit.arguments")}</dt><dd><pre class="cockpit-approval-args"><code>{args()}</code></pre></dd>
        </>}</Show>
        <Show when={request().displayPaths.length}><dt>{t()("cockpit.paths")}</dt><dd><For each={request().displayPaths}>{(path) => <code>{path}</code>}</For></dd></Show>
        <dt>{t()("cockpit.approval_version")}</dt><dd><code>{request().decisionSeq}</code></dd>
      </dl>
      <Show when={request().status === "pending" && request().expiresAtMs !== undefined && request().expiresAtMs! <= now()}><p role="status" class="cockpit-state" data-state="offline">{t()("cockpit.approval_expired")}</p></Show>
      <Show when={request().status === "decided" || state() === "applied"}><p role="status" class="cockpit-state">{t()("cockpit.approval_recorded")}</p></Show>
      <Show when={request().status === "conflict" || state() === "conflict"}><p role="alert" class="cockpit-state" data-state="error">{t()("cockpit.approval_conflict")}</p></Show>
      <Show when={state() === "error"}><p role="alert" class="cockpit-state" data-state="error">{t()("cockpit.approval_error")}</p></Show>
      <Show when={request().status === "pending" && state() !== "applied" && state() !== "conflict"}>
        <form onSubmit={(event) => { event.preventDefault(); void decide("deny"); }}>
          <Show when={request().actions.includes("deny")}>
            <label>{t()("cockpit.denial_note")}
              <textarea rows={2} maxLength={2000} disabled={!available("deny")} value={reason()} onInput={(event) => setDenial({ id: request().id, seq: request().decisionSeq, reason: event.currentTarget.value })} />
            </label>
          </Show>
          <Show when={needsConfirm() && (request().actions.includes("approve") || request().actions.includes("allow_always"))}>
            <label class="cockpit-checkbox"><input type="checkbox" checked={applies(confirmed())} disabled={!available("approve") && !available("allow_always")} onChange={(event) => setConfirmed(event.currentTarget.checked ? { id: request().id, seq: request().decisionSeq } : undefined)} />{t()("cockpit.approval_confirm_risk")}</label>
          </Show>
          <div class="cockpit-button-row">
            <Show when={request().actions.includes("deny")}><Button type="submit" size="sm" variant="secondary" disabled={!available("deny")}>{t()("cockpit.deny")}</Button></Show>
            <Show when={request().actions.includes("approve")}><Button type="button" size="sm" variant="primary" disabled={!available("approve") || (needsConfirm() && !applies(confirmed()))} onClick={() => void decide("approve")}>{t()("cockpit.approve")}</Button></Show>
            <Show when={request().actions.includes("allow_always")}><Button type="button" size="sm" variant="secondary" disabled={!available("allow_always") || (needsConfirm() && !applies(confirmed()))} onClick={() => void decide("allow_always")}>{t()("approval.decision.allow_always")}</Button></Show>
            <Show when={state() === "sending"}><span role="status" class="cockpit-secondary">{t()("cockpit.approval_sending")}</span></Show>
          </div>
        </form>
      </Show>
    </div>}</Show>
  </Panel>;
}
