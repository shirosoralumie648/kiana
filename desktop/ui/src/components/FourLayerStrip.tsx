import { VNodeView } from "./VNodeView.tsx";
import type { HandleAction } from "./VNodeView.tsx";
import { buildFourLayerStrip } from "../viewmodels/objects.ts";

export function FourLayerStrip({ input, onAction, onNavigate }: {
  input: Parameters<typeof buildFourLayerStrip>[0];
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  return <VNodeView tree={buildFourLayerStrip(input)} onAction={onAction} onNavigate={onNavigate} />;
}
