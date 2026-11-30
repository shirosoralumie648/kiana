import { VNodeView } from "./VNodeView.tsx";
import type { HandleAction } from "./VNodeView.tsx";
import { buildSpecTestConflictCard } from "../viewmodels/objects.ts";

export function SpecTestConflictCard({ input, onAction, onNavigate }: {
  input: Parameters<typeof buildSpecTestConflictCard>[0];
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  return <VNodeView tree={buildSpecTestConflictCard(input)} onAction={onAction} onNavigate={onNavigate} />;
}
