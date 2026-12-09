import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { render } from "solid-js/web";
import { WorkbenchErrorBoundary } from "./WorkbenchErrorBoundary.tsx";
import { ThemeProvider } from "./kit/theme/index.ts";
import { LiveWorkbench } from "./ide/LiveWorkbench.tsx";
import { CockpitLab } from "./lab/CockpitLab.tsx";
import "./styles.css";
import "./kit/kit.css";

function isLabRoute(): boolean {
  return new URLSearchParams(window.location.search).get("lab") === "1";
}

function DesktopRoot() {
  const [inLab, setInLab] = createSignal(isLabRoute());
  onMount(() => {
    const sync = () => setInLab(isLabRoute());
    window.addEventListener("popstate", sync);
    onCleanup(() => window.removeEventListener("popstate", sync));
  });
  function exitLab() {
    window.history.pushState(null, "", "/");
    setInLab(false);
  }
  return (
    <Show when={!inLab()} fallback={<CockpitLab onExit={exitLab} />}>
      <LiveWorkbench />
    </Show>
  );
}

const container = document.getElementById("root");
if (!container) throw new Error("Desktop root element is missing");
render(() => (
  <WorkbenchErrorBoundary>
    <ThemeProvider persist>
      <DesktopRoot />
    </ThemeProvider>
  </WorkbenchErrorBoundary>
), container);
