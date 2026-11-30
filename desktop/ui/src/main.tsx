import { createRoot } from "react-dom/client";
import { App } from "./App.tsx";
import type { DesktopBridge } from "./api/client.ts";
import { createWorkbenchStore } from "./state/store.ts";
import "./styles.css";

type Frame = Parameters<ReturnType<typeof createWorkbenchStore>["applyFrame"]>[0];
type NativeInvoke = (method: string, args: Readonly<Record<string, unknown>>) => Promise<unknown>;
type NativeRuntime = {
  invoke: NativeInvoke;
  transformCallback(handler: (event: { payload: Frame }) => void): number;
  unregisterCallback(id: number): void;
};

const runtime = (window as Window & { __TAURI_INTERNALS__?: NativeRuntime }).__TAURI_INTERNALS__;
const store = createWorkbenchStore();
const bridge: DesktopBridge | undefined = runtime && {
  invoke: (method, params) => runtime.invoke(method, params),
};
const container = document.getElementById("root");
if (!container) throw new Error("Desktop root element is missing");
createRoot(container).render(<App store={store} bridge={bridge} />);

if (runtime) {
  const callback = runtime.transformCallback(({ payload }) => store.applyFrame(payload));
  void runtime.invoke("plugin:event|listen", { event: "host://event", target: { kind: "Any" }, handler: callback })
    .then(eventId => {
      window.addEventListener("pagehide", () => {
        void runtime.invoke("plugin:event|unlisten", { event: "host://event", eventId })
          .catch(() => {}).finally(() => runtime.unregisterCallback(callback));
      }, { once: true });
      void runtime.invoke("host_status", {}).catch(() => {});
    }, () => {
      runtime.unregisterCallback(callback);
      store.setDisconnected("event_subscription_unavailable");
    });
}
