import { For, Show } from "solid-js";
import type { DecisionRecord, FileReference } from "./model.ts";
import { FileChip, InlineNote, Panel, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";

export function DecisionCard(props: CockpitProps & {
  data?: DecisionRecord;
  onOpenFile?: (reference: FileReference) => void;
  onSteer?: (note: string, source?: string) => void | Promise<unknown>;
}) {
  const t = () => translator(props.locale);
  return <Panel id="decision" title={t()("cockpit.decision")} icon="branch" class="cockpit-decision" availability={props.availability} locale={props.locale} hasData={Boolean(props.data)}>
    <Show when={props.data}>{(decision) => <div class="cockpit-decision-body">
      <div class="cockpit-card-line"><h3>{decision().title}</h3>
        <Show when={decision().stale}><span class="cockpit-marker" data-tone="warning">{t()("cockpit.stale")}</span></Show>
      </div>
      <p>{decision().conclusion}</p>
      <Show when={decision().alternative}><p class="cockpit-secondary"><strong>{t()("cockpit.alternative")}</strong> {decision().alternative}</p></Show>
      <Show when={decision().evidence?.length}>
        <ul class="cockpit-reference-list" aria-label={t()("cockpit.references")}><For each={decision().evidence}>{(reference) => <li><FileChip reference={reference} locale={props.locale} onOpen={props.onOpenFile} /></li>}</For></ul>
      </Show>
      <Show when={decision().pivot}>{(pivot) => <p class="cockpit-pivot"><span class="cockpit-marker" data-tone="warning">{t()("cockpit.pivot", { attempt: pivot().attempt })}</span>{pivot().summary}</p>}</Show>
      <Show when={decision().steering?.length}><ul class="cockpit-note-history" aria-label={t()("cockpit.steering_note")}><For each={decision().steering}>{(note) => <li>{note}</li>}</For></ul></Show>
      <Show when={props.onSteer && decision().steerable !== false}>
        <InlineNote trigger={t()("cockpit.steer")} label={t()("cockpit.steering_note")} availability={props.availability} locale={props.locale} onSend={(note) => props.onSteer?.(note, decision().id)} />
      </Show>
    </div>}</Show>
  </Panel>;
}
