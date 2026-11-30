import { VNodeView } from "../components/VNodeView.tsx";
import type { HandleAction } from "../components/VNodeView.tsx";
import { buildSettingsRoute } from "../viewmodels/routes.ts";

export function SettingsRoute({ input, onAction, onNavigate }: {
  input: Parameters<typeof buildSettingsRoute>[0];
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  return <VNodeView tree={buildSettingsRoute(input)} onAction={onAction} onNavigate={onNavigate} />;
}
