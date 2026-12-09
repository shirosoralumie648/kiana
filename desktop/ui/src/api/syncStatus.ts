/** Validates the limited synchronization status exposed by the native desktop host. */

type WireInteger = number | string;

const healthStates = ["offline", "local_only", "unavailable", "degraded"] as const;
const errorCodes = ["invalid_account_settings", "invalid_device_settings", "invalid_device_policy", "local_settings_unavailable"] as const;
const sharingScopes = ["private_device", "account_sync", "team_shared", "ephemeral_only"] as const;
const pairingStates = ["idle", "pending", "authorizing", "approved", "denied", "expired"] as const;
const sessionStates = ["active", "expired", "revoked"] as const;
const kickOutStates = ["unavailable", "available", "in_progress", "failed", "revoked"] as const;

interface AccountConfigStatus {
  readonly revision: WireInteger;
  readonly updatedAtMs: WireInteger;
  readonly topLevelFields: number;
}

type ConfigMergeStatus = {
  readonly state: "applied";
  readonly revision: WireInteger;
  readonly rollbackAvailable: boolean;
} | {
  readonly state: "unchanged";
} | {
  readonly state: "conflict";
  readonly currentRevision: WireInteger;
  readonly expectedRevision: WireInteger;
  readonly incomingRevision: WireInteger;
  readonly changedFieldCount: number;
  readonly rollbackAvailable: boolean;
};

/** Allowlisted mesh health and sync counters for display. */
export interface MeshStatusSnapshot {
  readonly configSync: {
    readonly sharingScope: typeof sharingScopes[number];
    readonly offline: boolean;
    readonly canPullAccount: boolean;
    readonly canPublishAccount: boolean;
    readonly account: AccountConfigStatus | null;
    readonly device: { readonly topLevelFields: number };
    readonly lastMerge: ConfigMergeStatus | null;
  };
  readonly pairingApproval: typeof pairingStates[number];
  readonly temporarySessions: readonly {
    readonly sessionId: string;
    readonly state: typeof sessionStates[number];
    readonly remainingMs: WireInteger;
    readonly kickOut: typeof kickOutStates[number];
  }[];
  readonly ephemeral: boolean;
}

/** Host synchronization state with a safe unavailable fallback. */
export interface SyncStatus {
  readonly health: typeof healthStates[number];
  readonly local: MeshStatusSnapshot | null;
  readonly remote: null;
  readonly offlineQueue: { readonly state: "unavailable"; readonly pending: null };
  readonly recentError: typeof errorCodes[number] | null;
}

function object(value: unknown): value is Readonly<Record<string, unknown>> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function known<T extends string>(values: readonly T[], value: unknown): value is T {
  return values.some(candidate => candidate === value);
}

function count(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function wireInteger(value: unknown): value is WireInteger {
  return count(value) || typeof value === "string" && /^\d{1,20}$/.test(value);
}

function accountStatus(value: unknown): AccountConfigStatus | null {
  if (!object(value) || !wireInteger(value.revision) || !wireInteger(value.updatedAtMs)
    || !count(value.topLevelFields)) return null;
  return { revision: value.revision, updatedAtMs: value.updatedAtMs, topLevelFields: value.topLevelFields };
}

function mergeStatus(value: unknown): ConfigMergeStatus | null {
  if (!object(value)) return null;
  if (value.state === "unchanged") return { state: value.state };
  if (typeof value.rollbackAvailable !== "boolean") return null;
  if (value.state === "applied" && wireInteger(value.revision)) {
    return { state: value.state, revision: value.revision, rollbackAvailable: value.rollbackAvailable };
  }
  if (value.state === "conflict" && wireInteger(value.currentRevision) && wireInteger(value.expectedRevision)
    && wireInteger(value.incomingRevision) && count(value.changedFieldCount)) {
    return {
      state: value.state, currentRevision: value.currentRevision, expectedRevision: value.expectedRevision,
      incomingRevision: value.incomingRevision, changedFieldCount: value.changedFieldCount,
      rollbackAvailable: value.rollbackAvailable,
    };
  }
  return null;
}

function temporarySession(value: unknown): MeshStatusSnapshot["temporarySessions"][number] | null {
  if (!object(value) || typeof value.sessionId !== "string"
    || !/^[a-f\d]{8}(?:-[a-f\d]{4}){3}-[a-f\d]{12}$/.test(value.sessionId)
    || !known(sessionStates, value.state) || !wireInteger(value.remainingMs) || !known(kickOutStates, value.kickOut)) return null;
  return { sessionId: value.sessionId, state: value.state, remainingMs: value.remainingMs, kickOut: value.kickOut };
}

function meshStatus(value: unknown): MeshStatusSnapshot | null {
  if (!object(value) || !object(value.configSync) || !known(pairingStates, value.pairingApproval)
    || !Array.isArray(value.temporarySessions) || typeof value.ephemeral !== "boolean") return null;
  const config = value.configSync;
  if (!known(sharingScopes, config.sharingScope) || typeof config.offline !== "boolean"
    || typeof config.canPullAccount !== "boolean" || typeof config.canPublishAccount !== "boolean"
    || !object(config.device) || !count(config.device.topLevelFields)) return null;
  return {
    configSync: {
      sharingScope: config.sharingScope, offline: config.offline,
      canPullAccount: config.canPullAccount, canPublishAccount: config.canPublishAccount,
      account: accountStatus(config.account), device: { topLevelFields: config.device.topLevelFields },
      lastMerge: mergeStatus(config.lastMerge),
    },
    pairingApproval: value.pairingApproval,
    temporarySessions: value.temporarySessions.map(temporarySession).filter(session => session !== null),
    ephemeral: value.ephemeral,
  };
}

/** Projects a host response into the allowlisted synchronization status fields. */
export function readSyncStatus(value: unknown): SyncStatus {
  const local = object(value) ? meshStatus(value.local) : null;
  const health = object(value) && known(healthStates, value.health) ? value.health : "unavailable";
  return {
    health: local || health === "degraded" ? health : "unavailable", local, remote: null,
    offlineQueue: { state: "unavailable", pending: null },
    recentError: object(value) && known(errorCodes, value.recentError) ? value.recentError : null,
  };
}

