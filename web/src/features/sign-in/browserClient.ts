import { generateProof } from "dpop";
import {
  BindingUnavailable, browserBinding, clearWorkLogin, forgetBrowserBinding, newBrowserBinding,
  selectedWorkLogin, selectWorkLogin,
} from "./browserKey";
import {
  computePayloadHash, executeWithStepUpReplay, isMutatingMethod, parseStepUpRequired,
  type StepUpChallengeInfo,
} from "./dpopPayload";
import { invalidNewPasswordCodes } from "./passwordRecoveryClient";
import { requestRegisteredStepUp } from "./stepUpCoordinator";
import type { SignInState } from "./SignInView";

type SignInOperation = "password" | "github_start" | "enterprise_start" | "complete" | "mfa";
export type SignInSource = Extract<SignInState, { kind: "verification" }>["source"];
type SignupOperation = "signup" | "signup_complete";
type GithubSignupOperation = "github_signup_start" | "github_signup_complete" | "github_signup_confirm";
type WorkSignupOperation = "enterprise_signup_start" | "enterprise_signup_complete" | "enterprise_signup_confirm" | "enterprise_signup_cancel";
type GithubLinkOperation = "github_link_start" | "github_link_complete" | "github_link_confirm";
type WorkLinkOperation = "enterprise_link_start" | "enterprise_link_complete" | "enterprise_link_confirm" | "enterprise_link_cancel";
type Operation = SignInOperation | SignupOperation | GithubSignupOperation | WorkSignupOperation | GithubLinkOperation | WorkLinkOperation | "account" | "renew" | "logout" | "step_up" | "authenticator";
type RequestMethod = "GET" | "POST" | "PATCH" | "DELETE";
export interface BrowserAccount {
  id: string;
  username: string;
  email: string | null;
  avatar_url: string | null;
}
export type VerifiedBrowserAccount = BrowserAccount & { bindingKeyId: string; github_linked: boolean };
export interface BrowserProfilePatch {
  username?: string;
  avatar_url?: string | null;
}
export type SignInResult =
  | { kind: "authenticated"; userId: string; returnTo: string }
  | { kind: "verification" }
  | { kind: "provider"; authorizationUrl: string };
