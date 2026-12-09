import { For, Show } from "solid-js";
import { Button, Icon } from "../kit/index.ts";
import type { MissionPulse, PulseStatus } from "./model.ts";
import { Availability, count, percentage, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";

export function MissionPulseBar(props: CockpitProps & {
  data?: MissionPulse;
  planOpen?: boolean;
  selectedWorker?: string;
  onOpenPlan?: () => void;
  onOpenDecision?: () => void;
  onSelectWorker?: (id: string) => void;
  onPause?: () => void;
  onSteer?: () => void;
  onStop?: () => void;
  connectionNotice?: string;
}) {
  const t = () => translator(props.locale);
  const stateLabel = (status: PulseStatus) => t()(`cockpit.pulse.${status}`);
  const controlsEnabled = () => (props.availability ?? "ready") === "ready";
  const dollars = (value: number) => new Intl.NumberFormat(props.locale ?? "en", { style: "currency", currency: "USD", currencyDisplay: "narrowSymbol", maximumFractionDigits: 6 }).format(value);
  return <section class="cockpit-mission" data-cockpit="mission" data-availability={props.availability ?? "ready"} aria-label={t()("cockpit.mission")}>
    <Show when={!props.connectionNotice}>
      <Availability availability={props.availability} locale={props.locale} hasData={Boolean(props.data)} />
    </Show>
    <Show when={props.connectionNotice}>{notice => <div class="cockpit-state cockpit-connection-notice" data-state="offline" role="status">{notice()}</div>}</Show>
    <Show when={props.availability !== "loading" && props.data}>
      {(mission) => <>
        <div class="cockpit-mission-goal">
          <Show when={props.onOpenPlan} fallback={<strong>{mission().goal}</strong>}>
            <button type="button" class="cockpit-goal-button" aria-expanded={props.planOpen} onClick={() => props.onOpenPlan?.()}>
              <Icon name="plan" size={17} /><strong>{mission().goal}</strong><Icon name="chevron" size={13} />
            </button>
          </Show>
          <Show when={mission().step}>{(step) => <p>{t()("cockpit.step", step())}</p>}</Show>
        </div>
        <div class="cockpit-mission-status" aria-live="polite">
          <Show when={mission().status === "waiting" && props.onOpenDecision}
            fallback={<div class="cockpit-status" data-status={mission().status}><span class="cockpit-dot" aria-hidden="true" />{stateLabel(mission().status)}</div>}>
            <button type="button" class="cockpit-status cockpit-status-button" data-status="waiting" onClick={() => props.onOpenDecision?.()}>
              <span class="cockpit-dot" aria-hidden="true" />{stateLabel("waiting")}
            </button>
          </Show>
          <Show when={mission().detail}><span class="cockpit-mission-detail">{mission().detail}</span></Show>
          <Show when={mission().sequence !== undefined}><span class="cockpit-mission-detail" data-sequence={mission().sequence}>{t()("cockpit.pulse.sequence", { value: mission().sequence! })}</span></Show>
          <Show when={mission().elapsedSeconds !== undefined}><span class="cockpit-mission-detail">{t()("cockpit.seconds", { value: count(mission().elapsedSeconds!, props.locale) })}</span></Show>
        </div>
        <Show when={mission().workers?.length}>
          <ul class="cockpit-workers" aria-label={t()("cockpit.workers")}>
            <For each={mission().workers}>{(worker) => {
              const content = () => <><span class="cockpit-dot" aria-hidden="true" /><span>{worker.label}</span><span class="cockpit-sr">{stateLabel(worker.status)}{worker.summary && ` · ${worker.summary}`}</span></>;
              return <li data-status={worker.status}>
                <Show when={props.onSelectWorker} fallback={<span class="cockpit-worker" title={worker.summary}>{content()}</span>}>
                  <button type="button" class="cockpit-worker" title={worker.summary} aria-pressed={worker.id === props.selectedWorker} onClick={() => props.onSelectWorker?.(worker.id)}>{content()}</button>
                </Show>
              </li>;
            }}</For>
          </ul>
        </Show>
        <Show when={mission().budget && mission().budget!.limitTokens > 0 ? mission().budget : undefined}>
          {(budget) => {
            const utilization = () => percentage(budget().usedTokens / budget().limitTokens * 100);
            return <div class="cockpit-budget" data-warning={utilization() >= 80 ? "true" : undefined}>
              <div class="cockpit-budget-title"><span>{t()("cockpit.budget")}</span><strong>{utilization()}%</strong></div>
              <progress max={100} value={utilization()} aria-label={t()("cockpit.budget")} />
              <div class="cockpit-mission-detail">{t()("cockpit.token_usage", { used: count(budget().usedTokens, props.locale), limit: count(budget().limitTokens, props.locale) })}</div>
              <Show when={budget().cachePercent !== undefined}><div class="cockpit-mission-detail">{t()("cockpit.cache", { value: percentage(budget().cachePercent!) })}</div></Show>
              <Show when={budget().estimatedUsd !== undefined}><div class="cockpit-mission-detail">{t()("cockpit.cost", { value: dollars(budget().estimatedUsd!) })}</div></Show>
            </div>;
          }}
        </Show>
        <Show when={mission().spend && Number.isFinite(mission().spend!.usedUsd) ? mission().spend : undefined}>
          {(spend) => {
            const limit = () => Number.isFinite(spend().limitUsd) && spend().limitUsd! > 0 ? spend().limitUsd : undefined;
            const utilization = () => limit() ? percentage(spend().usedUsd / limit()! * 100) : undefined;
            return <div class="cockpit-budget" data-warning={(utilization() ?? 0) >= 80 ? "true" : undefined}>
              <div class="cockpit-budget-title"><span>{t()("cockpit.spend")}</span><Show when={utilization() !== undefined}><strong>{utilization()}%</strong></Show></div>
              <Show when={utilization() !== undefined}><progress max={100} value={utilization()} aria-label={t()("cockpit.spend")} /></Show>
              <div class="cockpit-mission-detail">{limit() ? t()("cockpit.spend_usage", { used: dollars(spend().usedUsd), limit: dollars(limit()!) }) : dollars(spend().usedUsd)}</div>
            </div>;
          }}
        </Show>
        <Show when={props.onPause || props.onSteer || props.onStop}>
          <div class="cockpit-button-row cockpit-mission-actions">
            <Show when={props.onPause}><Button variant="ghost" size="icon" aria-label={t()("cockpit.pause")} title={t()("cockpit.pause")} disabled={!controlsEnabled()} onClick={() => props.onPause?.()}><Icon name="pause" size={15} /></Button></Show>
            <Show when={props.onSteer}><Button variant="ghost" size="sm" disabled={!controlsEnabled()} onClick={() => props.onSteer?.()}>{t()("cockpit.steer")}</Button></Show>
            <Show when={props.onStop}><Button variant="danger" size="icon" aria-label={t()("cockpit.stop")} title={t()("cockpit.stop")} disabled={!controlsEnabled()} onClick={() => props.onStop?.()}><Icon name="stop" size={14} /></Button></Show>
          </div>
        </Show>
      </>}
    </Show>
  </section>;
}
