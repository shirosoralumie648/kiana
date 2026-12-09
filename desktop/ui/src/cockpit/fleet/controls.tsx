import { createSignal, For, Show } from "solid-js";
import type { JSX } from "solid-js";
import { DaemonError } from "../../api/kianaWire.ts";
import type { Locale } from "../../i18n/index.ts";
import { Button } from "../../kit/index.ts";
import { translator } from "../shared.tsx";

export function usdFormat(locale?: Locale) {
  return new Intl.NumberFormat(locale, { style: "currency", currency: "USD", maximumFractionDigits: 5 });
}

export function ActionFailure(props: { error: unknown; locale?: Locale }) {
  const t = () => translator(props.locale);
  const daemon = () => props.error instanceof DaemonError ? props.error : undefined;
  const detail = () => daemon()?.details.message;
  return <Show when={props.error}><p role="alert" class="cockpit-state" data-state="error">
    {t()(daemon()?.status === 403 ? "cockpit.fleet.denied" : "cockpit.fleet.failed")}
    <Show when={typeof detail() === "string" && detail()}>{value => <span>{String(value())}</span>}</Show>
  </p></Show>;
}

export function IdPicker(props: {
  ids: readonly string[];
  selected?: string;
  label: string;
  onSelect: (id: string) => void;
  allowNew?: boolean;
  locale?: Locale;
}) {
  const [draft, setDraft] = createSignal("");
  const t = () => translator(props.locale);
  const load: JSX.EventHandler<HTMLFormElement, SubmitEvent> = event => {
    event.preventDefault();
    const id = draft().trim();
    if (!id) return;
    props.onSelect(id);
    setDraft("");
  };
  return <div class="fleet-fields">
    <Show when={props.ids.length}>
      <label>{props.label}<select value={props.selected ?? ""} onChange={event => props.onSelect(event.currentTarget.value)}>
        <option value="" disabled>{t()("cockpit.fleet.choose")}</option>
        <For each={props.ids}>{id => <option value={id} selected={id === props.selected}>{id}</option>}</For>
      </select></label>
    </Show>
    <Show when={props.allowNew || !props.ids.length}>
      <form class="cockpit-card-line" onSubmit={load}>
        <label>{t()("cockpit.fleet.lookup")}<input required maxlength={128} value={draft()} onInput={event => setDraft(event.currentTarget.value)} /></label>
        <Button type="submit" size="sm" variant="secondary">{t()("cockpit.fleet.open")}</Button>
      </form>
    </Show>
  </div>;
}