export interface WorkConnectionChoice {
  signup_available?: boolean;
  connection_id: string;
  label: string;
}
const paths: Record<Operation, string> = {
  password: "/iam/api/browser/password",
  github_start: "/iam/api/browser/github/start",
  enterprise_start: "/iam/api/browser/enterprise/start",
  complete: "/iam/api/browser/complete",
  mfa: "/iam/api/browser/mfa",
  authenticator: "/iam/api/browser/authenticator",
  account: "/iam/api/browser/account",
  renew: "/iam/api/browser/renew",
  logout: "/iam/api/browser/logout",
  step_up: "/iam/api/browser/step-up",
  signup: "/iam/api/browser/signup",
  signup_complete: "/iam/api/browser/signup/complete",
  github_signup_start: "/iam/api/browser/github/signup/start",
  github_signup_complete: "/iam/api/browser/github/signup/complete",
  github_signup_confirm: "/iam/api/browser/github/signup/confirm",
  enterprise_signup_start: "/iam/api/browser/enterprise/signup/start",
  enterprise_signup_complete: "/iam/api/browser/enterprise/signup/complete",
  enterprise_signup_confirm: "/iam/api/browser/enterprise/signup/confirm",
  enterprise_signup_cancel: "/iam/api/browser/enterprise/signup/cancel",
  github_link_start: "/iam/api/browser/github/link/start",
  github_link_complete: "/iam/api/browser/github/link/complete",
  github_link_confirm: "/iam/api/browser/github/link/confirm",
  enterprise_link_start: "/iam/api/browser/enterprise/link/start",
  enterprise_link_complete: "/iam/api/browser/enterprise/link/complete",
  enterprise_link_confirm: "/iam/api/browser/enterprise/link/confirm",
  enterprise_link_cancel: "/iam/api/browser/enterprise/link/cancel",
};
const returnRoutes = new Set(["/", "/status", "/status/", "/account/settings"]);
const projectReturnRoute = /^\/projects\/[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
export const guidedExistingSignInPath = "/login?return_to=%2Faccount%2Fsettings&guided_existing=1";
const publicIdentifier = /^[A-Za-z0-9_-]{43}$/;
const sessionChallengePath = "/iam/api/browser/session-challenge";
const profilePath = "/iam/api/me";
const passwordChangePath = "/iam/api/auth/password/reset-authenticated";
const addressesPath = "/iam/api/me/email-addresses";
const requestAddressPath = "/iam/api/me/email-verification/request";
const confirmAddressPath = "/iam/api/me/email-verification/confirm";
const totpPath = "/iam/api/me/totp";
const totpEnrollmentPath = `${totpPath}/enrollment`;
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

export function hasReplacementSessionHint(keyId: string): boolean {
  try {
    const hint = window.localStorage.getItem(sessionHintKey);
    return hint !== null && hint !== keyId && publicIdentifier.test(hint);
  } catch {
    return false;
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

class StepUpRequiredError extends Error {
  constructor(readonly challenge: StepUpChallengeInfo) {
    super("Step-up verification required");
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

function isReturnRoute(value: unknown): value is string {
  return typeof value === "string" && (returnRoutes.has(value) || projectReturnRoute.test(value));
}

export function normalizeReturnTo(value: unknown): string {
  return isReturnRoute(value) ? value : "/";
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
    && isReturnRoute(data.return_to)) {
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
  [409, new Set(["flow_unavailable", "existing_account", "provider_sign_in_required",
    "reauthentication_required", "verified_address_required", "provider_already_linked", "provider_email_conflict"])],
  [429, new Set(["too_many_attempts"])],
  [503, new Set(["authentication_unavailable"])],
]);

const profileErrorCodes = new Map<number, ReadonlySet<string>>([
  [400, new Set(["invalid_request", "validation_error", "validation_failed"])],
  [409, new Set(["username_taken"])],
  [422, new Set(["invalid_username", "invalid_avatar_url"])],
  [429, new Set(["too_many_attempts"])],
]);

const passwordChangeErrorCodes = new Map<number, ReadonlySet<string>>([
  [400, new Set(["incorrect_current_password", "validation_failed"])],
  [422, new Set(["empty_string", "validation_error", "validation_failed", ...invalidNewPasswordCodes])],
]);

const totpErrorCodes = new Map<number, ReadonlySet<string>>([
  [401, new Set(["invalid_credentials"])],
  [404, new Set(["enrollment_not_found"])],
  [409, new Set(["enrollment_not_available"])],
  [422, new Set(["invalid_totp_confirmation"])],
  [429, new Set(["totp_throttled"])],
  [503, new Set(["totp_unavailable"])],
]);

type EmptyResponse = { status: number; value: undefined };

function isTotpResource(path: string): boolean {
  return path === totpPath || path === totpEnrollmentPath || path.startsWith(`${totpEnrollmentPath}/`);
}

function throwForStatus(response: Response, ...errors: Array<readonly [number, string]>): void {
  for (const [status, code] of errors) {
    if (response.status === status) throw new BrowserSignInError(code);
  }
}

function addressResponse(path: string, response: Response): EmptyResponse | undefined {
  if (path !== requestAddressPath && path !== confirmAddressPath && path !== addressesPath) return undefined;
  throwForStatus(response,
    [401, "session_unavailable"], [403, "session_unavailable"], [404, "address_unavailable"],
    [429, "too_many_attempts"], [503, "authentication_unavailable"]);
  if ((path === requestAddressPath && response.status === 202)
    || (path === confirmAddressPath && response.status === 204)) {
    return { status: response.status, value: undefined };
  }
  return undefined;
}

function noContentResponse(
  path: string, method: RequestMethod, totpResource: boolean, response: Response,
): EmptyResponse | undefined {
  const noContentPath = path === paths.renew || path === paths.logout || path === paths.enterprise_link_cancel
    || path === paths.enterprise_signup_cancel || (totpResource && method === "DELETE");
  if (noContentPath && response.status === 204) return { status: 204, value: undefined };
  return undefined;
}

function validateSessionResourceResponse(path: string, response: Response, totpResource: boolean): void {
  if (path === paths.account || path === sessionChallengePath) {
    // Envoy can refuse admission before reaching the IAM JSON handler.
    throwForStatus(response, [503, "authentication_unavailable"], [403, "session_unavailable"]);
  }
  if (path === profilePath) {
    throwForStatus(response,
      [401, "session_unavailable"], [403, "profile_forbidden"], [503, "authentication_unavailable"]);
  }
  if (path === passwordChangePath) {
    throwForStatus(response,
      [401, "session_unavailable"], [403, "session_unavailable"],
      [429, "too_many_attempts"], [503, "authentication_unavailable"]);
  }
  if (totpResource) throwForStatus(response, [403, "session_unavailable"]);
}

function errorCodesForResource(path: string, totpResource: boolean) {
  if (path === profilePath) return profileErrorCodes;
  if (path === passwordChangePath) return passwordChangeErrorCodes;
  if (totpResource) return totpErrorCodes;
  return undefined;
}

function throwResponseError(path: string, response: Response, totpResource: boolean, value: unknown): never {
  const error = object(object(value).error);
  const resourceErrors = errorCodesForResource(path, totpResource);
  const code = resourceErrors ? error.error_code : error.code;
  const allowed = resourceErrors ?? errorCodes;
  const pendingRegistration = path === paths.password && response.status === 409
    && (code === "registration_incomplete" || code === "email_not_verified");
  const signupUsernameTaken = (path === paths.signup_complete || path === paths.enterprise_signup_confirm)
    && response.status === 409 && code === "username_taken";
  if (typeof code === "string" && (pendingRegistration || signupUsernameTaken || allowed.get(response.status)?.has(code))
    && typeof error.message === "string") {
    throw new BrowserSignInError(code);
  }
  return invalidResponse();
}

type PreReadForbidden = { consumed: boolean; validJson: boolean; value: unknown };

async function readForbiddenStepUp(method: RequestMethod, response: Response): Promise<PreReadForbidden> {
  const isJson = response.headers.get("content-type")?.toLowerCase().includes("application/json");
  if (!isMutatingMethod(method) || response.status !== 403 || !isJson) {
    return { consumed: false, validJson: false, value: undefined };
  }
  const forbiddenText = await boundedResponseText(response, 4_096);
  try {
    const parsed = JSON.parse(forbiddenText) as unknown;
    const stepUp = parseStepUpRequired(403, parsed);
    if (stepUp) throw new StepUpRequiredError(stepUp);
    return { consumed: true, validJson: true, value: parsed };
  } catch (error) {
    if (error instanceof StepUpRequiredError) throw error;
    return { consumed: true, validJson: false, value: undefined };
  }
}

async function readJsonPayload(response: Response, preRead: PreReadForbidden): Promise<unknown> {
  if (preRead.consumed) {
    if (!preRead.validJson) return invalidResponse();
    return preRead.value;
  }
  const text = await boundedResponseText(response);
  try { return JSON.parse(text) as unknown; } catch { return invalidResponse(); }
}

async function requestJson(
  path: string, method: RequestMethod, body: unknown, signal: AbortSignal, proof?: string, loginKey?: string,
  serializedBody?: string,
): Promise<{ status: number; value: unknown }> {
  signal.throwIfAborted();
  const payload = method !== "GET" ? (serializedBody ?? JSON.stringify(body)) : undefined;
  const response = await fetch(path, {
    method,
    mode: "same-origin",
    // Keep the browser-generated Origin for mutations while omitting the document path.
    referrerPolicy: "strict-origin",
    credentials: "same-origin",
    cache: "no-store",
    redirect: "error",
    headers: {
      Accept: "application/json",
      ...(method !== "GET" ? { "Content-Type": "application/json" } : {}),
      ...(proof ? { DPoP: proof } : {}),
      ...(loginKey ? { "X-Oodhive-Login-Key": loginKey } : {}),
    },
    ...(payload !== undefined ? { body: payload } : {}),
    signal,
  });
  const preReadForbidden = await readForbiddenStepUp(method, response);
  const totpResource = isTotpResource(path);
  const address = addressResponse(path, response);
  if (address) return address;
  const noContent = noContentResponse(path, method, totpResource, response);
  if (noContent) return noContent;
  validateSessionResourceResponse(path, response, totpResource);
  if (!response.headers.get("content-type")?.toLowerCase().includes("application/json")) return invalidResponse();
  const value = await readJsonPayload(response, preReadForbidden);
  if (!response.ok) return throwResponseError(path, response, totpResource, value);
  return { status: response.status, value };
}

async function boundedResponseText(response: Response, limit = 16_384): Promise<string> {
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
      if (bytes > limit) {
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
type BoundOperationResult = { status: number; value: unknown; keyId: string };

function operationFlags(operation: Operation, body: Record<string, string>) {
  const established = operation === "account" || operation === "renew" || operation === "logout"
    || operation === "step_up" || operation === "authenticator"
    || operation.startsWith("github_link_") || operation.startsWith("enterprise_link_");
  const waitsForRevocation = operation === "logout" || ((operation === "mfa" || operation === "authenticator")
    && body.action === "confirm");
  const starting = operation === "password" || operation === "github_start" || operation === "enterprise_start" || operation === "signup"
    || operation === "github_signup_start" || operation === "enterprise_signup_start";
  return { established, waitsForRevocation, starting };
}

async function withStepUpReplay<T>(
  keyId: string,
  signal: AbortSignal,
  run: () => Promise<T>,
): Promise<T> {
  const outcome = await executeWithStepUpReplay<T>(
    async () => {
      try {
        const value = await run();
        return { status: 200, body: undefined, value };
      } catch (error) {
        if (error instanceof StepUpRequiredError) {
          return { status: 403, body: error.challenge };
        }
        throw error;
      }
    },
    (info) => requestRegisteredStepUp({ challenge: info, keyId, signal }),
  );
  if (parseStepUpRequired(outcome.status, outcome.body)) {
    throw new BrowserSignInError(outcome.replayed ? "step_up_required" : "step_up_cancelled");
  }
  if (outcome.value === undefined) {
    return invalidResponse();
  }
  return outcome.value;
}

async function bootstrapBoundOperation<T>(operation: Operation, deadline: AbortSignal, bootstrap: () => Promise<T>): Promise<T> {
  if (operation === "password") return await loginBootstrap(deadline, bootstrap);
  return bootstrap();
}

async function withDeadline<T>(
  signal: AbortSignal,
  timeoutMs: number,
  action: (deadline: AbortSignal) => Promise<T>,
): Promise<T> {
  const controller = new AbortController();
  const forwardAbort = () => {
    controller.abort(signal.reason);
  };
  if (signal.aborted) {
    controller.abort(signal.reason);
    return action(controller.signal);
  }
  signal.addEventListener("abort", forwardAbort, { once: true });
  const timer = globalThis.setTimeout(() => {
    controller.abort(new DOMException("The operation timed out.", "TimeoutError"));
  }, timeoutMs);
  try {
    return await action(controller.signal);
  } finally {
    globalThis.clearTimeout(timer);
    signal.removeEventListener("abort", forwardAbort);
  }
}

async function boundOperation(
  operation: Operation,
  body: Record<string, string>,
  signal: AbortSignal,
  expectedKeyId?: string,
  guidedExisting = false,
): Promise<BoundOperationResult> {
  const { established, waitsForRevocation, starting } = operationFlags(operation, body);
  const runOnce = () => withDeadline(signal, waitsForRevocation ? 10_000 : 5_000, async (deadline) => {
    const challengePath = established ? sessionChallengePath : "/iam/api/browser/challenge";
    const loginKey = operation === "complete" || operation === "mfa" ? expectedKeyId : undefined;
    const bootstrap = () => requestChallenge(operation, challengePath, starting, guidedExisting, deadline, loginKey);
    // Release the bootstrap lock before transmitting the password.
    const { created, challengeResponse } = await bootstrapBoundOperation(operation, deadline, bootstrap);
    if (challengeResponse.status !== 200) return invalidResponse();
    const challenge = parseChallenge(challengeResponse.value, established);
    if (loginKey && selectedWorkLogin() !== loginKey) throw new BrowserSignInError("flow_unavailable");
    if (expectedKeyId !== undefined && expectedKeyId !== challenge.keyId) {
      throw new BrowserSignInError("session_changed");
    }
    // Select the retained signer for the immutable key chosen by IAM or Check.
    // Never substitute a "latest" key.
    const binding = created ?? await browserBinding(challenge.keyId, deadline);
    if (challenge.keyId !== binding.keyId) throw new BindingUnavailable();
    deadline.throwIfAborted();
    const method = operation === "account" ? "GET" : "POST";
    const serializedBody = method !== "GET" ? JSON.stringify(body) : undefined;
    let proof: string;
    try {
      proof = await signProof(
        binding.pair,
        new URL(paths[operation], window.location.origin).href,
        method,
        challenge.nonce,
        serializedBody,
      );
    } catch {
      throw new BindingUnavailable();
    }
    if (loginKey && selectedWorkLogin() !== loginKey) throw new BrowserSignInError("flow_unavailable");
    const result = await requestJson(paths[operation], method, body, deadline, proof,
      operation === "enterprise_start" ? challenge.keyId : loginKey, serializedBody);
    deadline.throwIfAborted();
    return { ...result, keyId: binding.keyId };
  });
  if (established && operation !== "account" && operation !== "step_up" && expectedKeyId !== undefined) {
    return withStepUpReplay(expectedKeyId, signal, runOnce);
  }
  return runOnce();
}

async function requestChallenge(
  operation: Operation, challengePath: string, starting: boolean, guidedExisting: boolean,
  deadline: AbortSignal, loginKey?: string,
) {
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
  const challengeResponse = await requestJson(challengePath, "POST", {
    operation,
    ...(created ? { public_jwk: created.publicJwk } : {}),
    ...(created && guidedExisting ? { guided_existing: true } : {}),
  }, deadline, undefined, loginKey);
  return { created, challengeResponse };
}

// A one-render hint, never a credential or an account decision. A new
// document or another account cannot inherit an old recommendation.
let recommendation: string | undefined;
export function hasRecommendation(keyId: string): boolean {
  return recommendation === keyId;
}

export function consumeRecommendation(keyId: string) {
  if (hasRecommendation(keyId)) recommendation = undefined;
}

// Serialize initialization of the generation and provider cookies across all
// login methods. Never hold this lock over a redirect, completion or MFA.
function loginBootstrap<T>(signal: AbortSignal, start: () => Promise<T>) {
  signal.throwIfAborted();
  if (!("locks" in navigator)) throw new BindingUnavailable();
  return navigator.locks.request("oodhive-enterprise-login-bootstrap", { signal }, start);
}

async function continueWorkLogin(
  operation: "complete" | "mfa", body: Record<string, string>, signal: AbortSignal, pinnedKey?: string,
) {
  signal.throwIfAborted();
  // Only the callback may select a key. Verification and recovery belong to
  // the exact attempt that received the factor challenge, even after Back.
  const keyId = operation === "complete" ? selectedWorkLogin() : pinnedKey;
  if (!keyId || selectedWorkLogin() !== keyId) throw new BrowserSignInError("flow_unavailable");
  try {
    const result = await boundOperation(operation, body, signal, keyId);
    if (selectedWorkLogin() !== keyId) throw new BrowserSignInError("flow_unavailable");
    return result;
  } catch (error) {
    if (error instanceof BrowserSignInError
      && ["flow_unavailable", "provider_cancelled", "provider_authentication_failed"].includes(error.code)) {
      clearWorkLogin(keyId);
    }
    throw error;
  }
}

async function beginSignInRequest(
  operation: SignInOperation,
  body: Record<string, string>,
  signal: AbortSignal,
  source: SignInSource | undefined,
  pinnedWorkKey: string | undefined,
  request: () => Promise<BoundOperationResult>,
): Promise<BoundOperationResult> {
  if (operation === "enterprise_start" || operation === "github_start") {
    return withDeadline(signal, 10_000, (deadline) => loginBootstrap(deadline, request));
  }
  if (source === "enterprise" && (operation === "complete" || operation === "mfa")) {
    return continueWorkLogin(operation, body, signal, pinnedWorkKey);
  }
  return request();
}

export async function browserSignIn(
  operation: SignInOperation,
  body: Record<string, string>,
  signal: AbortSignal,
  guidedExisting = false,
  source?: SignInSource,
  pinnedWorkKey?: string,
): Promise<SignInResult> {
  const request = () => boundOperation(operation, body, signal, undefined, guidedExisting);
  const result = await beginSignInRequest(operation, body, signal, source, pinnedWorkKey, request);
  signal.throwIfAborted();
  if (operation === "github_start" || operation === "enterprise_start") {
    if (result.status !== 200) return invalidResponse();
    const authorizationUrl = parseProviderUrl(result.value);
    if (operation === "enterprise_start") selectWorkLogin(result.keyId);
    return { kind: "provider", authorizationUrl };
  }
  const parsed = parseSignInResult(result.status, result.value);
  if (parsed.kind === "authenticated") {
    updateSessionHint(result.keyId, true);
    if (source === "enterprise") clearWorkLogin(result.keyId);
    recommendation = object(result.value).recommend_totp === true ? result.keyId : undefined;
  }
  return parsed;
}

export async function browserWorkConnections(entry: string, signal: AbortSignal): Promise<WorkConnectionChoice[]> {
  if (!publicIdentifier.test(entry)) return [];
  const result = await withDeadline(signal, 5_000, async (deadline) => {
    const response = await requestJson("/iam/api/browser/enterprise/connections", "POST", { entry }, deadline);
    deadline.throwIfAborted();
    return response;
  });
  if (result.status !== 200) return invalidResponse();
  const { connections } = object(result.value);
  if (!Array.isArray(connections)) return invalidResponse();
  const seen = new Set<string>();
  return connections.map((choice: unknown) => {
    const { connection_id, label, signup_available } = object(choice);
    if (typeof connection_id !== "string" || !uuid.test(connection_id) || seen.has(connection_id)
      || typeof label !== "string" || label.length === 0 || label.length > 128) return invalidResponse();
    seen.add(connection_id);
    return { connection_id, label, signup_available: signup_available === true };
  });
}

/** Registration continues with its pending key and never opens a browser session. */
export async function browserSignup(
  operation: SignupOperation,
  body: Record<string, string>,
  signal: AbortSignal,
  expectedKeyId?: string,
): Promise<{ kind: "username_required" | "verification_required"; bindingKeyId: string }> {
  if (operation === "signup_complete" && !expectedKeyId) {
    throw new BrowserSignInError("flow_unavailable");
  }
  const result = await boundOperation(operation, body, signal, expectedKeyId);
  const data = object(result.value);
  const expectedState = operation === "signup" ? "username_required" : "verification_required";
  if (result.status !== 202 || data.state !== expectedState) return invalidResponse();
  return { kind: expectedState, bindingKeyId: result.keyId };
}

export async function startGithubSignup(signal: AbortSignal): Promise<string> {
  const result = await boundOperation("github_signup_start", {}, signal);
  if (result.status !== 200) return invalidResponse();
  return parseProviderUrl(result.value);
}

export async function startWorkSignup(entry: string, connection_id: string, returnTo: string, signal: AbortSignal) {
  const result = await boundOperation("enterprise_signup_start", { entry, connection_id, return_to: returnTo }, signal);
  if (result.status !== 200) return invalidResponse();
  return { authorizationUrl: parseProviderUrl(result.value), bindingKeyId: result.keyId };
}

export async function cancelWorkSignup(signal: AbortSignal, keyId: string) {
  const result = await boundOperation("enterprise_signup_cancel", {}, signal, keyId);
  if (result.status !== 204) return invalidResponse();
}

export async function readProviderSignup(signal: AbortSignal, workKeyId?: string) {
  const result = workKeyId
    ? await boundOperation("enterprise_signup_complete", {}, signal, workKeyId)
    : await boundOperation("github_signup_complete", {}, signal);
  const data = object(result.value);
  const username = workKeyId && data.username_suggestion === null ? "" : data.username_suggestion;
  if (result.status !== 200 || data.state !== "signup_required"
    || typeof username !== "string" || (data.email !== null && typeof data.email !== "string")
    || data.email_required !== (data.email === null)) return invalidResponse();
  return { username, email: data.email, bindingKeyId: result.keyId };
}

export async function confirmProviderSignup(body: Record<string, string>, signal: AbortSignal, keyId: string, work: boolean) {
  const result = await boundOperation(work ? "enterprise_signup_confirm" : "github_signup_confirm", body, signal, keyId);
  const parsed = parseSignInResult(result.status, result.value);
  if (parsed.kind !== "authenticated") return invalidResponse();
  updateSessionHint(result.keyId, true);
  return parsed;
}

export async function startGithubLink(signal: AbortSignal, keyId: string): Promise<string> {
  const result = await boundOperation("github_link_start", {}, signal, keyId);
  if (result.status !== 200) return invalidResponse();
  return parseProviderUrl(result.value);
}

export async function readGithubLink(signal: AbortSignal, keyId: string) {
  const result = await boundOperation("github_link_complete", {}, signal, keyId);
  const data = object(result.value);
  if (result.status !== 200 || data.state !== "link_confirmation_required" || data.provider !== "github"
    || (data.provider_login !== null && typeof data.provider_login !== "string")
    || (data.email !== null && typeof data.email !== "string")) return invalidResponse();
  return { login: data.provider_login, email: data.email };
}

export async function confirmGithubLink(signal: AbortSignal, keyId: string): Promise<void> {
  const result = await boundOperation("github_link_confirm", {}, signal, keyId);
  const data = object(result.value);
  if (result.status !== 200 || data.state !== "linked" || data.provider !== "github") return invalidResponse();
}

export async function startWorkLink(entry: string, connection: string, signal: AbortSignal, keyId: string) {
  const result = await boundOperation("enterprise_link_start", { entry, connection_id: connection }, signal, keyId);
  if (result.status !== 200) return invalidResponse();
  return parseProviderUrl(result.value);
}

export async function previewWorkLink(signal: AbortSignal, keyId: string) {
  const result = await boundOperation("enterprise_link_complete", {}, signal, keyId);
  const data = object(result.value);
  if (result.status !== 200 || data.state !== "link_confirmation_required"
    || typeof data.attempt_id !== "string" || !uuid.test(data.attempt_id)
    || typeof data.connection_id !== "string" || !uuid.test(data.connection_id)
    || typeof data.label !== "string" || !data.label || data.label.length > 128) return invalidResponse();
  return { attemptId: data.attempt_id, connection: data.connection_id, label: data.label };
}

export async function cancelWorkLink(attemptId: string, signal: AbortSignal, keyId: string) {
  const result = await boundOperation("enterprise_link_cancel", { attempt_id: attemptId }, signal, keyId);
  if (result.status !== 204) return invalidResponse();
}

export async function confirmWorkLink(
  preview: Awaited<ReturnType<typeof previewWorkLink>>, signal: AbortSignal, keyId: string,
) {
  const result = await boundOperation("enterprise_link_confirm", { attempt_id: preview.attemptId }, signal, keyId);
  const data = object(result.value);
  if (result.status !== 200 || data.state !== "linked" || data.connection_id !== preview.connection) {
    return invalidResponse();
  }
}

/** Anonymous, generic feedback only; no account lookup or authentication. */
export async function resendVerification(email: string, signal: AbortSignal): Promise<void> {
  const result = await withDeadline(signal, 5_000, async (deadline) => {
    const response = await requestJson("/iam/api/auth/resend-verification", "POST", { email }, deadline);
    deadline.throwIfAborted();
    return response;
  });
  if (result.status !== 200 || typeof object(result.value).message !== "string") return invalidResponse();
}

/** A guarded account read, not cached client identity or navigation admission. */
export async function browserAccount(signal: AbortSignal): Promise<VerifiedBrowserAccount> {
  const result = await boundOperation("account", {}, signal);
  const data = object(result.value);
  if (result.status !== 200 || !safeUser(data) || typeof data.github_linked !== "boolean") return invalidResponse();
  const { id, username, email, avatar_url, github_linked } = data;
  return { id, username, email, avatar_url, github_linked, bindingKeyId: result.keyId };
}

const workTestPath = "/iam/api/browser/enterprise/test/start";

async function signProof(
  pair: Parameters<typeof generateProof>[0],
  url: string,
  method: RequestMethod,
  nonce: string,
  serializedBody?: string,
): Promise<string> {
  if (isMutatingMethod(method)) {
    const payloadHash = await computePayloadHash(serializedBody ?? "");
    return generateProof(pair, url, method, nonce, undefined, { payload_hash: payloadHash });
  }
  return generateProof(pair, url, method, nonce);
}

async function resourceProof(
  keyId: string, path: string, method: RequestMethod, deadline: AbortSignal, serializedBody?: string,
) {
  const challengeBody = path === workTestPath
    ? { operation: "enterprise_test_start" }
    : { operation: "request", method, target: path };
  const response = await requestJson(sessionChallengePath, "POST", challengeBody, deadline);
  if (response.status !== 200) return invalidResponse();
  const challenge = parseChallenge(response.value, true);
  if (challenge.keyId !== keyId) throw new BrowserSignInError("session_changed");
  const binding = await browserBinding(challenge.keyId, deadline);
  if (binding.keyId !== keyId) throw new BindingUnavailable();
  deadline.throwIfAborted();
  let proof: string;
  try {
    proof = await signProof(binding.pair, new URL(path, window.location.origin).href, method, challenge.nonce, serializedBody);
  } catch {
    throw new BindingUnavailable();
  }
  deadline.throwIfAborted();
  return proof;
}

async function boundResourceRequest(
  keyId: string,
  path: string,
  method: RequestMethod,
  body: unknown,
  signal: AbortSignal,
) {
  const runOnce = () => withDeadline(signal, 5_000, async (deadline) => {
    const serializedBody = method !== "GET" ? JSON.stringify(body) : undefined;
    const proof = await resourceProof(keyId, path, method, deadline, serializedBody);
    const result = await requestJson(path, method, body, deadline, proof, undefined, serializedBody);
    deadline.throwIfAborted();
    return result;
  });
  if (isMutatingMethod(method)) {
    return withStepUpReplay(keyId, signal, runOnce);
  }
  return runOnce();
}

export type StepUpFactor =
  | { kind: "totp"; code: string }
  | { kind: "password"; email: string; password: string };

/** Establish a fresh `< 300 s` step-up timestamp on the active bound browser session. */
export async function browserStepUp(
  keyId: string,
  factor: StepUpFactor,
  signal: AbortSignal,
): Promise<{ verifiedAt: string; maxAgeSecs: number }> {
  const body = factor.kind === "totp"
    ? { code: factor.code }
    : { email: factor.email, password: factor.password };
  const result = await boundOperation("step_up", body, signal, keyId);
  const data = object(result.value);
  if (
    result.status !== 200
    || typeof data.step_up_verified_at !== "string"
    || typeof data.max_age_secs !== "number"
  ) {
    return invalidResponse();
  }
  return { verifiedAt: data.step_up_verified_at, maxAgeSecs: data.max_age_secs };
}

export async function browserWorkTest(keyId: string, testId: string, signal: AbortSignal) {
  const result = await boundResourceRequest(keyId, workTestPath, "POST", { test_id: testId }, signal);
  if (result.status !== 200) return invalidResponse();
  return parseProviderUrl(result.value);
}

// Hive uses strong validators and can return empty error responses before JSON dispatch.
export async function browserWorkRequest(keyId: string, path: string, signal: AbortSignal,
  change?: { id: string; version: number; body: Record<string, string | number> }) {
  if (!/^\/hive\/api\/organizations\/[a-f0-9-]{36}\/work-connections(?:\/[a-z0-9-]+)*$/.test(path)) {
    return invalidResponse();
  }
  return hiveRequest(keyId, path, signal, change?.body, 10_000, 16_384, change);
}

export async function browserDirectoryRequest(keyId: string, organization: string, signal: AbortSignal, body?: unknown) {
  if (!uuid.test(organization) || organization === "00000000-0000-0000-0000-000000000000") return invalidResponse();
  const path = `/hive/api/organizations/${organization}/directory-provisioning`;
  // Sealed reads have a 30-second source deadline. The bounded report may
  // contain 4096 group labels plus rules, independently of login responses.
  return hiveRequest(keyId, path, signal, body, 50_000, 6 * 1024 * 1024);
}

/** Only public organization creation and the bounded administration report. */
export async function browserProtectionRequest(
  keyId: string, organization: string | null, signal: AbortSignal, body?: unknown,
) {
  const root = "/hive/api/organizations";
  if (organization === null) {
    if (body === undefined) return invalidResponse();
    return hiveRequest(keyId, root, signal, body, 15_000, 16_384);
  }
  if (!uuid.test(organization) || organization !== organization.toLowerCase()
      || organization === "00000000-0000-0000-0000-000000000000") return invalidResponse();
  return hiveRequest(keyId, `${root}/${organization}/protection`, signal, body, 45_000, 128 * 1024);
}

const UUID_SEG = "[a-f0-9-]{36}";
const LIFECYCLE_ALLOWED_PATHS: readonly RegExp[] = [
  /^\/iam\/api\/me\/lifecycle$/,
  /^\/iam\/api\/me\/lifecycle\/(?:responsibilities|suspend|deletion)$/,
  /^\/hive\/api\/me\/(?:responsibilities|succession-transfers)$/,
  new RegExp(`^/hive/api/organizations/${UUID_SEG}/(?:archive|unarchive|succession-transfers)$`),
  new RegExp(`^/hive/api/organizations/${UUID_SEG}/succession-transfers/${UUID_SEG}/cancel$`),
  new RegExp(`^/hive/api/succession-transfers/${UUID_SEG}/(?:accept|decline)$`),
  /^\/manifesto\/api\/me\/(?:responsibilities|succession-transfers)$/,
  /^\/manifesto\/api\/projects\/succession-transfers\/bulk$/,
  new RegExp(`^/manifesto/api/projects/${UUID_SEG}/(?:archive|unarchive|succession-transfers|contributions)$`),
  new RegExp(`^/manifesto/api/projects/${UUID_SEG}/succession-transfers/${UUID_SEG}/cancel$`),
  new RegExp(`^/manifesto/api/projects/${UUID_SEG}/contributions/${UUID_SEG}/incorporate$`),
  new RegExp(`^/manifesto/api/organizations/${UUID_SEG}/(?:archived-projects|projects/unarchive)$`),
  new RegExp(`^/manifesto/api/succession-transfers/${UUID_SEG}/(?:accept|decline)$`),
];

function isLifecycleAllowedPath(path: string): boolean {
  return LIFECYCLE_ALLOWED_PATHS.some((pattern) => pattern.test(path));
}

/** DPoP-bound request helper for account lifecycle, archival, transfers, and contributions with transparent step-up replay. */
export async function browserLifecycleRequest(
  keyId: string,
  path: string,
  method: "GET" | "POST",
  signal: AbortSignal,
  body?: unknown,
): Promise<{ status: number; value: unknown }> {
  if (!isLifecycleAllowedPath(path)) return invalidResponse();
  const runOnce = () => withDeadline(signal, 20_000, async (deadline) => {
    const serializedBody = method === "POST" ? JSON.stringify(body ?? {}) : undefined;
    const proof = await resourceProof(keyId, path, method, deadline, serializedBody);
    const response = await fetch(path, {
      method,
      signal: deadline,
      mode: "same-origin",
      credentials: "same-origin",
      referrerPolicy: "strict-origin",
      cache: "no-store",
      redirect: "error",
      headers: {
        Accept: "application/json",
        DPoP: proof,
        ...(serializedBody === undefined ? {} : { "Content-Type": "application/json" }),
      },
      ...(serializedBody === undefined ? {} : { body: serializedBody }),
    });
    let value: unknown;
    const isJson = response.headers.get("content-type")?.toLowerCase().includes("application/json");
    if (isJson) {
      try {
        value = JSON.parse(await boundedResponseText(response, 128 * 1024)) as unknown;
      } catch {
        value = undefined;
      }
    }
    deadline.throwIfAborted();
    if (method === "POST" && response.status === 403) {
      const stepUp = parseStepUpRequired(403, value);
      if (stepUp) return { status: 403, value: stepUp };
    }
    return { status: response.status, value };
  });
  if (method === "GET") return runOnce();
  const outcome = await executeWithStepUpReplay(
    async () => {
      const result = await runOnce();
      return { status: result.status, body: result.value, value: result };
    },
    (info) => requestRegisteredStepUp({ challenge: info, keyId, signal }),
  );
  const finalResult = outcome.value ?? { status: outcome.status, value: outcome.body };
  if (
    finalResult.status === 200
    && (path === "/iam/api/me/lifecycle/suspend" || path === "/iam/api/me/lifecycle/deletion")
  ) {
    updateSessionHint(keyId, false);
    try { await forgetBrowserBinding(keyId); } catch { /* IAM session revocation is already confirmed. */ }
  }
  return finalResult;
}

async function hiveRequest(
  keyId: string, path: string, signal: AbortSignal, body: unknown, timeoutMs: number, limit: number,
  change?: { id: string; version: number },
) {
  const runOnce = () => withDeadline(signal, timeoutMs, async (deadline) => {
    const method = body === undefined ? "GET" : "POST";
    const serializedBody = body === undefined ? undefined : JSON.stringify(body);
    const proof = await resourceProof(keyId, path, method, deadline, serializedBody);
    const response = await fetch(path, {
      method, signal: deadline, mode: "same-origin", credentials: "same-origin",
      referrerPolicy: "strict-origin", cache: "no-store", redirect: "error",
      headers: {
        Accept: "application/json", DPoP: proof,
        ...(serializedBody === undefined ? {} : { "Content-Type": "application/json" }),
        ...(change ? { "Idempotency-Key": change.id } : {}),
        ...(change?.version ? { "If-Match": `"${String(change.version)}"` } : {}),
      },
      ...(serializedBody === undefined ? {} : { body: serializedBody }),
    });
    let value: unknown;
    if (response.ok) {
      if (!response.headers.get("content-type")?.toLowerCase().includes("application/json")
        || !/\bno-store\b/i.test(response.headers.get("cache-control") ?? "")) return invalidResponse();
      value = JSON.parse(await boundedResponseText(response, limit)) as unknown;
    } else if (
      method === "POST"
      && response.status === 403
      && response.headers.get("content-type")?.toLowerCase().includes("application/json")
    ) {
      try {
        const parsed = JSON.parse(await boundedResponseText(response, 4_096)) as unknown;
        const stepUp = parseStepUpRequired(403, parsed);
        if (stepUp) {
          deadline.throwIfAborted();
          return { status: 403, etag: null, value: stepUp };
        }
      } catch {
        // Non-JSON or unrelated 403 falls through to the standard Hive status handling.
      }
    }
    deadline.throwIfAborted();
    return { status: response.status, etag: response.headers.get("etag"), value };
  });
  if (body === undefined) {
    return runOnce();
  }
  const outcome = await executeWithStepUpReplay(
    async () => {
      const result = await runOnce();
      return { status: result.status, body: result.value, value: result };
    },
    (info) => requestRegisteredStepUp({ challenge: info, keyId, signal }),
  );
  return outcome.value ?? { status: outcome.status, etag: null, value: outcome.body };
}

/** Fresh exact resource admission, pinned to the displayed account's proof key. */
export async function browserPatchProfile(
  account: VerifiedBrowserAccount,
  changes: BrowserProfilePatch,
  signal: AbortSignal,
): Promise<VerifiedBrowserAccount> {
  // Copy the explicit allowlist only; absent and null have different meanings.
  const patch: BrowserProfilePatch = {
    ...(changes.username !== undefined && changes.username !== account.username ? { username: changes.username } : {}),
    ...(changes.avatar_url !== undefined && changes.avatar_url !== account.avatar_url ? { avatar_url: changes.avatar_url } : {}),
  };
  if (Object.keys(patch).length === 0) return account;
  const result = await boundResourceRequest(account.bindingKeyId, profilePath, "PATCH", patch, signal);
  if (result.status !== 200 || !safeUser(result.value) || result.value.id !== account.id) return invalidResponse();
  const { id, username, email, avatar_url } = result.value;
  return { ...account, id, username, email, avatar_url };
}

export async function browserChangePassword(keyId: string, current: string, next: string, signal: AbortSignal): Promise<void> {
  const result = await boundResourceRequest(keyId, passwordChangePath, "POST", {
    current_password: current, new_password: next,
  }, signal);
  if (result.status !== 200 || typeof object(result.value).message !== "string") return invalidResponse();
}

export interface SavedAddress {
  id: string;
  email: string;
  isPrimary: boolean;
  verified: boolean;
}

const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i;

export async function savedAddresses(keyId: string, signal: AbortSignal): Promise<SavedAddress[]> {
  const { status, value } = await boundResourceRequest(keyId, addressesPath, "GET", undefined, signal);
  if (status !== 200 || !Array.isArray(value)) return invalidResponse();
  const seen = new Set<string>();
  return value.map((entry: unknown) => {
    const row = object(entry);
    if (typeof row.id !== "string" || !uuid.test(row.id) || seen.has(row.id)
      || typeof row.email !== "string" || !row.email.trim() || row.email.length > 320
      || typeof row.is_primary !== "boolean" || typeof row.is_verified !== "boolean") return invalidResponse();
    seen.add(row.id);
    return { id: row.id, email: row.email, isPrimary: row.is_primary, verified: row.is_verified };
  });
}

export async function requestAddressLink(keyId: string, id: string, signal: AbortSignal) {
  if (!uuid.test(id)) return invalidResponse();
  const result = await boundResourceRequest(keyId, requestAddressPath, "POST", { address_id: id }, signal);
  if (result.status !== 202) return invalidResponse();
}

export async function confirmAddressLink(keyId: string, token: string, signal: AbortSignal) {
  if (!publicIdentifier.test(token)) return invalidResponse();
  const result = await boundResourceRequest(keyId, confirmAddressPath, "POST", { token }, signal);
  if (result.status !== 204) return invalidResponse();
}

export interface BrowserTotpStatus {
  enabled: boolean;
  enrollmentAvailable: boolean;
}

export interface BrowserTotpEnrollment {
  id: string;
  uri: string;
  key: string;
  issuer: string;
}

export async function browserTotpStatus(keyId: string, signal: AbortSignal): Promise<BrowserTotpStatus> {
  const result = await boundResourceRequest(keyId, totpPath, "GET", undefined, signal);
  const { enabled, enrollment_available } = object(result.value);
  if (result.status !== 200 || typeof enabled !== "boolean" || typeof enrollment_available !== "boolean"
    || (enabled && enrollment_available)) return invalidResponse();
  return { enabled, enrollmentAvailable: enrollment_available };
}

export async function browserBeginTotp(keyId: string, signal: AbortSignal): Promise<BrowserTotpEnrollment> {
  const result = await boundResourceRequest(keyId, totpEnrollmentPath, "POST", {}, signal);
  return parseEnrollment(result);
}

function parseEnrollment(result: { status: number; value: unknown }): BrowserTotpEnrollment {
  const { enrollment_id, otpauth_uri } = object(result.value);
  if (result.status !== 201 || typeof enrollment_id !== "string" || !uuid.test(enrollment_id)
    || typeof otpauth_uri !== "string" || /\s/.test(otpauth_uri)) return invalidResponse();
  let uri: URL;
  try { uri = new URL(otpauth_uri); } catch { return invalidResponse(); }
  const params = uri.searchParams;
  const key = params.get("secret");
  const issuer = params.get("issuer");
  if (uri.protocol !== "otpauth:" || uri.host !== "totp" || uri.username || uri.password || uri.hash
    || !/^\/[^/]+$/.test(uri.pathname) || params.size !== 5 || !key || !/^[A-Z2-7]{32}$/.test(key)
    || !issuer || !/^[A-Za-z0-9 ._-]{1,64}$/.test(issuer)
    || params.get("algorithm") !== "SHA1" || params.get("digits") !== "6" || params.get("period") !== "30") {
    return invalidResponse();
  }
  return { id: enrollment_id, uri: otpauth_uri, key, issuer };
}

export async function browserConfirmTotp(
  keyId: string, enrollment: BrowserTotpEnrollment, password: string, code: string, signal: AbortSignal,
): Promise<string> {
  const result = await boundResourceRequest(keyId, `${totpEnrollmentPath}/confirm`, "POST", {
    enrollment_id: enrollment.id, current_password: password, code,
  }, signal);
  return recoveryCode(result);
}

function recoveryCode(result: { status: number; value: unknown }): string {
  const code = object(result.value).recovery_code;
  if (result.status !== 200 || typeof code !== "string" || !publicIdentifier.test(code)) return invalidResponse();
  return code;
}

export async function requestReplacement(keyId: string, signal: AbortSignal): Promise<string> {
  const result = await boundOperation("authenticator", { action: "request" }, signal, keyId);
  const id = object(result.value).request_id;
  if (result.status !== 201 || typeof id !== "string" || !uuid.test(id)) return invalidResponse();
  return id;
}

export type AppChange = { kind: "replace"; keyId: string; requestId: string }
  | { kind: "recover"; source?: SignInSource; keyId?: string | undefined };

function appOperation(change: AppChange, body: Record<string, string>, signal: AbortSignal) {
  if (change.kind === "replace") return boundOperation("authenticator", body, signal, change.keyId);
  return change.source === "enterprise"
    ? continueWorkLogin("mfa", body, signal, change.keyId)
    : boundOperation("mfa", body, signal);
}

export async function prepareApp(change: AppChange, recovery: string, signal: AbortSignal) {
  const result = await appOperation(change, change.kind === "replace"
    ? { action: "begin", request_id: change.requestId }
    : { action: "recover", recovery_code: recovery }, signal);
  return parseEnrollment(result);
}

export async function confirmApp(change: AppChange, id: string, code: string, signal: AbortSignal) {
  const result = await appOperation(change, { action: "confirm", enrollment_id: id, code }, signal);
  const recovery = recoveryCode(result);
  if (change.kind === "recover" && change.source === "enterprise") clearWorkLogin(result.keyId);
  return recovery;
}

export async function cancelApp(change: AppChange, id: string, signal: AbortSignal) {
  const result = await appOperation(change, { action: "cancel", enrollment_id: id }, signal);
  if (result.status !== 200 || object(result.value).state !== "cancelled") return invalidResponse();
}

export async function browserCancelTotp(keyId: string, enrollmentId: string, signal: AbortSignal): Promise<void> {
  const result = await boundResourceRequest(keyId, `${totpEnrollmentPath}/${enrollmentId}`, "DELETE", {}, signal);
  if (result.status !== 204) return invalidResponse();
}

export function passwordChangeError(error: unknown): {
  message: string;
  field?: "current" | "next";
  preserveInputs?: boolean;
} {
  if (error instanceof BrowserSignInError) {
    if (invalidNewPasswordCodes.has(error.code)) {
      return { message: "Le nouveau mot de passe ne respecte pas les critères indiqués.", field: "next" };
    }
    switch (error.code) {
      case "incorrect_current_password": return { message: "Le mot de passe actuel est incorrect.", field: "current" };
      case "empty_string": return { message: "Saisis ton mot de passe actuel.", field: "current" };
      case "validation_failed":
      case "validation_error": return { message: "Le nouveau mot de passe ne respecte pas les critères indiqués.", field: "next" };
      case "step_up_cancelled": return {
        message: "Vérification annulée. Tes champs ont été conservés.",
        preserveInputs: true,
      };
      case "step_up_required": return {
        message: "Une vérification récente est requise pour enregistrer ce changement.",
        preserveInputs: true,
      };
      case "session_changed":
      case "session_unavailable": return { message: "La session n’est plus disponible. Reconnecte-toi puis réessaie." };
      case "too_many_attempts": return { message: "Trop de tentatives. Patiente un instant avant de réessayer." };
    }
  }
  return { message: "La modification n’a pas pu être confirmée." };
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
