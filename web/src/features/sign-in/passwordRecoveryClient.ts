type RecoveryOperation = "request" | "validate" | "confirm";

type RecoveryPayload = {
  request: { email: string };
  validate: { token: string };
  confirm: { token: string; new_password: string };
};

export type RecoveryResult = "ok" | "invalid-link" | "invalid-input" | "throttled" | "unavailable";

export const invalidNewPasswordCodes: ReadonlySet<string> = new Set([
  "empty_password", "password_too_short", "password_too_long", "password_invalid_length",
  "password_needs_letter", "password_needs_digit", "password_too_common",
]);
const invalidEmailCodes = new Set(["empty_email", "invalid_email_format", "email_too_long"]);
const invalidTokenCodes = new Set(["invalid_token", "token_expired", "token_already_used"]);
const malformedTokenCodes = new Set(["empty_reset_token", "invalid_reset_token_length"]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function errorCode(body: unknown, status: number): string | undefined {
  if (!isRecord(body) || !isRecord(body.error)) return undefined;
  const { error_code, message, status: reportedStatus } = body.error;
  return typeof error_code === "string" && typeof message === "string" && reportedStatus === status
    ? error_code : undefined;
}

function recoveryRefusal(operation: RecoveryOperation, status: number, body: unknown): RecoveryResult {
  const code = errorCode(body, status);
  if (!code) return "unavailable";
  if (operation === "request" && status === 422 && invalidEmailCodes.has(code)) return "invalid-input";
  if (operation !== "request" && ((status === 400 && invalidTokenCodes.has(code))
    || (status === 422 && malformedTokenCodes.has(code)))) return "invalid-link";
  if (operation === "confirm" && ((status === 400 && code === "validation_failed")
    || (status === 422 && invalidNewPasswordCodes.has(code)))) return "invalid-input";
  return "unavailable";
}

export async function recoverPassword<Operation extends RecoveryOperation>(
  operation: Operation,
  payload: RecoveryPayload[Operation],
  signal: AbortSignal,
): Promise<RecoveryResult> {
  try {
    const response = await fetch(`/iam/api/auth/password/reset-${operation}`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
      cache: "no-store",
      credentials: "omit",
      redirect: "error",
      referrerPolicy: "no-referrer",
      signal: AbortSignal.any([signal, AbortSignal.timeout(8_000)]),
    });
    if (response.status === 429) return "throttled";
    const body: unknown = await response.json();
    if (response.status === 200 && isRecord(body)) {
      if (operation === "validate" ? body.valid === true : typeof body.message === "string")
        return "ok";
    }
    return recoveryRefusal(operation, response.status, body);
  } catch {
    signal.throwIfAborted();
  }
  return "unavailable";
}
