import { VNodeView } from "../components/VNodeView.tsx";
import type { HandleAction } from "../components/VNodeView.tsx";
import { buildWorkbenchRoute } from "../viewmodels/routes.ts";

export function WorkbenchRoute({ input, onAction, onNavigate }: {
  input: Parameters<typeof buildWorkbenchRoute>[0];
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  return <VNodeView tree={buildWorkbenchRoute(input)} onAction={onAction} onNavigate={onNavigate} />;
}
