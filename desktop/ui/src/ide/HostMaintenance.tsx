/** Provides desktop host diagnostics, update verification, and maintenance actions. */

import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { getHostLogs, getHostStatus, getSyncStatus, restartHost } from "../api/native.ts";
import type { HostStatus } from "../api/native.ts";
import type { SyncStatus } from "../api/syncStatus.ts";
import { readUpdatePackage, verifyUpdatePackage } from "../api/updateVerification.ts";
import type { VerifiedUpdate } from "../api/updateVerification.ts";
import { Button, Dialog } from "../kit/index.ts";
import type { Translator } from "../i18n/index.ts";

function SyncSummary(props: { status: SyncStatus; t: Translator }) {
  const local = () => props.status.local;
  const config = () => local()?.configSync;
  const account = () => config()?.account;
  return <section aria-label={props.t("sync_status.title")}>
    <h3>{props.t("sync_status.title")}</h3>
    <p>{props.t(`sync_status.health.${props.status.health}`)}</p>
    <dl class="live-maintenance-grid">
      <dt>{props.t("sync_status.local")}</dt>
      <dd>{config()?.device.topLevelFields ?? props.t("sync_status.unavailable")}</dd>
      <dt>{props.t("sync_status.account")}</dt>
      <dd>{account() ? props.t("sync_status.account_summary", [account()!.revision, account()!.topLevelFields])
        : local() && props.status.recentError !== "invalid_account_settings" ? props.t("sync_status.account_empty")
        : props.t("sync_status.unavailable")}</dd>
      <dt>{props.t("sync_status.remote")}</dt><dd>{props.t("sync_status.unavailable")}</dd>
      <dt>{props.t("sync_status.offline_queue")}</dt><dd>{props.t(`sync_status.${props.status.offlineQueue.state}`)}</dd>
      <Show when={local()}>{item => <>
        <dt>{props.t("sync_status.scope")}</dt><dd>{props.t(`sync_status.scope.${item().configSync.sharingScope}`)}</dd>
        <dt>{props.t("sync_status.pairing")}</dt><dd>{props.t(`sync_status.pairing.${item().pairingApproval}`)}</dd>
      </>}</Show>
      <Show when={config()?.lastMerge}>{merge => <>
        <dt>{props.t("sync_status.merge")}</dt><dd>{props.t(`sync_status.merge.${merge().state}`)}</dd>
      </>}</Show>
      <Show when={props.status.recentError}>{error => <>
        <dt>{props.t("sync_status.recent_error")}</dt><dd>{props.t(`sync_status.error.${error()}`)}</dd>
      </>}</Show>
    </dl>
    <Show when={local()?.temporarySessions.length}>
      <h4>{props.t("sync_status.temporary_sessions")}</h4>
      <ul><For each={local()?.temporarySessions}>{session => <li>
        {props.t(`sync_status.session.${session.state}`, [session.remainingMs])} · {props.t(`sync_status.kick_out.${session.kickOut}`)}
      </li>}</For></ul>
    </Show>
    <Show when={local()?.ephemeral}><p>{props.t("sync_status.ephemeral")}</p></Show>
  </section>;
}

