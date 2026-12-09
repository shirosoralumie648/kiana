import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import type { Accessor } from "solid-js";
import type { KianaDaemonClient, SpaceInfo } from "../api/kianaClient.ts";
import { Button } from "../kit";
import type { Translator } from "../i18n/index.ts";
import type { TerminalChannel } from "./terminal.ts";
import { TerminalPane } from "./TerminalPane.tsx";

type TerminalState = { kind: "opening" | "open" | "closed" } | { kind: "exited"; code: number };
type Output = string | Uint8Array;

function terminalSocketChannel(socket: WebSocket, writable: Accessor<boolean>, initialSize: { cols: number; rows: number }) {
  const [state, setState] = createSignal<TerminalState>({ kind: "opening" });
  let outputListener: ((data: Output) => void) | undefined;
  const earlyOutput: Output[] = [];
  const maxStartupBytes = 256 * 1024;
  let startupBytes = 0;
  let size = initialSize;

  function emit(data: Output) {
    if (outputListener) outputListener(data);
    else {
      earlyOutput.push(data);
      startupBytes += data.length;
      while (startupBytes > maxStartupBytes) startupBytes -= earlyOutput.shift()!.length;
    }
  }

  function send(frame: object) {
    if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify(frame));
  }

  function opened() {
    setState({ kind: "open" });
    send({ type: "resize", ...size });
  }

  function closed() {
    setState(current => current.kind === "exited" ? current : { kind: "closed" });
  }

  function received(event: MessageEvent<unknown>) {
    if (event.data instanceof ArrayBuffer) {
      emit(new Uint8Array(event.data));
      return;
    }
    if (typeof event.data !== "string") return;
    try {
      const frame = JSON.parse(event.data) as { type?: unknown; data?: unknown; code?: unknown };
      if (frame.type === "output" && typeof frame.data === "string") emit(frame.data);
      if (frame.type === "exit" && typeof frame.code === "number") setState({ kind: "exited", code: frame.code });
    } catch {
      // Terminal text frames are protocol messages. Raw terminal output is binary.
    }
  }

  socket.binaryType = "arraybuffer";
  socket.addEventListener("open", opened);
  socket.addEventListener("close", closed);
  socket.addEventListener("error", closed);
  socket.addEventListener("message", received);
  if (socket.readyState === WebSocket.OPEN) opened();
  else if (socket.readyState >= WebSocket.CLOSING) closed();

  const channel: TerminalChannel = {
    send(data) { if (writable()) send({ type: "input", data }); },
    resize(cols, rows) {
      if (cols < 1 || rows < 1 || cols > 65535 || rows > 65535 || size.cols === cols && size.rows === rows) return;
      size = { cols, rows };
      send({ type: "resize", ...size });
    },
    onOutput(listener) {
      outputListener = listener;
      earlyOutput.forEach(listener);
      earlyOutput.length = 0;
      startupBytes = 0;
      return () => { if (outputListener === listener) outputListener = undefined; };
    },
  };
  return { state, channel, dispose() {
    socket.removeEventListener("open", opened);
    socket.removeEventListener("close", closed);
    socket.removeEventListener("error", closed);
    socket.removeEventListener("message", received);
    if (socket.readyState < WebSocket.CLOSING) socket.close();
  } };
}

interface Tab {
  id: string;
  spaceId: string;
  number: number;
  terminal: ReturnType<typeof terminalSocketChannel>;
}

