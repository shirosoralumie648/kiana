import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import type { Translator } from "../i18n/index.ts";
import { attachGhostty, type TerminalChannel } from "./terminal.ts";

export function TerminalPane(props: { channel: TerminalChannel; t: Translator; active?: boolean; label?: string }) {
  let host!: HTMLDivElement;
  const [notice, setNotice] = createSignal<"loading" | "unavailable" | undefined>("loading");
  const [connection, setConnection] = createSignal<Awaited<ReturnType<typeof attachGhostty>>>();

  createEffect(() => {
    const channel = props.channel;
    const surface = document.createElement("div");
    surface.className = "session-terminal-surface";
    host.append(surface);
    let disposed = false;
    let instance: Awaited<ReturnType<typeof attachGhostty>> | undefined;
    setConnection(undefined);
    setNotice("loading");
    onCleanup(() => {
      disposed = true;
      instance?.dispose();
      surface.remove();
    });
    void attachGhostty(surface, channel).then(result => {
      if (disposed) result.dispose();
      else {
        instance = result;
        setConnection(result);
        setNotice(undefined);
      }
    }, () => {
      if (!disposed) setNotice("unavailable");
    });
  });
  createEffect(() => { if (props.active) connection()?.focus(); });

  return <>
    <Show when={notice()}>{state => <p role="status">{props.t(`session.terminal.${state()}`)}</p>}</Show>
    <div class="session-terminal" ref={host} aria-label={props.label ?? props.t("ide.terminal")} />
  </>;
}
