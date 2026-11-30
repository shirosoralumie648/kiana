import { VNodeView } from "../components/VNodeView.tsx";
import type { HandleAction } from "../components/VNodeView.tsx";
import { buildWorkListRoute } from "../viewmodels/routes.ts";

export function WorkListRoute({ input, onAction, onNavigate }: {
  input: Parameters<typeof buildWorkListRoute>[0];
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  return <VNodeView tree={buildWorkListRoute(input)} onAction={onAction} onNavigate={onNavigate} />;
}