export function LiveTerminalTabs(props: { client: KianaDaemonClient; space: Accessor<SpaceInfo | undefined>;
  connected: Accessor<boolean>; t: Translator }) {
  const [tabs, setTabs] = createSignal<readonly Tab[]>([]);
  const [selected, setSelected] = createSignal<Record<string, string | undefined>>({});
  const [opening, setOpening] = createSignal<string>();
  const [error, setError] = createSignal<string>();
  const spaceId = () => props.space()?.space_id;
  const active = createMemo(() => selected()[spaceId() ?? ""]);
  const availableTabs = createMemo(() => tabs().filter(tab => tab.spaceId === spaceId()));
  const names = new Map<string, number>();
  let disposed = false;

  onCleanup(() => {
    disposed = true;
    for (const tab of tabs()) tab.terminal.dispose();
  });

  const label = (tab: Tab) => props.t("session.terminal.tab", [tab.number]);
  const canOpen = () => props.connected() && !!props.space()?.trusted && !opening();
  const select = (space: string, tab?: Tab) => setSelected(current => ({ ...current, [space]: tab?.id }));

  async function open() {
    const id = spaceId();
    if (!id || !canOpen()) return;
    setOpening(id);
    setError(undefined);
    try {
      const size = { cols: 80, rows: 24 };
      const { terminal_id } = await props.client.createTerminal(id, { kind: "shell", ...size });
      if (disposed) return;
      const socket = await props.client.terminalSocket(id, terminal_id);
      if (disposed) { socket.close(); return; }
      const number = (names.get(id) ?? 0) + 1;
      names.set(id, number);
      const tab = { id: terminal_id, spaceId: id, number,
        terminal: terminalSocketChannel(socket, props.connected, size) };
      setTabs(current => [...current, tab]);
      select(id, tab);
    } catch {
      if (!disposed) setError(id);
    } finally {
      if (!disposed) setOpening(undefined);
    }
  }

  function close(tab: Tab) {
    const visible = availableTabs();
    const index = visible.indexOf(tab);
    tab.terminal.dispose();
    setTabs(current => current.filter(item => item !== tab));
    if (active() === tab.id) select(tab.spaceId, visible[index + 1] ?? visible[index - 1]);
  }

  function tabKey(event: KeyboardEvent, tab: Tab) {
    const visible = availableTabs();
    const index = visible.indexOf(tab);
    const next = event.key === "ArrowLeft" ? visible.at(index - 1)
      : event.key === "ArrowRight" ? visible[(index + 1) % visible.length]
        : event.key === "Home" ? visible[0] : event.key === "End" ? visible.at(-1) : undefined;
    if (event.key === "Delete") { event.preventDefault(); close(tab); }
    else if (next) {
      event.preventDefault();
      select(next.spaceId, next);
      queueMicrotask(() => document.getElementById(`terminal-tab-${next.id}`)?.focus());
    }
  }

  return <section class="live-terminals" aria-label={props.t("ide.terminal")}>
    <div class="live-panel-controls live-terminal-controls">
      <Show when={availableTabs().length}>
        <div role="tablist" aria-label={props.t("ide.terminal")} class="live-terminal-tabs">
          <For each={availableTabs()}>{tab => <Button id={`terminal-tab-${tab.id}`} role="tab" size="sm" variant="ghost"
            aria-selected={active() === tab.id} aria-controls={`terminal-panel-${tab.id}`} tabindex={active() === tab.id ? 0 : -1}
            onClick={() => select(tab.spaceId, tab)} onKeyDown={event => tabKey(event, tab)}>{label(tab)}</Button>}</For>
        </div>
      </Show>
      <Button size="sm" icon="plus" variant="ghost" disabled={!canOpen()} onClick={() => void open()}>
        {props.t("session.terminal.new")}
      </Button>
      <Show when={availableTabs().find(tab => tab.id === active())}>{tab =>
        <Button size="icon" variant="ghost" icon="close" aria-label={props.t("session.terminal.close", [label(tab())])}
          onClick={() => close(tab())} />
      }</Show>
    </div>
    <Show when={props.connected() && props.space() && !props.space()?.trusted}>
      <p class="wb-empty">{props.t("session.terminal.untrusted")}</p>
    </Show>
    <Show when={spaceId() && opening() === spaceId()}><p role="status">{props.t("session.terminal.loading")}</p></Show>
    <Show when={props.connected() && spaceId() && error() === spaceId()}>
      <p role="status">{props.t("session.terminal.unavailable")}</p>
    </Show>
    <For each={tabs()}>{tab => {
      const visible = () => tab.spaceId === spaceId() && tab.id === active();
      const state = tab.terminal.state;
      const exit = () => { const result = state(); return result.kind === "exited" ? result : undefined; };
      return <div class="live-terminal-card" id={`terminal-panel-${tab.id}`} role="tabpanel"
        aria-labelledby={`terminal-tab-${tab.id}`} hidden={!visible()}>
        <Show when={state().kind === "opening"}><p role="status">{props.t("session.terminal.loading")}</p></Show>
        <Show when={state().kind === "closed" && props.connected()}><p role="status">{props.t("session.terminal.closed")}</p></Show>
        <Show when={exit()}>{status => <p role="status">{props.t("session.terminal.exited", [status().code])}</p>}</Show>
        <TerminalPane channel={tab.terminal.channel} active={visible()} t={props.t} label={label(tab)} />
      </div>;
    }}</For>
  </section>;
}
