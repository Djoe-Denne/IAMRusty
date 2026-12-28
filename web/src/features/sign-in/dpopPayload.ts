/**
 * Mutating DPoP body-digest binding (`sha256(body)`) and scoped `< 300 s`
 * step-up detection helpers (STORY-039.01 / ADR 0511 Pillar 2).
 */

export const STEP_UP_REQUIRED_CODE = "step_up_required";

export interface StepUpChallengeInfo {
  readonly error_code: typeof STEP_UP_REQUIRED_CODE;
  readonly action: string;
  readonly max_age_secs: number;
}

export function isMutatingMethod(method: string): boolean {
  const upper = method.toUpperCase();
  return upper === "POST" || upper === "PUT" || upper === "PATCH" || upper === "DELETE";
}

function bytesToBase64Url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCodePoint(byte);
  }
  let encoded = btoa(binary).replaceAll("+", "-").replaceAll("/", "_");
  while (encoded.endsWith("=")) {
    encoded = encoded.slice(0, -1);
  }
  return encoded;
}

/**
 * Compute canonical base64url (no padding) `SHA-256` digest of an HTTP request body
 * using browser WebCrypto (`~0.2 ms`).
 */
export async function computePayloadHash(body: string | Uint8Array): Promise<string> {
  const bytes = typeof body === "string" ? new TextEncoder().encode(body) : body;
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const digest = await globalThis.crypto.subtle.digest("SHA-256", copy);
  return bytesToBase64Url(new Uint8Array(digest));
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Detect a `403 Forbidden` response requiring fresh `< 300 s` Passkey/TOTP step-up.
 */
export function parseStepUpRequired(status: number, body: unknown): StepUpChallengeInfo | null {
  if (status !== 403 || !isPlainObject(body)) {
    return null;
  }
  const nestedValue = body.error;
  const nested = isPlainObject(nestedValue) ? nestedValue : body;
  if (nested.error_code !== STEP_UP_REQUIRED_CODE && nested.code !== STEP_UP_REQUIRED_CODE) {
    return null;
  }
  const action = typeof nested.action === "string" ? nested.action : "sensitive_action";
  const maxAge = typeof nested.max_age_secs === "number"
    && Number.isFinite(nested.max_age_secs)
    && nested.max_age_secs >= 1
    && nested.max_age_secs <= 3600
    ? nested.max_age_secs
    : 300;
  return { error_code: STEP_UP_REQUIRED_CODE, action, max_age_secs: maxAge };
}

/**
 * Execute a sensitive mutation; if the backend responds with `403 step_up_required`,
 * request fresh step-up once and transparently replay the exact mutation preserving
 * all caller form state.
 */
export async function executeWithStepUpReplay<T>(
  runMutation: () => Promise<{ status: number; body: unknown; value?: T }>,
  requestStepUp: (info: StepUpChallengeInfo) => Promise<boolean>,
): Promise<{ status: number; body: unknown; value?: T; replayed: boolean }> {
  const first = await runMutation();
  const challenge = parseStepUpRequired(first.status, first.body);
  if (!challenge) {
    return { ...first, replayed: false };
  }
  const verified = await requestStepUp(challenge);
  if (!verified) {
    return { ...first, replayed: false };
  }
  const replay = await runMutation();
  return { ...replay, replayed: true };
}