/** Renders the workbench maintenance panel and its host commands. */
export function HostMaintenance(props: {
  t: Translator;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onRestart: (restart: typeof restartHost) => Promise<HostStatus>;
}) {
  const [host, setHost] = createSignal<HostStatus>();
  const [logs, setLogs] = createSignal<Awaited<ReturnType<typeof getHostLogs>>>();
  const [sync, setSync] = createSignal<SyncStatus>();
  const [loading, setLoading] = createSignal(false);
  const [restarting, setRestarting] = createSignal(false);
  const [restartFailed, setRestartFailed] = createSignal(false);
  const [file, setFile] = createSignal<File>();
  const [verifying, setVerifying] = createSignal(false);
  const [verified, setVerified] = createSignal<VerifiedUpdate>();
  const [updateError, setUpdateError] = createSignal<string>();
  let statusRequest = 0;
  let alive = true;
  onCleanup(() => { alive = false; });

  async function refresh() {
    const request = ++statusRequest;
    setLoading(true);
    const [status, tail, syncStatus] = await Promise.allSettled([getHostStatus(), getHostLogs(), getSyncStatus()]);
    if (!alive || request !== statusRequest) return;
    setHost(status.status === "fulfilled" ? status.value : undefined);
    setLogs(tail.status === "fulfilled" ? tail.value : undefined);
    setSync(syncStatus.status === "fulfilled" ? syncStatus.value : undefined);
    setLoading(false);
  }

  createEffect(() => {
    if (props.open) void refresh();
  });

  async function restart() {
    if (restarting()) return;
    setRestarting(true);
    setRestartFailed(false);
    try {
      setHost(await props.onRestart(restartHost));
    } catch {
      setRestartFailed(true);
    } finally {
      if (alive) {
        setRestarting(false);
        void refresh();
      }
    }
  }

  async function verify() {
    const selected = file();
    if (!selected || verifying()) return;
    setVerifying(true);
    setVerified(undefined);
    setUpdateError(undefined);
    try {
      const candidate = await readUpdatePackage(selected).catch(() => {
        throw { message_key: "update_verification.invalid_artifact" };
      });
      const result = await verifyUpdatePackage(candidate);
      if (alive) setVerified(result);
    } catch (error) {
      if (alive) setUpdateError((error as { message_key: string }).message_key);
    } finally {
      if (alive) setVerifying(false);
    }
  }

  const t = props.t;
  return <Dialog open={props.open} onOpenChange={props.onOpenChange} title={t("ide.maintenance.title")}
    closeLabel={t("app.dismiss")} class="live-maintenance-dialog">
    <div class="live-maintenance">
      <section aria-label={t("console.connection.title")}>
        <h3>{t("console.connection.title")}</h3>
        <p role="status">{restarting() ? t("console.connection.host.restarting")
          : host() ? t(`console.connection.host.${host()!.state}`)
          : t(loading() ? "ide.maintenance.loading" : "ide.maintenance.status_unavailable")}</p>
        <Show when={host()?.attempt}>{count => <p>{t("console.connection.attempt", [count()])}</p>}</Show>
        <Show when={host()?.failure}>{failure => <p>{failure()}</p>}</Show>
        <Show when={restartFailed()}><p role="alert">{t("console.connection.restart_failed")}</p></Show>
        <div class="live-maintenance-actions">
          <Button type="button" variant="secondary" disabled={loading() || restarting()} onClick={() => void refresh()}>
            {t("ide.maintenance.refresh")}
          </Button>
          <Button type="button" variant="secondary" disabled={restarting()} onClick={() => void restart()}>
            {t("console.connection.restart")}
          </Button>
        </div>
      </section>
      <section aria-label={t("ide.maintenance.logs")}>
        <h3>{t("ide.maintenance.logs")}</h3>
        <Show when={logs()} fallback={<p>{t(loading() ? "ide.maintenance.loading" : "ide.maintenance.logs_unavailable")}</p>}>
          {tail => <>
            <Show when={tail().truncated}><p>{t("ide.maintenance.logs_truncated")}</p></Show>
            <Show when={tail().lines.length} fallback={<p>{t("ide.maintenance.logs_empty")}</p>}>
              <pre>{tail().lines.join("\n")}</pre>
            </Show>
          </>}
        </Show>
      </section>
      <Show when={sync()} fallback={<section><h3>{t("sync_status.title")}</h3><p>{
        t(loading() ? "ide.maintenance.loading" : "sync_status.health.unavailable")}</p></section>}>
        {value => <SyncSummary status={value()} t={t} />}
      </Show>
      <section aria-label={t("ide.maintenance.update_title")}>
        <h3>{t("ide.maintenance.update_title")}</h3>
        <form onSubmit={event => { event.preventDefault(); void verify(); }}>
          <label>{t("ide.maintenance.package")}<input type="file" accept=".json,application/json" disabled={verifying()}
            onChange={event => { setFile(event.currentTarget.files?.[0]); setVerified(undefined); setUpdateError(undefined); }} /></label>
          <Button type="submit" variant="primary" disabled={!file() || verifying()}>
            {t(verifying() ? "ide.maintenance.verifying" : "ide.maintenance.verify")}
          </Button>
        </form>
        <Show when={updateError()}>{key => <p role="alert">{t(key())}</p>}</Show>
        <Show when={verified()}>{update => <p role="status">{t("ide.maintenance.verified", [
          update().version, update().component, update().target_triple, update().key_id,
        ])}</p>}</Show>
      </section>
    </div>
  </Dialog>;
}
