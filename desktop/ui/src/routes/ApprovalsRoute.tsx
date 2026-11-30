import { VNodeView } from "../components/VNodeView.tsx";
import type { HandleAction } from "../components/VNodeView.tsx";
import { buildApprovalsRoute } from "../viewmodels/routes.ts";

export function ApprovalsRoute({ input, onAction, onNavigate }: {
  input: Parameters<typeof buildApprovalsRoute>[0];
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  return <VNodeView tree={buildApprovalsRoute(input)} onAction={onAction} onNavigate={onNavigate} />;
}
