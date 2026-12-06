import { generateProof } from "dpop";
import { BindingUnavailable, browserBinding, forgetBrowserBinding, newBrowserBinding } from "./browserKey";
import type { SignInState } from "./SignInView";

type SignInOperation = "password" | "github_start" | "complete" | "mfa";
type Operation = SignInOperation | "account" | "renew" | "logout";
export interface BrowserAccount {
  id: string;
  username: string;
  email: string | null;
  avatar_url: string | null;
}
export type VerifiedBrowserAccount = BrowserAccount & { bindingKeyId: string };
export type SignInResult =
  | { kind: "authenticated"; userId: string; returnTo: string }
  | { kind: "verification" }
  | { kind: "provider"; authorizationUrl: string };
const paths: Record<Operation, string> = {
  password: "/iam/api/browser/password",
  github_start: "/iam/api/browser/github/start",
  complete: "/iam/api/browser/complete",
  mfa: "/iam/api/browser/mfa",
  account: "/iam/api/browser/account",
  renew: "/iam/api/browser/renew",
  logout: "/iam/api/browser/logout",
};
const returnRoutes = new Set(["/", "/status", "/status/"]);
const publicIdentifier = /^[A-Za-z0-9_-]{43}$/;
const sessionChallengePath = "/iam/api/browser/session-challenge";
const sessionEnvelope = /^[A-Za-z0-9_-]{97}[AQgw]$/;
/** Public key thumbprint used only to decide whether to attempt a guarded read. */
export const sessionHintKey = "oodhive-browser-session-key";

export function hasSessionHint(): boolean {
  try {
    return publicIdentifier.test(window.localStorage.getItem(sessionHintKey) ?? "");
  } catch {
    return true; // An unavailable hint cannot suppress restoration of an existing session.
  }
}

function updateSessionHint(keyId: string, active: boolean) {
  try {
    if (active) window.localStorage.setItem(sessionHintKey, keyId);
    else if (window.localStorage.getItem(sessionHintKey) === keyId) {
      window.localStorage.removeItem(sessionHintKey);
    }
  } catch { /* The IAM cookie and IndexedDB signer remain the only authority. */ }
}

export class BrowserSignInError extends Error {
  constructor(readonly code: string) {
    super("Browser sign-in failed");
  }
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function object(value: unknown): Record<string, unknown> {
  if (!isObject(value)) {
    throw new BrowserSignInError("invalid_response");
  }
  return value;
}

function invalidResponse(): never {
  throw new BrowserSignInError("invalid_response");
}

export function normalizeReturnTo(value: unknown): string {
  return typeof value === "string" && returnRoutes.has(value) ? value : "/";
}

export function parseChallenge(value: unknown, established = false): { nonce: string; keyId: string } {
  const data = object(value);
  const nonceFormat = established ? sessionEnvelope : publicIdentifier;
  if (typeof data.nonce !== "string" || !nonceFormat.test(data.nonce)
    || typeof data.key_id !== "string" || !publicIdentifier.test(data.key_id)
    || data.expires_in !== 60
    // Informational only: never override the library's browser-clock iat.
    || !("server_time" in data)) return invalidResponse();
  return { nonce: data.nonce, keyId: data.key_id };
}

function safeUser(value: unknown): value is BrowserAccount {
  const data = object(value);
  return typeof data.id === "string" && /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(data.id)
    && typeof data.username === "string"
    && (data.email === null || typeof data.email === "string")
    && (data.avatar_url === null || typeof data.avatar_url === "string");
}

export function parseSignInResult(status: number, value: unknown): SignInResult {
  const data = object(value);
  if (status === 202 && data.state === "mfa_required" && data.method === "totp") {
    return { kind: "verification" };
  }
  if (status === 200 && data.state === "authenticated" && safeUser(data.user)
    && typeof data.return_to === "string" && returnRoutes.has(data.return_to)) {
    return { kind: "authenticated", userId: data.user.id, returnTo: data.return_to };
  }
  return invalidResponse();
}

export function parseProviderUrl(value: unknown): string {
  const data = object(value);
  if (typeof data.authorization_url !== "string") return invalidResponse();
  let url: URL;
  try { url = new URL(data.authorization_url); } catch { return invalidResponse(); }
  if (url.protocol !== "https:" || url.username || url.password || url.hash) return invalidResponse();
  // The configured provider registry is authoritative; never build OAuth URLs.
  return url.href;
}

const errorCodes = new Map<number, ReadonlySet<string>>([
  [400, new Set(["invalid_request", "provider_cancelled", "provider_authentication_failed", "invalid_code"])],
  [401, new Set(["invalid_credentials", "session_unavailable"])],
  [403, new Set(["csrf_rejected"])],
  [409, new Set(["flow_unavailable"])],
  [429, new Set(["too_many_attempts"])],
  [503, new Set(["authentication_unavailable"])],
]);

async function requestJson(path: string, method: "POST" | "GET", body: unknown, signal: AbortSignal, proof?: string): Promise<{ status: number; value: unknown }> {
  signal.throwIfAborted();
  const response = await fetch(path, {
    method,
    mode: "same-origin",
    // Keep the browser-generated Origin for POST while omitting the document path.
    referrerPolicy: "strict-origin",
    credentials: "same-origin",
    cache: "no-store",
    redirect: "error",
    headers: {
      Accept: "application/json",
      ...(method === "POST" ? { "Content-Type": "application/json" } : {}),
      ...(proof ? { DPoP: proof } : {}),
    },
    ...(method === "POST" ? { body: JSON.stringify(body) } : {}),
    signal,
  });
  if ((path === paths.renew || path === paths.logout) && response.status === 204) {
    return { status: 204, value: undefined };
  }
  if (path === paths.account || path === sessionChallengePath) {
    // Envoy can refuse admission before reaching the IAM JSON handler.
    if (response.status === 503) throw new BrowserSignInError("authentication_unavailable");
    if (response.status === 403) throw new BrowserSignInError("session_unavailable");
  }
  if (!response.headers.get("content-type")?.toLowerCase().includes("application/json")) return invalidResponse();
  const text = await boundedResponseText(response);
  let value: unknown;
  try { value = JSON.parse(text) as unknown; } catch { return invalidResponse(); }
  if (!response.ok) {
    const error = object(object(value).error);
    if (typeof error.code === "string" && errorCodes.get(response.status)?.has(error.code)
      && typeof error.message === "string") {
      throw new BrowserSignInError(error.code);
    }
    return invalidResponse();
  }
  return { status: response.status, value };
}

async function boundedResponseText(response: Response): Promise<string> {
  const reader = response.body?.getReader();
  if (!reader) return invalidResponse();
  const decoder = new TextDecoder();
  let bytes = 0;
  let text = "";
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return text + decoder.decode();
      bytes += value.byteLength;
      if (bytes > 16_384) {
        await reader.cancel();
        return invalidResponse();
      }
      text += decoder.decode(value, { stream: true });
    }
  } finally {
    reader.releaseLock();
  }
}

