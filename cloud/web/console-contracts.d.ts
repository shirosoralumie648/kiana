// Generated from cloud/src/service/console_wire.rs. Run npm run console:types.
export interface AccountStatus {
  accountId: string;
  deviceId: string|null;
  expiresAt: number;
}
export interface RequestRow {
  id: string;
  model: string;
  api: string;
  deviceId: string|null;
  apiKeyId: string|null;
  source: string;
  startedAt: number;
  status: number|null;
  finish: string;
  errorClass: string|null;
  elapsedMs: number|null;
  firstOutputMs: number|null;
  streamed: number|null;
  admitted: number;
  inputTokens: number|null;
  outputTokens: number|null;
  cacheReadTokens: number|null;
  cacheWriteTokens: number|null;
  cacheWrite5mTokens: number|null;
  cacheWrite1hTokens: number|null;
  reasoningTokens: number|null;
  costMicros: number|null;
  costEstimated: number;
  searchRequested: number;
  searchUses: number|null;
  searchCostMicros: number|null;
  priceVersion: string|null;
}
export interface DeviceHistoryRow {
  id: string;
  name: string;
  os: string;
  ceiling: {projects:string[],capabilities:string[],allowWrite:boolean,allowNetwork:boolean};
  online: boolean;
  status: "active"|"expired"|"revoked";
  enrolledAt: number;
  expiresAt: number;
  lastSeenAt: number|null;
  revokedAt: number|null;
  expiresSoon: boolean;
  ready: boolean;
  readyReason: string|null;
  canAccept: boolean;
}
