import { ErrorBoundary } from "solid-js";
import type { JSX } from "solid-js";
import { createTranslator, resolveLocale } from "./i18n/index.ts";

export function WorkbenchErrorBoundary(props: { children: JSX.Element }) {
  const t = () => createTranslator(resolveLocale(document.documentElement.lang, undefined, navigator.language)).t;
  return <ErrorBoundary fallback={<main role="alert">
    <p>{t()("app.error.render")}</p>
    <button type="button" onClick={() => window.location.reload()}>{t()("app.error.reload")}</button>
  </main>}>{props.children}</ErrorBoundary>;
}
