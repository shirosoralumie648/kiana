export interface TerminalChannel {
  readonly send: (data: string) => void;
  readonly resize: (cols: number, rows: number) => void;
  readonly onOutput: (listener: (data: string | Uint8Array) => void) => () => void;
}

export async function attachGhostty(container: HTMLElement, channel: TerminalChannel) {
  const { init, Terminal, FitAddon } = await import("ghostty-web");
  await init();
  const terminal = new Terminal({ fontFamily: getComputedStyle(container).getPropertyValue("--kiana-mono-font").trim() || "monospace", fontSize: 13 });
  let unsubscribe: (() => void) | undefined;
  let observer: ResizeObserver | undefined;
  try {
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(container);
    terminal.onData(channel.send);
    terminal.onResize(({ cols, rows }) => channel.resize(cols, rows));
    unsubscribe = channel.onOutput(data => terminal.write(data));
    const resize = () => { if (container.clientWidth && container.clientHeight) fit.fit(); };
    observer = new ResizeObserver(resize);
    observer.observe(container);
    resize();
    channel.resize(terminal.cols, terminal.rows);
    return {
      focus() { if (container.getClientRects().length) terminal.focus(); },
      dispose() { observer?.disconnect(); unsubscribe?.(); terminal.dispose(); },
    };
  } catch (error) {
    observer?.disconnect();
    unsubscribe?.();
    terminal.dispose();
    throw error;
  }
}
