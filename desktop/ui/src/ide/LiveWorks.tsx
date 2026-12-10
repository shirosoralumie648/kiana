/** Loads and controls Work focus for the current daemon space. */

import { createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import type { Accessor } from "solid-js";
import { DaemonError } from "../api/kianaClient.ts";
import type { KianaDaemonClient, LiveWorkHeader, LiveWorkList } from "../api/kianaClient.ts";
import type { AcceptanceKey, WorkCommand } from "../api/schema.ts";
import { Button, Dialog } from "../kit/index.ts";
import type { Translator } from "../i18n/index.ts";

const empty: LiveWorkList = { works: [], active_work_id: null };

/** Creates a reactive Work list and actions for creating and focusing Work. */
export function createLiveWorks(client: KianaDaemonClient, spaceId: Accessor<string | undefined>, ready: Accessor<boolean>) {
  const [lists, setLists] = createSignal<ReadonlyMap<string, LiveWorkList>>(new Map());
  const [pending, setPending] = createSignal<string>();
  const [loading, setLoading] = createSignal<string>();
  const [error, setError] = createSignal<{ space: string; key: string; args?: string[] }>();
  const list = createMemo(() => lists().get(spaceId() ?? "") ?? empty);
  const active = createMemo(() => list().works.find(item => item.workId === list().active_work_id));
  let readVersion = 0;
  let resetVersion = 0;
  let disposed = false;
  onCleanup(() => { disposed = true; });

  async function refresh() {
    const space = spaceId();
    if (!space || !ready() || pending() === space) return;
    const version = ++readVersion;
    setLoading(space);
    setError(undefined);
    try {
      const next = await client.listWork(space);
      if (!disposed && version === readVersion && space === spaceId()) {
        setLists(current => new Map(current).set(space, next));
      }
    } catch {
      if (!disposed && version === readVersion && space === spaceId()) setError({ space, key: "ide.works.list_failed" });
    } finally {
      if (!disposed && version === readVersion && space === spaceId()) setLoading(undefined);
    }
  }

  createEffect(() => {
    if (spaceId() && ready()) untrack(() => void refresh());
  });

  async function mutate(key: string, run: (space: string, previous: LiveWorkList) => Promise<LiveWorkList>) {
    const space = spaceId();
    if (!space || !ready() || pending()) return false;
    const version = resetVersion;
    ++readVersion;
    setLoading(undefined);
    setPending(space);
    setError(undefined);
    let success = false;
    try {
      const next = await run(space, list());
      if (version !== resetVersion) return false;
      if (!disposed) setLists(current => new Map(current).set(space, next));
      success = !disposed && space === spaceId();
      return success;
    } catch (failure) {
      const args = key === "ide.works.command_failed" ? [failure instanceof DaemonError ? failure.code : "—"] : undefined;
      if (!disposed && version === resetVersion) setError({ space, key, args });
      return false;
    } finally {
      if (!disposed) {
        setPending(undefined);
        if (success || version !== resetVersion) void refresh();
      }
    }
  }

  function select(work?: LiveWorkHeader) {
    return mutate("ide.works.focus_failed", async (space, previous) => {
      const response = work ? await client.focusWork(space, work.workId) : await client.unfocusWork(space);
      return { ...previous, active_work_id: response.active_work_id };
    });
  }

  function create(objective: string, acceptanceCriteria: readonly string[]) {
    return mutate("ide.works.create_failed", async (space, previous) => {
      const result = await client.createWork(space, objective, acceptanceCriteria);
      return {
        active_work_id: result.active_work_id,
        works: [...previous.works.filter(item => item.workId !== result.work.workId), result.work],
      };
    });
  }

  function command(work: LiveWorkHeader, command: WorkCommand, options: {
    acceptanceKey?: AcceptanceKey;
    repairGeneration?: number;
    payload?: object;
  } = {}) {
    return mutate("ide.works.command_failed", async space => {
      await client.workCommand(space, {
        work_uid: work.workUid, command, expected_revision: work.revision,
        expected_owner_epoch: work.ownerEpoch, expected_repair_generation: options.repairGeneration,
        acceptance_key: options.acceptanceKey, payload: options.payload ?? {}, idempotency_key: crypto.randomUUID(),
      });
      return client.listWork(space);
    });
  }

  return {
    list, active, refresh, select, create, command,
    pending: () => Boolean(pending()),
    loading: () => loading() !== undefined && loading() === spaceId(),
    error: () => error()?.space === spaceId() ? error() : undefined,
    reset() {
      ++readVersion;
      ++resetVersion;
      setLists(new Map());
      setLoading(undefined);
      setError(undefined);
    },
  };
}

/** Renders live Work navigation and creation controls. */
export function LiveWorks(props: {
  work: ReturnType<typeof createLiveWorks>;
  connected: boolean;
  t: Translator;
  onSelect: (work?: LiveWorkHeader) => Promise<void>;
  onCommand: (work: LiveWorkHeader, command: WorkCommand) => Promise<unknown>;
}) {
  const [open, setOpen] = createSignal(false);
  const [objective, setObjective] = createSignal("");
  const [criteria, setCriteria] = createSignal("");
  const t = props.t;
  const disabled = () => !props.connected || props.work.pending();
  const lifecycle = () => props.work.active()?.state;
  let selector: HTMLSelectElement | undefined;
  createEffect(() => {
    const list = props.work.list();
    const selected = list.works.find(work => work.workId === list.active_work_id)?.workUid ?? "";
    if (selector) selector.value = selected;
  });

  async function submit() {
    const goal = objective().trim();
    if (disabled() || !goal) return;
    const ok = await props.work.create(goal, criteria().split("\n").map(item => item.trim()).filter(Boolean));
    if (ok) {
      setOpen(false);
      setObjective("");
      setCriteria("");
    }
  }

  return <div class="live-work-list">
    <div class="live-maintenance-actions">
      <Button type="button" variant="secondary" size="sm" onClick={() => setOpen(true)} disabled={disabled()}>
        {t("ide.works.create")}
      </Button>
      <Button type="button" variant="ghost" size="sm" onClick={() => void props.work.refresh()} disabled={disabled() || props.work.loading()}>
        {t("ide.works.refresh")}
      </Button>
    </div>
    <Show when={!open() && props.work.error()}>{error => <p role="alert">{t(error().key, error().args)}</p>}</Show>
    <Show when={props.work.list().works.length}
      fallback={<p class="wb-empty">{t(props.work.loading() ? "ide.works.loading" : "ide.live.no_works")}</p>}>
      <label>{t("ide.live.focus_work")}<select ref={selector} disabled={disabled()} onChange={event => {
        const selection = event.currentTarget.value;
        event.currentTarget.value = props.work.active()?.workUid ?? "";
        const selected = props.work.list().works.find(item => item.workUid === selection);
        void props.onSelect(selected);
      }}>
        <option value="">{t("ide.live.work_none")}</option>
        <For each={props.work.list().works}>{work => <option value={work.workUid}>{work.objective}</option>}</For>
      </select></label>
    </Show>
    <Show when={props.work.active()}>{work => <div class="live-maintenance-actions">
      <Show when={["open", "rejected"].includes(lifecycle() ?? "")}>
        <Button type="button" size="sm" variant="secondary" disabled={disabled()}
          onClick={() => void props.onCommand(work(), "acceptance.submit")}>{t("ide.works.submit")}</Button>
      </Show>
      <Show when={["open", "running", "awaiting_approval", "submitted", "rejected"].includes(lifecycle() ?? "")}>
        <Button type="button" size="sm" variant="secondary" disabled={disabled()}
          onClick={() => void props.onCommand(work(), work().control?.paused ? "run.resume" : "run.pause")}>
          {t(work().control?.paused ? "ide.works.resume" : "ide.works.pause")}
        </Button>
      </Show>
    </div>}</Show>
    <Dialog open={open()} onOpenChange={next => { if (!props.work.pending()) setOpen(next); }}
      title={t("ide.works.create")} closeLabel={t("app.dismiss")} class="live-extension-dialog">
      <form onSubmit={event => { event.preventDefault(); void submit(); }}>
        <label>{t("ide.works.objective")}<input type="text" required value={objective()} disabled={disabled()}
          onInput={event => setObjective(event.currentTarget.value)} /></label>
        <label>{t("ide.works.criteria")}<textarea value={criteria()} disabled={disabled()}
          onInput={event => setCriteria(event.currentTarget.value)} /></label>
        <Show when={props.work.error()}>{error => <p role="alert">{t(error().key, error().args)}</p>}</Show>
        <Button type="submit" variant="primary" disabled={disabled() || !objective().trim()}>{t("ide.works.create")}</Button>
      </form>
    </Dialog>
  </div>;
}
