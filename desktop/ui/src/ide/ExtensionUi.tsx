/** Tracks extension UI requests and renders prompts and notifications for the active session. */

import { createMemo, createSignal, For, Match, Show, Switch } from "solid-js";
import type { Accessor } from "solid-js";
import type { DaemonEvent, ExtensionUiReply, KianaDaemonClient } from "../api/kianaClient.ts";
import { Button, Dialog } from "../kit/index.ts";
import type { Translator } from "../i18n/index.ts";

type PromptMethod = "confirm" | "select" | "input" | "editor";
type Level = "info" | "warning" | "error";

interface Scope {
  readonly spaceId: string;
  readonly sessionId: string;
}

interface Prompt extends Scope {
  readonly id: string;
  readonly method: PromptMethod;
  readonly title?: string;
  readonly message?: string;
  readonly placeholder?: string;
  readonly prefill?: string;
  readonly options: readonly string[];
}

interface Notification extends Scope {
  readonly id: string;
  readonly message: string;
  readonly level: Level;
}

interface Status extends Scope {
  readonly key: string;
  readonly text: string;
}

const promptMethods = ["confirm", "select", "input", "editor"] as const;
const text = (value: unknown) => typeof value === "string" ? value : undefined;

function without<K, V>(current: ReadonlyMap<K, V>, key: K) {
  if (!current.has(key)) return current;
  const next = new Map(current);
  next.delete(key);
  return next;
}

/** Creates session-scoped extension prompts and notification state. */
export function createExtensionUi(spaceId: Accessor<string | undefined>, sessionId: Accessor<string | undefined>) {
  const [requests, setRequests] = createSignal<ReadonlyMap<string, Prompt>>(new Map());
  const [notices, setNotices] = createSignal<ReadonlyMap<string, Notification>>(new Map());
  const [statuses, setStatuses] = createSignal<ReadonlyMap<string, Status>>(new Map());
  const matches = (scope: Scope) => scope.spaceId === spaceId() && scope.sessionId === sessionId();

  function onEvent(event: DaemonEvent) {
    if (event.type !== "extension.ui.request" && event.type !== "extension.ui.closed") return;
    const id = text(event.request_id);
    const eventSpace = text(event.space_id);
    const eventSession = text(event.session_id);
    if (!id || !eventSpace || !eventSession) return;
    if (event.type === "extension.ui.closed") {
      setRequests(current => without(current, id));
      return;
    }
    const scope = { spaceId: eventSpace, sessionId: eventSession };
    if (event.method === "notify") {
      const message = text(event.message);
      const level = event.level === "warning" || event.level === "error" ? event.level : "info";
      if (message) setNotices(current => {
        if (current.has(id)) return current;
        return new Map([...current.entries()].slice(-19)).set(id, { ...scope, id, message, level });
      });
      return;
    }
    if (event.method === "set_status") {
      const key = text(event.key);
      if (key) {
        const identity = JSON.stringify([eventSpace, eventSession, key]);
        const value = text(event.text);
        setStatuses(current => value
          ? new Map(current).set(identity, { ...scope, key, text: value })
          : without(current, identity));
      }
      return;
    }
    const method = promptMethods.find(item => item === event.method);
    if (method) setRequests(current => new Map(current).set(id, {
      ...scope, id, method, title: text(event.title), message: text(event.message),
      placeholder: text(event.placeholder), prefill: text(event.prefill),
      options: Array.isArray(event.options) ? event.options.filter(item => typeof item === "string") : [],
    }));
  }

  return {
    onEvent,
    prompt: createMemo(() => [...requests().values()].find(matches)),
    notifications: createMemo(() => [...notices().values()].filter(matches)),
    statuses: createMemo(() => [...statuses().values()].filter(matches)),
    close: (id: string) => setRequests(current => without(current, id)),
    dismiss: (id: string) => setNotices(current => without(current, id)),
    reset() {
      setRequests(new Map());
      setNotices(new Map());
      setStatuses(new Map());
    },
  };
}

/** Renders the current extension prompt and forwards the user's response. */
export function ExtensionPrompt(props: {
  prompt: Prompt;
  t: Translator;
  connected: boolean;
  onReply: (id: string, reply: ExtensionUiReply) => ReturnType<KianaDaemonClient["respondToExtension"]>;
  onClose: (id: string) => void;
}) {
  const [value, setValue] = createSignal(props.prompt.prefill ?? "");
  const [sending, setSending] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const disabled = () => !props.connected || sending();

  async function answer(reply: ExtensionUiReply) {
    if (disabled()) return;
    setSending(true);
    setFailed(false);
    try {
      await props.onReply(props.prompt.id, reply);
      props.onClose(props.prompt.id);
    } catch {
      setFailed(true);
    } finally {
      setSending(false);
    }
  }

  const cancel = () => void answer({ cancelled: true });
  const fieldLabel = () => props.prompt.title || props.t("ide.extension.value");
  return <Dialog open onOpenChange={open => { if (!open) cancel(); }} preventBackdropDismiss
    title={props.prompt.title || props.t(`ide.extension.${props.prompt.method}`)}
    description={props.prompt.message} closeLabel={props.t("app.dismiss")} class="live-extension-dialog">
    <Show when={failed()}><p role="alert">{props.t("ide.extension.reply_failed")}</p></Show>
    <Switch>
      <Match when={props.prompt.method === "confirm"}>
        <div class="live-maintenance-actions">
          <Button type="button" variant="primary" disabled={disabled()} onClick={() => void answer({ confirmed: true })}>
            {props.t("ide.extension.confirm")}
          </Button>
          <Button type="button" variant="secondary" disabled={disabled()} onClick={() => void answer({ confirmed: false })}>
            {props.t("ide.extension.decline")}
          </Button>
        </div>
      </Match>
      <Match when={props.prompt.method === "select"}>
        <ul class="live-extension-options"><For each={props.prompt.options}>{option => <li>
          <Button type="button" variant="secondary" disabled={disabled()} onClick={() => void answer({ value: option })}>{option}</Button>
        </li>}</For></ul>
      </Match>
      <Match when={props.prompt.method === "input" || props.prompt.method === "editor"}>
        <form onSubmit={event => { event.preventDefault(); void answer({ value: value() }); }}>
          <Show when={props.prompt.method === "input"}
            fallback={<textarea aria-label={fieldLabel()} placeholder={props.prompt.placeholder} value={value()}
              onInput={event => setValue(event.currentTarget.value)} disabled={disabled()} />}>
            <input type="text" aria-label={fieldLabel()} placeholder={props.prompt.placeholder} value={value()}
              onInput={event => setValue(event.currentTarget.value)} disabled={disabled()} />
          </Show>
          <Button type="submit" variant="primary" disabled={disabled()}>{props.t("ide.extension.submit")}</Button>
        </form>
      </Match>
    </Switch>
    <Button type="button" variant="ghost" onClick={cancel} disabled={disabled()}>{props.t("ide.extension.cancel")}</Button>
  </Dialog>;
}

/** Displays notifications from the current extension session. */
export function ExtensionNotifications(props: {
  notices: readonly Notification[];
  onDismiss: (id: string) => void;
  t: Translator;
}) {
  return <For each={props.notices}>{notice => <div class="live-extension-notice" data-level={notice.level}>
    <p role={notice.level === "error" ? "alert" : "status"}>{notice.message}</p>
    <Button type="button" variant="ghost" size="sm" onClick={() => props.onDismiss(notice.id)}>{props.t("app.dismiss")}</Button>
  </div>}</For>;
}
