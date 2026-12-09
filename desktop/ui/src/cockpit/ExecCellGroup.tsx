import { For, Index, Match, Show, Switch, createMemo } from "solid-js";
import { groupExecEvents } from "./model.ts";
import type { ExecEvent, ExecPhase } from "./model.ts";
import { InlineNote, Panel, count, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";

function ToolEvent(props: CockpitProps & { event: ExecEvent }) {
  const t = () => translator(props.locale);
  return <>
    <div class="cockpit-card-line"><strong><code>{props.event.tool}</code></strong>
      <Show when={props.event.status === "failed" || props.event.status === "cancelled"}>
        <span class="cockpit-marker" data-tone="error">{t()(props.event.status === "failed" ? "cockpit.tool.failed" : "cockpit.tool.cancelled")}</span>
      </Show>
      <Show when={props.event.changes}>{(diff) => <span class="cockpit-diff"><span data-diff="add">+{diff().added}</span> <span data-diff="remove">−{diff().removed}</span></span>}</Show>
      <Show when={props.event.exitCode !== undefined}><span class="cockpit-marker" data-tone={props.event.exitCode === 0 ? undefined : "error"}>{t()("cockpit.exit_code", { value: props.event.exitCode! })}</span></Show>
    </div>
    <Show when={props.event.target}><code class="cockpit-tool-target">{props.event.target}</code></Show>
    <Show when={props.event.summary}><p class="cockpit-secondary">{props.event.summary}</p></Show>
    <Show when={props.event.durationMs !== undefined}><span class="cockpit-secondary">{t()("cockpit.milliseconds", { value: count(props.event.durationMs!, props.locale) })}</span></Show>
  </>;
}

export function ExecCellGroup(props: CockpitProps & { data?: readonly ExecPhase[]; onSteer?: (note: string, source?: string) => void | Promise<unknown> }) {
  const t = () => translator(props.locale);
  return <Panel id="execution" title={t()("cockpit.execution")} icon="list" availability={props.availability} locale={props.locale} hasData={Boolean(props.data?.some(phase => phase.events.length))}>
    <Index each={props.data}>{phase => {
      const rows = createMemo(() => groupExecEvents(phase().events));
      return <div class="cockpit-exec-phase">
      <div class="cockpit-card-line"><h3>{phase().title}</h3><Show when={phase().active}><span class="cockpit-marker" data-tone="accent">{t()("cockpit.pulse.executing")}</span></Show></div>
      <Index each={rows()}>{(row, index) => {
        const effect = () => { const item = row(); return item.kind === "effect" ? item.event : undefined; };
        const exploration = () => { const item = row(); return item.kind === "explore" ? item.events : undefined; };
        return <Switch>
          <Match when={effect()}>{event => <div class="cockpit-effect"><ToolEvent event={event()} locale={props.locale} /></div>}</Match>
          <Match when={exploration()}>{events => <Exploration events={events()} active={phase().active && index === rows().length - 1} locale={props.locale} />}</Match>
        </Switch>;
      }}</Index>
      <Show when={phase().active && props.onSteer}>
        <InlineNote trigger={t()("cockpit.steer")} label={t()("cockpit.steering_note")} availability={props.availability} locale={props.locale} onSend={(note) => props.onSteer?.(note, phase().id ?? phase().title)} />
      </Show>
    </div>;
    }}</Index>
  </Panel>;
}

function Exploration(props: CockpitProps & { events: readonly ExecEvent[]; active?: boolean }) {
  const t = () => translator(props.locale);
  const duration = createMemo(() => props.events.every(event => typeof event.durationMs === "number")
    ? props.events.reduce((sum, event) => sum + event.durationMs!, 0) : undefined);
  const latestTarget = () => props.events.at(-1)?.target;
  return <details class="cockpit-details cockpit-exploration">
    <summary>{t()("cockpit.exploration", {
      reads: props.events.filter(event => event.kind === "read").length,
      searches: props.events.filter(event => event.kind === "search").length,
      inspections: props.events.filter(event => event.kind === "inspect").length,
    })}<Show when={duration() !== undefined}> · {t()("cockpit.milliseconds", { value: count(duration()!, props.locale) })}</Show>
      <Show when={props.active && latestTarget()}>{target => <> · {t()("cockpit.exploration_active", { target: target() })}</>}</Show>
    </summary>
    <ol class="cockpit-tool-events"><For each={props.events}>{event => <li><ToolEvent event={event} locale={props.locale} /></li>}</For></ol>
  </details>;
}
