import type { Host, Snapshot } from './host';

export type Planning = {
  permission: string | null;
  mode: 'normal' | 'plan' | 'ask_only';
  revision: number;
  available: boolean;
  can_start_ask_only: boolean;
  can_leave_plan: boolean;
  document: { text: string; editable: boolean; truncated: boolean } | null;
  steps: { text: string; status: string }[];
};

type AskQuestion = {
  header: string;
  question: string;
  multiSelect: boolean;
  options: { label: string; description?: string }[];
};

export type Dialog = { request_id: string; session_id: string; space_id: string } & (
  | { method: 'ask_user'; request: { questions: AskQuestion[] } }
  | { method: 'plan_approval'; strict: boolean }
);

export async function planningAction(
  host: Host,
  view: Snapshot,
  dialogs: Dialog[],
  message: Record<string, unknown>,
) {
  if (!view.planning) return;
  if (message.action === 'planningReply') {
    const dialog = dialogs.find((item) => item.request_id === message.id);
    if (!dialog) return;
    if (dialog.method === 'plan_approval') {
      const feedback = typeof message.feedback === 'string' ? message.feedback.trim() : '';
      if (message.choice === 'accept_manual') {
        return host.replyDialog(dialog.request_id, { value: 'accept_manual' });
      }
      if (message.choice === 'keep_planning' && feedback.length <= 8192) {
        return host.replyDialog(dialog.request_id, {
          value: 'keep_planning',
          ...(feedback && { feedback }),
        });
      }
    } else if (message.cancelled === true) {
      return host.replyDialog(dialog.request_id, { cancelled: true });
    } else if (
      Array.isArray(message.answers) &&
      message.answers.length === dialog.request.questions.length
    ) {
      return host.replyDialog(dialog.request_id, { answers: message.answers });
    }
    return;
  }
  if (message.action !== 'planningMode') return;
  const action = message.value;
  if (action === 'save') {
    const content = message.content;
    if (typeof content !== 'string' || message.revision !== view.planning.revision) return;
    return host.updatePlanning(view, action, { content });
  }
  if (action === 'enter' || action === 'leave' || action === 'ask_only' || action === 'end_ask_only') {
    return host.updatePlanning(view, action);
  }
}
