import {
  parseFollowUpSession,
  parseFollowUpStatus,
  readErrorCode,
  type FollowUpSession,
  type FollowUpStatus,
  type TransferScope,
} from "./contract";

export type CredentialProof =
  | { kind: "password"; email: string; password: string; totpCode?: string }
  | { kind: "code"; email: string; code: string; totpCode?: string };

export type FollowUpApiResult<T> =
  | { ok: true; data: T }
  | { ok: false; status: number; code?: string };

const ANONYMOUS_TIMEOUT_MS = 20_000;
const MAX_RESPONSE_BYTES = 128 * 1024;

async function readBoundedText(response: Response): Promise<string | null> {
  const declared = Number(response.headers.get("content-length") ?? "0");
  if (Number.isFinite(declared) && declared > MAX_RESPONSE_BYTES) return null;
  if (!response.body) {
    const text = await response.text();
    return new TextEncoder().encode(text).length <= MAX_RESPONSE_BYTES ? text : null;
  }
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > MAX_RESPONSE_BYTES) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const combined = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    combined.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return new TextDecoder().decode(combined);
}

async function callAnonymousLifecycle(
  path: string,
  method: "GET" | "POST",
  signal: AbortSignal,
  body?: unknown,
  followupToken?: string,
): Promise<{ status: number; value: unknown }> {
  const controller = new AbortController();
  const onAbort = () => { controller.abort(); };
  if (signal.aborted) {
    controller.abort();
  } else {
    signal.addEventListener("abort", onAbort, { once: true });
  }
  const timer = globalThis.setTimeout(() => { controller.abort(); }, ANONYMOUS_TIMEOUT_MS);
  try {
    const response = await fetch(path, {
      method,
      signal: controller.signal,
      mode: "same-origin",
      // Never attach ordinary session cookies on lifecycle follow-up / reactivation routes (ADR 0425).
      credentials: "omit",
      referrerPolicy: "strict-origin",
      cache: "no-store",
      redirect: "error",
      headers: {
        Accept: "application/json",
        ...(method === "POST" ? { "Content-Type": "application/json" } : {}),
        ...(followupToken ? { "X-Account-Followup-Token": followupToken } : {}),
      },
      ...(method === "POST" ? { body: JSON.stringify(body ?? {}) } : {}),
    });
    let value: unknown;
    if (response.headers.get("content-type")?.toLowerCase().includes("application/json")) {
      try {
        const text = await readBoundedText(response);
        value = text === null ? undefined : (JSON.parse(text) as unknown);
      } catch {
        value = undefined;
      }
    }
    return { status: response.status, value };
  } finally {
    globalThis.clearTimeout(timer);
    signal.removeEventListener("abort", onAbort);
  }
}

function serializeProof(proof: CredentialProof): Record<string, string> {
  const totp = proof.totpCode?.trim();
  const base = proof.kind === "password"
    ? { email: proof.email.trim(), password: proof.password }
    : { email: proof.email.trim(), verification_code: proof.code.trim() };
  return totp ? { ...base, totp_code: totp } : base;
}

export async function requestChallengeCode(
  email: string,
  purpose: "reactivate" | "follow_up",
  signal: AbortSignal,
): Promise<boolean> {
  const { status } = await callAnonymousLifecycle(
    "/iam/api/browser/account-lifecycle/challenge-code",
    "POST",
    signal,
    { email: email.trim(), purpose },
  );
  return status === 202;
}

export async function reactivateSuspendedAccount(
  proof: CredentialProof,
  signal: AbortSignal,
): Promise<FollowUpApiResult<{ organizationsUnarchived: boolean; projectsUnarchived: boolean }>> {
  const { status, value } = await callAnonymousLifecycle(
    "/iam/api/browser/account-lifecycle/reactivate",
    "POST",
    signal,
    serializeProof(proof),
  );
  if (status === 200 && typeof value === "object" && value !== null
    && "status" in value && value.status === "active") {
    return {
      ok: true,
      data: {
        organizationsUnarchived: "organizations_unarchived" in value && value.organizations_unarchived === true,
        projectsUnarchived: "projects_unarchived" in value && value.projects_unarchived === true,
      },
    };
  }
  const code = readErrorCode(value);
  return code ? { ok: false, status, code } : { ok: false, status };
}

export async function authenticateFollowUp(
  proof: CredentialProof,
  signal: AbortSignal,
): Promise<FollowUpApiResult<FollowUpSession>> {
  const { status, value } = await callAnonymousLifecycle(
    "/iam/api/browser/account-lifecycle/follow-up/authenticate",
    "POST",
    signal,
    serializeProof(proof),
  );
  if (status === 200) {
    const parsed = parseFollowUpSession(value);
    if (parsed) return { ok: true, data: parsed };
  }
  const code = readErrorCode(value);
  return code ? { ok: false, status, code } : { ok: false, status };
}

export async function fetchFollowUpStatus(
  token: string,
  signal: AbortSignal,
): Promise<FollowUpApiResult<FollowUpStatus>> {
  const { status, value } = await callAnonymousLifecycle(
    "/iam/api/browser/account-lifecycle/follow-up/status",
    "GET",
    signal,
    undefined,
    token,
  );
  if (status === 200) {
    const parsed = parseFollowUpStatus(value);
    if (parsed) return { ok: true, data: parsed };
  }
  const code = readErrorCode(value);
  return code ? { ok: false, status, code } : { ok: false, status };
}

export async function closeFollowUp(
  token: string,
  signal: AbortSignal,
): Promise<boolean> {
  const { status } = await callAnonymousLifecycle(
    "/iam/api/browser/account-lifecycle/follow-up/close",
    "POST",
    signal,
    {},
    token,
  );
  return status === 204 || status === 200;
}

export async function cancelPendingDeletion(
  token: string,
  signal: AbortSignal,
): Promise<FollowUpApiResult<{ status: "active" }>> {
  const { status, value } = await callAnonymousLifecycle(
    "/iam/api/browser/account-lifecycle/follow-up/cancel-deletion",
    "POST",
    signal,
    {},
    token,
  );
  if (status === 200 && typeof value === "object" && value !== null
    && "status" in value && value.status === "active") {
    return { ok: true, data: { status: "active" } };
  }
  const code = readErrorCode(value);
  return code ? { ok: false, status, code } : { ok: false, status };
}

export async function cancelFollowUpTransfer(
  token: string,
  scope: TransferScope,
  resourceId: string,
  transferId: string,
  signal: AbortSignal,
): Promise<FollowUpApiResult<{ resourceUnarchived: boolean }>> {
  const { status, value } = await callAnonymousLifecycle(
    "/iam/api/browser/account-lifecycle/follow-up/cancel-transfer",
    "POST",
    signal,
    { scope, resource_id: resourceId, transfer_id: transferId },
    token,
  );
  if (status === 200 && typeof value === "object" && value !== null
    && "cancelled" in value && value.cancelled === true) {
    return {
      ok: true,
      data: { resourceUnarchived: "resource_unarchived" in value && value.resource_unarchived === true },
    };
  }
  const code = readErrorCode(value);
  return code ? { ok: false, status, code } : { ok: false, status };
}
