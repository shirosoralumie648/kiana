import { For, Show } from "solid-js";
import { DecisionCard } from "./DecisionCard.tsx";
import { ExecCellGroup } from "./ExecCellGroup.tsx";
import { InlineApprovalCard } from "./InlineApprovalCard.tsx";
import type { ApprovalInput, ApprovalResult, CockpitData, FileReference } from "./model.ts";
import type { CockpitProps } from "./shared.tsx";

export function CockpitPane(props: CockpitProps & {
  data?: CockpitData;
  onOpenFile?: (reference: FileReference) => void;
  onSteer?: (note: string, source?: string) => void;
  onApproval?: (input: ApprovalInput) => ApprovalResult | Promise<ApprovalResult>;
}) {
  return <div class="cockpit-pane">
    <ExecCellGroup data={props.data?.execution} availability={props.availability} locale={props.locale} onSteer={props.onSteer} />
    <Show when={props.data?.decisions?.length} fallback={<DecisionCard availability={props.availability} locale={props.locale} />}>
      <For each={props.data?.decisions}>{(decision) => <DecisionCard data={decision} availability={props.availability} locale={props.locale} onOpenFile={props.onOpenFile} onSteer={props.onSteer} />}</For>
    </Show>
    <InlineApprovalCard data={props.data?.approval} availability={props.availability} locale={props.locale} onDecision={props.onApproval} />
  </div>;
}
