import { VNodeView } from "./VNodeView.tsx";
import type { HandleAction } from "./VNodeView.tsx";
import { buildApprovalCenter } from "../viewmodels/objects.ts";

export function ApprovalCenter({ input, onAction, onNavigate }: {
  input: Parameters<typeof buildApprovalCenter>[0];
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  return <VNodeView tree={buildApprovalCenter(input)} onAction={onAction} onNavigate={onNavigate} />;
}
