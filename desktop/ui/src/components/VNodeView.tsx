import { createElement, useRef, useState } from "react";
import type { FormEvent, KeyboardEvent, MouseEvent, ReactNode } from "react";
import { routeKey } from "../viewmodels/a11y_keys.ts";
import type { Json, ViewAction, VNode } from "../viewmodels/types.ts";

export type HandleAction = (action: ViewAction, values?: Readonly<Record<string, Json>>) => void | Promise<void>;

function focusDialog(dialog: HTMLDialogElement) {
  const defaultFocus = dialog.querySelector<HTMLElement>('[data-focus-default="true"]:not(:disabled)');
  (defaultFocus ?? focusable(dialog)[0])?.focus();
}

function focusable(dialog: HTMLDialogElement) {
  return Array.from(dialog.querySelectorAll<HTMLElement>(
    'button, input, textarea, select, a[href], summary, [tabindex="0"]',
  )).filter(el => !el.matches(":disabled, [type=hidden]") && el.getClientRects().length > 0
    && (!(el instanceof HTMLInputElement) || el.type !== "radio" || el.checked
      || !Array.from(dialog.querySelectorAll<HTMLInputElement>('input[type="radio"]')).some(radio => radio.name === el.name && radio.checked)));
}

function handleDialogKey(event: KeyboardEvent<HTMLDialogElement>) {
  const dialog = event.currentTarget;
  const action = routeKey(event.nativeEvent, {}, { dismissible: true });
  if (action === "dismiss-modal") {
    event.preventDefault();
    dialog.close();
  }
  if (action === "trap-forward" || action === "trap-backward") {
    const items = focusable(dialog);
    const current = items.indexOf(document.activeElement as HTMLElement);
    const backward = action === "trap-backward";
    if (current < 0 || current === (backward ? 0 : items.length - 1)) {
      event.preventDefault();
      (backward ? items.at(-1) : items[0])?.focus();
    }
  }
}

export function VNodeView({ tree, onAction, onNavigate }: {
  tree: VNode;
  onAction?: HandleAction;
  onNavigate?: (url: string) => void;
}) {
  const actions = new Map<string, ViewAction>();
  const running = useRef(false);
  const opener = useRef<HTMLButtonElement | null>(null);
  const reviewId = useRef<string | undefined>(undefined);
  const modalSnapshot = useRef<string | undefined>(undefined);
  const [modalFeedback, setModalFeedback] = useState("");
  const [pending, setPending] = useState(false);

  function signature(dialog: HTMLDialogElement) {
    return JSON.stringify([dialog.dataset.reviewVersion, Array.from(dialog.querySelectorAll("[data-view-action]"))
      .map(element => {
        const action = actions.get(element.getAttribute("data-view-action") ?? "");
        return action?.kind === "command" ? [action.name, action.payload, action.expiresAt] : null;
      })]);
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const submitter = (event.nativeEvent as SubmitEvent).submitter;
    const key = submitter?.getAttribute("data-view-action");
    const action = key ? actions.get(key) : undefined;
    if (action?.kind !== "command" || !submitter || submitter.matches(":disabled") || running.current || !onAction) return;
    const values: Record<string, Json> = {};
    for (const [name, value] of new FormData(event.currentTarget)) {
      if (typeof value === "string") values[name] = name === "scope" ? value
        : ["confirmed", "risk_confirmed", "stale_facts_ack"].includes(name) ? true : value.trim();
    }
    const dialog = event.currentTarget.closest("dialog");
    if (dialog && modalSnapshot.current !== signature(dialog)) {
      setModalFeedback("This request changed. Close and reopen it before deciding.");
      return;
    }
    setModalFeedback("");
    running.current = true;
    setPending(true);
    try {
      await onAction(action, values);
      if (dialog?.open) dialog.close();
    } catch {
      if (dialog?.open) setModalFeedback("The decision could not be recorded. Close this dialog for request details.");
    } finally {
      running.current = false;
      setPending(false);
    }
  }

  function render(item: VNode, path: string): ReactNode {
    if (item.tag === "#text") return item.text;
    const props: Record<string, unknown> = { key: path };
    for (const [name, value] of Object.entries(item.attrs ?? {})) props[name === "class" ? "className" : name] = value;
    if (item.tag === "form") props.onSubmit = submit;
    if (item.tag === "a" && onNavigate && typeof props.href === "string"
      && (props.href.startsWith("/") || props.href.startsWith("?"))) {
      props.onClick = (event: MouseEvent<HTMLAnchorElement>) => {
        if (event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        onNavigate(event.currentTarget.getAttribute("href")!);
      };
    }
    if (item.action?.kind === "command") {
      actions.set(path, item.action);
      props["data-view-action"] = path;
      props.disabled = Boolean(props.disabled || pending || !onAction);
    } else if (item.action?.kind === "select-approval") {
      const action = item.action;
      props.onChange = () => void onAction?.(action);
    } else if (item.action) {
      const action = item.action;
      props.onClick = (event: MouseEvent<HTMLElement>) => {
        if (action.kind === "dismiss") event.currentTarget.closest("dialog")?.close();
        else void Promise.resolve(onAction?.(action)).catch(() => {});
      };
    }
    if (props["data-open-dialog"]) props.onClick = (event: MouseEvent<HTMLButtonElement>) => {
      const dialog = event.currentTarget.parentElement?.querySelector("dialog");
      if (!dialog || dialog.open) return;
      opener.current = event.currentTarget;
      reviewId.current = event.currentTarget.closest<HTMLElement>("[data-approval-review]")?.dataset.approvalReview;
      modalSnapshot.current = signature(dialog);
      setModalFeedback("");
      dialog.showModal();
      focusDialog(dialog);
      if (reviewId.current) void onAction?.({ kind: "review-approval", id: reviewId.current, open: true });
    };
    if (item.tag === "dialog") {
      props.onKeyDown = handleDialogKey;
      props.onCancel = (event: FormEvent<HTMLDialogElement>) => event.preventDefault();
      props.onClose = (event: FormEvent<HTMLDialogElement>) => {
        event.currentTarget.querySelectorAll("form").forEach(form => form.reset());
        opener.current?.focus();
        opener.current = null;
        if (reviewId.current) void onAction?.({ kind: "review-approval", id: reviewId.current, open: false });
        reviewId.current = undefined;
        modalSnapshot.current = undefined;
        setModalFeedback("");
      };
    }
    if (["input", "br", "hr"].includes(item.tag)) return createElement(item.tag, props);
    const children = (item.children ?? []).map((child, index) =>
      render(child, `${path}.${child.attrs?.id ?? child.attrs?.["data-testid"] ?? ""}.${index}`));
    if (item.tag === "dialog") children.push(createElement("p", { key: "modal-feedback", role: "status" }, modalFeedback));
    return createElement(item.tag, props, item.text, ...children);
  }

  return render(tree, "root");
}
