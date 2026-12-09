import { createEffect, For, Show } from "solid-js";
import type { Locale } from "../i18n/index.ts";
import { Button } from "../kit/index.ts";
import type { ChatMessage } from "../state/liveProjection.ts";
import type { Translator } from "../i18n/index.ts";
import { renderMarkdown } from "./markdown.ts";

export function LiveChat(props: {
  messages: readonly ChatMessage[];
  draft: string;
  onDraft: (text: string) => void;
  onSubmit: () => void;
  onConfigure: () => void;
  onDismissError: () => void;
  t: Translator;
  locale: Locale;
  readOnly: boolean;
  sending: boolean;
  needsModel: boolean;
  error?: string;
}) {
  let transcript: HTMLDivElement | undefined;
  const time = () => new Intl.DateTimeFormat(props.locale, { hour: "numeric", minute: "2-digit" });
  let atBottom = true;
  createEffect(() => {
    const tail = props.messages.at(-1);
    if (tail && atBottom) queueMicrotask(() => { if (transcript) transcript.scrollTop = transcript.scrollHeight; });
  });

  function submit() {
    if (props.readOnly || props.sending || !props.draft.trim()) return;
    atBottom = true;
    props.onSubmit();
  }

  return <section class="live-chat" aria-label={props.t("ide.live.chat")}>
    <div class="live-chat-messages" role="log" aria-label={props.t("ide.live.chat_history")} ref={transcript} onScroll={event => {
      const node = event.currentTarget;
      atBottom = node.scrollHeight - node.scrollTop - node.clientHeight < 48;
    }}>
      <Show when={props.messages.length} fallback={<div class="live-chat-empty">
        <h1>{props.t("ide.live.chat")}</h1><p>{props.t("ide.live.chat_hint")}</p>
      </div>}>
        <For each={props.messages}>{message => <article class="live-chat-message" data-role={message.role} aria-busy={message.streaming}>
          <header><strong>{props.t(message.role === "user" ? "ide.live.you" : "ide.live.assistant")}</strong>
            <Show when={message.timestamp}>{stamp => <time dateTime={new Date(stamp()).toISOString()}>{time().format(stamp())}</time>}</Show>
          </header>
          <Show when={message.role === "assistant" && !message.streaming} fallback={<p class="live-chat-text">{message.text}</p>}>
            <div class="live-chat-markdown" innerHTML={renderMarkdown(message.text)} />
          </Show>
        </article>}</For>
      </Show>
    </div>
    <div class="live-chat-compose">
      <Show when={props.error}>{error => <div class="live-chat-feedback" role="alert">
        <span>{props.t(error())}</span>
        <Show when={props.needsModel}><Button type="button" size="sm" variant="secondary" onClick={props.onConfigure}>{props.t("ide.configureModels")}</Button></Show>
        <Button type="button" size="sm" variant="ghost" onClick={props.onDismissError}>{props.t("app.dismiss")}</Button>
      </div>}</Show>
      <form onSubmit={event => { event.preventDefault(); submit(); }}>
        <label for="live-chat-message" class="wb-visually-hidden">{props.t("ide.live.message")}</label>
        <textarea id="live-chat-message" placeholder={props.t("ide.live.message_hint")} value={props.draft} readOnly={props.readOnly}
          rows={3} onInput={event => props.onDraft(event.currentTarget.value)} onKeyDown={event => {
            if (event.key === "Enter" && (event.metaKey || event.ctrlKey) && !event.isComposing) { event.preventDefault(); submit(); }
          }} />
        <Button type="submit" variant="primary" disabled={props.readOnly || props.sending || !props.draft.trim()}>
          {props.t(props.sending ? "ide.live.sending" : "ide.live.send")}
        </Button>
      </form>
    </div>
  </section>;
}
