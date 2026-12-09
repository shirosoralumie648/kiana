/** Reads signed update packages and invokes native verification. */

import type { MessageKey } from "../i18n/index.ts";
import { invokeNative } from "./native.ts";

/** Metadata signed as part of a desktop update. */
export interface UpdateManifest {
  readonly version: string;
  readonly source: string;
  readonly sha256: string;
  readonly signature: string;
  readonly kill_switch?: boolean;
  readonly target_triple: string;
  readonly component: string;
  readonly key_id: string;
}

/** Candidate update manifest and accompanying payload. */
export interface UpdatePackage {
  readonly manifest: UpdateManifest;
  readonly artifact_hex: string;
}

/** Validated metadata returned by the native verifier. */
export interface VerifiedUpdate {
  readonly state: "verified";
  readonly version: string;
  readonly target_triple: string;
  readonly component: string;
  readonly key_id: string;
}

const verificationMessages = {
  not_configured: "update_verification.not_configured",
  public_key: "update_verification.public_key",
  disabled: "update_verification.disabled",
  invalid_version: "update_verification.invalid_version",
  downgrade: "update_verification.downgrade",
  source: "update_verification.source",
  binding: "update_verification.binding",
  digest: "update_verification.digest",
  signature: "update_verification.signature",
  invalid_artifact: "update_verification.invalid_artifact",
  io: "update_verification.io",
} as const satisfies Readonly<Record<string, MessageKey>>;

function object(value: unknown): value is Readonly<Record<string, unknown>> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/** Maps verification failures to safe user-facing error codes. */
export function safeUpdateVerificationError(error: unknown) {
  const code = object(error) && object(error.data) ? error.data.update_error : undefined;
  const knownCode = typeof code === "string" && Object.hasOwn(verificationMessages, code)
    ? code as keyof typeof verificationMessages : undefined;
  const invalidPackage = object(error) && error.code === "E_INVALID_PARAMS";
  return {
    state: "error" as const,
    reason: knownCode ?? (invalidPackage ? "E_INVALID_PARAMS" : "update_verification_failed"),
    message_key: knownCode ? verificationMessages[knownCode]
      : invalidPackage ? "update_verification.invalid_artifact" : "update_verification.failed",
    message_args: [],
    trace_id: "",
  };
}

/** Submits an update package to the native verifier and validates its reply. */
export async function verifyUpdatePackage(candidate: UpdatePackage): Promise<VerifiedUpdate> {
  const value = await invokeNative("verify_update_package", { ...candidate })
    .catch(error => { throw safeUpdateVerificationError(error); });
  return readVerifiedUpdate(value);
}

/** Parses a selected update package file into the verification request. */
export async function readUpdatePackage(file: File): Promise<UpdatePackage> {
  // The host caps artifact hex at 256 MiB. Leave room for the JSON manifest.
  if (file.size > 256 * 1024 * 1024 + 16 * 1024) throw new Error("Invalid update package size");
  const value: unknown = JSON.parse(await file.text());
  if (!object(value) || !object(value.manifest) || typeof value.artifact_hex !== "string") {
    throw new Error("Invalid update package");
  }
  const manifest = value.manifest;
  const fields = ["version", "source", "sha256", "signature", "target_triple", "component", "key_id"] as const;
  if (fields.some(field => typeof manifest[field] !== "string")
    || (manifest.kill_switch !== undefined && typeof manifest.kill_switch !== "boolean")) {
    throw new Error("Invalid update manifest");
  }
  return value as unknown as UpdatePackage;
}

/** Validates the response from the native update verifier. */
export function readVerifiedUpdate(value: unknown): VerifiedUpdate {
  if (object(value) && value.state === "verified" && typeof value.version === "string"
    && typeof value.target_triple === "string" && typeof value.component === "string" && typeof value.key_id === "string") {
    return {
      state: value.state, version: value.version, target_triple: value.target_triple,
      component: value.component, key_id: value.key_id,
    };
  }
  throw safeUpdateVerificationError(undefined);
}
