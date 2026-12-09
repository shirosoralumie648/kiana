import { Show, createContext, createSignal, useContext } from "solid-js";
import type { JSX } from "solid-js";
import { createTranslator } from "../i18n/index.ts";
import type { Locale } from "../i18n/index.ts";
import { Button, Icon } from "../kit/index.ts";
import type { CockpitAvailability, FileReference } from "./model.ts";

export interface CockpitProps {
  availability?: CockpitAvailability;
  locale?: Locale;
}

export const translator = (locale?: Locale) => createTranslator(locale ?? "en").t;
export const CockpitConnectionNoticeContext = createContext(false);

export function Panel(props: CockpitProps & {
  id: string;
  title: string;
  icon?: "plan" | "list" | "branch" | "warning" | "circle-check" | "search";
  class?: string;
  hasData: boolean;
  actions?: JSX.Element;
  children: JSX.Element;
}) {
  const t = () => translator(props.locale);
  const hasStripNotice = useContext(CockpitConnectionNoticeContext);
  return <section class={`cockpit-panel ${props.class ?? ""}`} data-cockpit={props.id} data-availability={props.availability ?? "ready"}>
    <header class="cockpit-panel-heading">
      <h2><Show when={props.icon}>{(icon) => <Icon name={icon()} size={15} />}</Show>{props.title}</h2>
      {props.actions}
    </header>
    <Availability availability={hasStripNotice && props.availability === "offline" ? "ready" : props.availability}
      locale={props.locale} hasData={props.hasData} />
    <Show when={props.availability !== "loading" && props.hasData}>{props.children}</Show>
  </section>;
}

export function Availability(props: CockpitProps & { hasData: boolean }) {
  const t = () => translator(props.locale);
  const state = () => props.availability ?? "ready";
  return <>
    <Show when={state() !== "ready"}>
      <div class="cockpit-state" data-state={state()} role={state() === "error" ? "alert" : "status"}>
        <span class="cockpit-state-dot" aria-hidden="true" />{t()(`cockpit.availability.${state() as Exclude<CockpitAvailability, "ready">}`)}
      </div>
    </Show>
    <Show when={!props.hasData && (state() === "ready" || state() === "offline")}>
      <p class="cockpit-empty">{t()("cockpit.availability.empty")}</p>
    </Show>
  </>;
}

export function FileChip(props: { reference: FileReference; locale?: Locale; onOpen?: (reference: FileReference) => void }) {
  const t = () => translator(props.locale);
  const label = () => `${props.reference.path}:${props.reference.line}`;
  return <span class="cockpit-reference">
    <Show when={props.onOpen} fallback={<code>{label()}</code>}>
      <button class="cockpit-file-link" type="button" onClick={() => props.onOpen?.(props.reference)}><code>{label()}</code></button>
    </Show>
    <Show when={props.reference.stale}><span class="cockpit-marker" data-tone="warning">{t()("cockpit.stale")}</span></Show>
  </span>;
}

export function InlineNote(props: CockpitProps & {
  trigger: string;
  label: string;
  defaultOpen?: boolean;
  onCancel?: () => void;
  onSend?: (message: string) => void | Promise<unknown>;
}) {
  const [open, setOpen] = createSignal(props.defaultOpen ?? false);
  const [value, setValue] = createSignal("");
  const [sending, setSending] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  let trigger: HTMLButtonElement | undefined;
  const available = () => (props.availability ?? "ready") === "ready" && Boolean(props.onSend);
  const close = (cancelled = false) => {
    setOpen(false);
    if (cancelled) props.onCancel?.();
    trigger?.focus();
  };
  return <div class="cockpit-note">
    <Button ref={(element) => { trigger = element; }} size="sm" variant="ghost" disabled={!available()} aria-expanded={open()} onClick={() => setOpen(!open())}>{props.trigger}</Button>
    <Show when={open()}>
      <form onSubmit={async (event) => {
        event.preventDefault();
        const message = value().trim();
        if (!available() || !message || sending()) return;
        setSending(true);
        setFailed(false);
        try {
          await props.onSend?.(message);
          setValue("");
          close();
        } catch {
          setFailed(true);
        } finally {
          setSending(false);
        }
      }}>
        <label>{props.label}<textarea ref={(element) => queueMicrotask(() => element.focus())} value={value()} rows={2} readOnly={!available() || sending()} onInput={(event) => setValue(event.currentTarget.value)} required maxLength={2000} /></label>
        <Show when={failed()}><p class="cockpit-state" data-state="error" role="alert">{translator(props.locale)("cockpit.steer_failed")}</p></Show>
        <div class="cockpit-button-row">
          <Button type="submit" size="sm" variant="secondary" disabled={!available() || !value().trim() || sending()}>{translator(props.locale)("cockpit.submit_note")}</Button>
          <Button type="button" size="sm" variant="ghost" onClick={() => close(true)}>{translator(props.locale)("cockpit.cancel")}</Button>
        </div>
      </form>
    </Show>
  </div>;
}

export const count = (value: number, locale?: Locale) => new Intl.NumberFormat(locale ?? "en").format(value);
export const percentage = (value: number) => Number.isFinite(value) ? Math.round(Math.min(100, Math.max(0, value))) : 0;
