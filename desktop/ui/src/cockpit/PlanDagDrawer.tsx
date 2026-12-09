import { For, Show } from "solid-js";
import type { PlanReport } from "./model.ts";
import { InlineNote, Panel, count, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";

export function PlanDagDrawer(props: CockpitProps & { data?: PlanReport; onComment?: (stepId: string, note: string) => void | Promise<unknown> }) {
  const t = () => translator(props.locale);
  const labelFor = (id: string) => props.data?.steps.find(step => step.id === id)?.label ?? id;
  return <Panel id="plan" title={t()("cockpit.plan")} icon="plan" availability={props.availability} locale={props.locale} hasData={Boolean(props.data?.steps.length || props.data?.revisions?.length)}
    actions={<Show when={props.data?.revision !== undefined}><span class="cockpit-marker">{t()("cockpit.revision", { value: props.data!.revision! })}</span></Show>}>
    <ol class="cockpit-plan-steps">
      <For each={props.data?.steps}>{(step, index) => <li class="cockpit-plan-step" data-status={step.status}>
        <span class="cockpit-plan-index" aria-hidden="true">{index() + 1}</span>
        <div>
          <div class="cockpit-card-line"><h3>{step.label}</h3><span class="cockpit-marker" data-tone={step.status === "blocked" ? "error" : step.status === "active" ? "accent" : undefined}>{t()(`cockpit.plan_status.${step.status}`)}</span></div>
          <Show when={step.detail}><p class="cockpit-secondary">{step.detail}</p></Show>
          <dl class="cockpit-fields">
            <Show when={step.worker}><dt>{t()("cockpit.worker")}</dt><dd>{step.worker}</dd></Show>
            <Show when={step.elapsedSeconds !== undefined}><dt>{t()("cockpit.elapsed")}</dt><dd>{t()("cockpit.seconds", { value: count(step.elapsedSeconds!, props.locale) })}</dd></Show>
            <Show when={step.dependsOn?.length}><dt>{t()("cockpit.dependencies")}</dt><dd>{step.dependsOn?.map(labelFor).join(" · ")}</dd></Show>
            <Show when={step.writeScope?.length}><dt>{t()("cockpit.write_scope")}</dt><dd><For each={step.writeScope}>{(scope) => <code>{scope}</code>}</For></dd></Show>
            <Show when={step.criteria}><dt>{t()("cockpit.criteria")}</dt><dd>{step.criteria}</dd></Show>
          </dl>
          <Show when={step.comments?.length}><ul class="cockpit-note-history" aria-label={t()("cockpit.comments")}><For each={step.comments}>{(comment) => <li>{comment}</li>}</For></ul></Show>
          <Show when={(step.status === "pending" || step.status === "active") && props.onComment}>
            <InlineNote trigger={t()("cockpit.comment_step")} label={t()("cockpit.comment")} availability={props.availability} locale={props.locale} onSend={(note) => props.onComment?.(step.id, note)} />
          </Show>
        </div>
      </li>}</For>
    </ol>
    <Show when={props.data?.revisions?.length}>
      <details class="cockpit-details"><summary>{t()("cockpit.replans")}</summary><ol class="cockpit-history">
        <For each={props.data?.revisions}>{(revision) => <li><span class="cockpit-marker">{t()("cockpit.revision", { value: revision.revision })}</span><p>{revision.summary}</p></li>}</For>
      </ol></details>
    </Show>
  </Panel>;
}
