import { VNodeView } from "../components/VNodeView.tsx";
import type { HandleAction } from "../components/VNodeView.tsx";
import { buildInboxRoute } from "../viewmodels/routes.ts";

export function InboxRoute({ input, onAction, onNavigate }: {
  input: Parameters<typeof buildInboxRoute>[0];
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  return <VNodeView tree={buildInboxRoute(input)} onAction={onAction} onNavigate={onNavigate} />;
}
