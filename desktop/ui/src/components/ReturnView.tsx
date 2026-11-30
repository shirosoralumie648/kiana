import { VNodeView } from "./VNodeView.tsx";
import type { HandleAction } from "./VNodeView.tsx";
import { buildReturnView } from "../viewmodels/objects.ts";

export function ReturnView({ input, onAction, onNavigate }: {
  input: Parameters<typeof buildReturnView>[0];
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  return <VNodeView tree={buildReturnView(input)} onAction={onAction} onNavigate={onNavigate} />;
}