/**
 * One fresh challenge/proof per user operation, with no mutation retry and no
 * bearer or unbound-cookie fallback. No returned identity is persisted here.
 */
async function boundOperation(
  operation: Operation,
  body: Record<string, string>,
  signal: AbortSignal,
  expectedKeyId?: string,
): Promise<{ status: number; value: unknown; keyId: string }> {
  const established = operation === "account" || operation === "renew" || operation === "logout";
  const deadline = AbortSignal.any([signal, AbortSignal.timeout(operation === "logout" ? 10_000 : 5_000)]);
  const starting = operation === "password" || operation === "github_start";
  const created = starting ? await newBrowserBinding(deadline) : undefined;
  try { deadline.throwIfAborted(); }
  catch (error) {
    // This is the last definitely-unsent boundary. Once requestJson is invoked,
    // even a timeout/refusal is an uncertain transport outcome: retain the key.
    if (created) {
      try { await forgetBrowserBinding(created.keyId); } catch { /* Bounded TTL remains. */ }
    }
    throw error;
  }
  const challengePath = established ? sessionChallengePath : "/iam/api/browser/challenge";
  const challengeResponse = await requestJson(challengePath, "POST", {
    operation,
    ...(created ? { public_jwk: created.publicJwk } : {}),
  }, deadline);
  if (challengeResponse.status !== 200) return invalidResponse();
  const challenge = parseChallenge(challengeResponse.value, established);
  if (expectedKeyId !== undefined && expectedKeyId !== challenge.keyId) {
    throw new BrowserSignInError("session_changed");
  }
  // Select the retained signer for the immutable key chosen by IAM or Check.
  // Never substitute a "latest" key.
  const binding = created ?? await browserBinding(challenge.keyId, deadline);
  if (challenge.keyId !== binding.keyId) throw new BindingUnavailable();
  deadline.throwIfAborted();
  const method = operation === "account" ? "GET" : "POST";
  let proof: string;
  try {
    proof = await generateProof(binding.pair, new URL(paths[operation], window.location.origin).href, method, challenge.nonce);
  } catch {
    throw new BindingUnavailable();
  }
  const result = await requestJson(paths[operation], method, body, deadline, proof);
  deadline.throwIfAborted();
  return { ...result, keyId: binding.keyId };
}

export async function browserSignIn(
  operation: SignInOperation,
  body: Record<string, string>,
  signal: AbortSignal,
): Promise<SignInResult> {
  const result = await boundOperation(operation, body, signal);
  if (operation === "github_start") {
    if (result.status !== 200) return invalidResponse();
    return { kind: "provider", authorizationUrl: parseProviderUrl(result.value) };
  }
  const parsed = parseSignInResult(result.status, result.value);
  if (parsed.kind === "authenticated") updateSessionHint(result.keyId, true);
  return parsed;
}

/** A guarded account read, not cached client identity or navigation admission. */
export async function browserAccount(signal: AbortSignal): Promise<VerifiedBrowserAccount> {
  const result = await boundOperation("account", {}, signal);
  if (result.status !== 200 || !safeUser(result.value)) return invalidResponse();
  const { id, username, email, avatar_url } = result.value;
  return { id, username, email, avatar_url, bindingKeyId: result.keyId };
}

export async function browserLogout(keyId: string, signal: AbortSignal): Promise<void> {
  const result = await boundOperation("logout", {}, signal, keyId);
  if (result.status !== 204) return invalidResponse();
  updateSessionHint(result.keyId, false);
  try { await forgetBrowserBinding(result.keyId); } catch { /* IAM termination is already confirmed. */ }
}

export async function browserRenew(keyId: string, signal: AbortSignal): Promise<void> {
  const result = await boundOperation("renew", {}, signal, keyId);
  if (result.status !== 204) return invalidResponse();
}

export function signInError(error: unknown): NonNullable<SignInState["error"]> {
  if (error instanceof BindingUnavailable) return "secure-session-unavailable";
  if (error instanceof BrowserSignInError
    && ["invalid_credentials", "invalid_code", "provider_cancelled", "provider_authentication_failed",
      "session_unavailable", "flow_unavailable", "too_many_attempts"].includes(error.code)) return "rejected";
  return "unavailable";
}
