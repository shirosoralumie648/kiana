/** Selects and verifies signed update packages through the native application. */

import type { MessageKey } from "../i18n/index.ts";
import { invokeNative } from "./native.ts";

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

/** Opens the native package picker and validates the result. */
export async function verifyUpdatePackage(): Promise<VerifiedUpdate | undefined> {
  const value = await invokeNative("verify_update_package")
    .catch(error => { throw safeUpdateVerificationError(error); });
  return value === null ? undefined : readVerifiedUpdate(value);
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
