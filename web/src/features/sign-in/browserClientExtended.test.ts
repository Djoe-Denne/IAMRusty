// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  browserAccount, browserBeginTotp, browserCancelTotp, browserChangePassword, browserConfirmTotp,
  browserLifecycleRequest, browserLogout, browserPatchProfile, browserProtectionRequest, browserRenew, browserSignup, browserStepUp,
  browserTotpStatus, browserWorkConnections,
  browserWorkRequest, browserWorkTest, cancelApp, cancelWorkLink, cancelWorkSignup, confirmAddressLink,
  confirmApp, confirmGithubLink, confirmProviderSignup, confirmWorkLink, consumeRecommendation,
  hasReplacementSessionHint, hasRecommendation, hasSessionHint, passwordChangeError, prepareApp,
  previewWorkLink, readGithubLink, readProviderSignup, requestAddressLink, requestReplacement,
  resendVerification, savedAddresses, sessionHintKey, signInError, startGithubLink, startGithubSignup,
  startWorkLink, startWorkSignup, BrowserSignInError,
} from "./browserClient";
import * as browserKey from "./browserKey";
import { STEP_UP_REQUIRED_CODE } from "./dpopPayload";
import { registerStepUpHandler } from "./stepUpCoordinator";

const KEY_ID = "K".repeat(43);
const OTHER_KEY = "O".repeat(43);
const NONCE_PENDING = "P".repeat(43);
const NONCE_SESSION = `${"S".repeat(97)}A`;
const USER_ID = "11111111-2222-4333-8444-555555555555";
const CONN_ID = "22222222-3333-4444-8555-666666666666";
const ATTEMPT_ID = "33333333-4444-4555-8666-777777777777";
const ENROLL_ID = "44444444-5555-4666-8777-888888888888";
const ADDR_ID = "55555555-6666-4777-8888-999999999999";
const ORG_ID = "66666666-7777-4888-8999-aaaaaaaaaaaa";
const ENTRY = "E".repeat(43);
const REC_CODE = "R".repeat(43);
const OTPAUTH = "otpauth://totp/oodhive:alice?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=oodhive&algorithm=SHA1&digits=6&period=30";

let cachedBinding: browserKey.BrowserBinding | undefined;
async function testBinding(): Promise<browserKey.BrowserBinding> {
  if (cachedBinding) return cachedBinding;
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
  const publicJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
  cachedBinding = { pair, publicJwk, keyId: KEY_ID };
  return cachedBinding;
}

function jsonResp(status: number, body: unknown, extraHeaders: Record<string, string> = {}) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...extraHeaders },
  });
}

function challengeResp(established: boolean, keyId = KEY_ID) {
  return jsonResp(200, {
    nonce: established ? NONCE_SESSION : NONCE_PENDING,
    key_id: keyId,
    expires_in: 60,
    server_time: Math.floor(Date.now() / 1000),
  });
}

afterEach(() => {
  window.localStorage.clear();
  window.sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("browserClient session hints and error mappers", () => {
  it("checks session hints, replacement hints, passwordChangeError, and signInError", () => {
    expect(hasSessionHint()).toBe(false);
    window.localStorage.setItem(sessionHintKey, KEY_ID);
    expect(hasSessionHint()).toBe(true);
    expect(hasReplacementSessionHint(KEY_ID)).toBe(false);
    expect(hasReplacementSessionHint(OTHER_KEY)).toBe(true);

    const getItemSpy = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("blocked"); });
    expect(hasSessionHint()).toBe(true);
    expect(hasReplacementSessionHint(KEY_ID)).toBe(false);
    getItemSpy.mockRestore();

    expect(passwordChangeError(new BrowserSignInError("password_too_short")).field).toBe("next");
    expect(passwordChangeError(new BrowserSignInError("incorrect_current_password")).field).toBe("current");
    expect(passwordChangeError(new BrowserSignInError("empty_string")).field).toBe("current");
    expect(passwordChangeError(new BrowserSignInError("validation_failed")).field).toBe("next");
    expect(passwordChangeError(new BrowserSignInError("step_up_cancelled")).preserveInputs).toBe(true);
    expect(passwordChangeError(new BrowserSignInError("step_up_required")).preserveInputs).toBe(true);
    expect(passwordChangeError(new BrowserSignInError("session_unavailable")).message).toContain("session");
    expect(passwordChangeError(new BrowserSignInError("too_many_attempts")).message).toContain("tentatives");
    expect(passwordChangeError(new Error("other")).message).toContain("confirmée");

    expect(signInError(new browserKey.BindingUnavailable())).toBe("secure-session-unavailable");
    expect(signInError(new BrowserSignInError("invalid_code"))).toBe("rejected");
    expect(signInError(new Error("boom"))).toBe("unavailable");
    expect(hasRecommendation(KEY_ID)).toBe(false);
    consumeRecommendation(KEY_ID);
  });
});

describe("browserClient bound endpoints", () => {
  it("binds organization operations to the reviewed account and exact target, refusing cacheable responses", async () => {
    vi.spyOn(browserKey, "browserBinding").mockResolvedValue(await testBinding());
    const fetch = vi.spyOn(globalThis, "fetch");
    const signal = new AbortController().signal;
    for (const id of [null, ORG_ID.toUpperCase(), "00000000-0000-0000-0000-000000000000", `${ORG_ID}?q`, "../admin"]) {
      await expect(browserProtectionRequest(KEY_ID, id, signal)).rejects.toMatchObject({ code: "invalid_response" });
    }
    expect(fetch).not.toHaveBeenCalled();
    const root = "/hive/api/organizations";
    const path = `${root}/${ORG_ID}/protection`;
    for (const [id, method, target, body] of [
      [null, "POST", root, { name: "Synthetic", slug: "example", protection: { mode: "shared", intent: ATTEMPT_ID } }],
      [ORG_ID, "GET", path, undefined],
      [ORG_ID, "POST", path, { action: "restore", generation: 3 }],
    ] as const) {
      fetch.mockClear().mockResolvedValueOnce(challengeResp(true)).mockResolvedValueOnce(jsonResp(200, { ok: true }));
      await expect(browserProtectionRequest(KEY_ID, id, signal, body)).resolves.toMatchObject({ status: 200 });
      expect(fetch).toHaveBeenCalledTimes(2);
      expect(fetch.mock.calls[0]?.[1]?.body).toBe(JSON.stringify({ operation: "request", method, target }));
      expect(fetch.mock.calls[1]?.[0]).toBe(target);
      const options = fetch.mock.calls[1]?.[1];
      expect(options).toMatchObject({ method, credentials: "same-origin", redirect: "error", cache: "no-store" });
      expect(options?.body).toBe(JSON.stringify(body));
      const headers = new Headers(options?.headers);
      expect(headers.get("DPoP")).toBeTruthy();
      expect(headers.has("Authorization")).toBe(false);
    }
    fetch.mockResolvedValueOnce(challengeResp(true)).mockResolvedValueOnce(jsonResp(200, {}, { "cache-control": "public" }));
    await expect(browserProtectionRequest(KEY_ID, ORG_ID, signal)).rejects.toMatchObject({ code: "invalid_response" });
    fetch.mockClear().mockResolvedValueOnce(challengeResp(true, "L".repeat(43)));
    await expect(browserProtectionRequest(KEY_ID, ORG_ID, signal, { action: "withdraw", generation: 1 }))
      .rejects.toMatchObject({ code: "session_changed" });
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("covers signup, provider signup, GitHub/work links, resend, account, profile, password, addresses, TOTP, app change, work admin, renew, and logout", async () => {
    const binding = await testBinding();
    vi.spyOn(browserKey, "newBrowserBinding").mockResolvedValue(binding);
    vi.spyOn(browserKey, "browserBinding").mockResolvedValue(binding);
    vi.spyOn(browserKey, "forgetBrowserBinding").mockResolvedValue(undefined);
    const signal = new AbortController().signal;

    const mockPair = (established: boolean, response: Response) => {
      vi.spyOn(globalThis, "fetch")
        .mockResolvedValueOnce(challengeResp(established))
        .mockResolvedValueOnce(response);
    };

    // browserWorkConnections
    expect(await browserWorkConnections("short", signal)).toEqual([]);
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(jsonResp(200, {
      connections: [{ connection_id: CONN_ID, label: "Orion", signup_available: true }],
    }));
    expect(await browserWorkConnections(ENTRY, signal)).toEqual([{ connection_id: CONN_ID, label: "Orion", signup_available: true }]);

    // browserSignup
    mockPair(false, jsonResp(202, { state: "username_required" }));
    expect(await browserSignup("signup", { email: "a@example.test", password: "Password1!" }, signal)).toEqual({
      kind: "username_required", bindingKeyId: KEY_ID,
    });
    await expect(browserSignup("signup_complete", { username: "a" }, signal)).rejects.toThrow(BrowserSignInError);
    mockPair(false, jsonResp(202, { state: "verification_required" }));
    expect(await browserSignup("signup_complete", { username: "alice" }, signal, KEY_ID)).toEqual({
      kind: "verification_required", bindingKeyId: KEY_ID,
    });

    // GitHub & Work signup start/read/confirm/cancel
    mockPair(false, jsonResp(200, { authorization_url: "https://idp.example.test/gh" }));
    expect(await startGithubSignup(signal)).toBe("https://idp.example.test/gh");
    mockPair(false, jsonResp(200, { authorization_url: "https://idp.example.test/work" }));
    expect(await startWorkSignup(ENTRY, CONN_ID, "/", signal)).toEqual({
      authorizationUrl: "https://idp.example.test/work", bindingKeyId: KEY_ID,
    });
    mockPair(false, new Response(null, { status: 204 }));
    await cancelWorkSignup(signal, KEY_ID);
    mockPair(false, jsonResp(200, { state: "signup_required", username_suggestion: "alice", email: "a@example.test", email_required: false }));
    expect(await readProviderSignup(signal)).toEqual({ username: "alice", email: "a@example.test", bindingKeyId: KEY_ID });
    mockPair(false, jsonResp(200, { state: "signup_required", username_suggestion: null, email: null, email_required: true }));
    expect(await readProviderSignup(signal, KEY_ID)).toEqual({ username: "", email: null, bindingKeyId: KEY_ID });
    mockPair(false, jsonResp(200, { state: "authenticated", return_to: "/", user: { id: USER_ID, username: "alice", email: null, avatar_url: null } }));
    expect(await confirmProviderSignup({ username: "alice" }, signal, KEY_ID, false)).toEqual({
      kind: "authenticated", userId: USER_ID, returnTo: "/",
    });

    // GitHub & Work link flows
    mockPair(true, jsonResp(200, { authorization_url: "https://idp.example.test/link" }));
    expect(await startGithubLink(signal, KEY_ID)).toBe("https://idp.example.test/link");
    mockPair(true, jsonResp(200, { state: "link_confirmation_required", provider: "github", provider_login: "octo", email: null }));
    expect(await readGithubLink(signal, KEY_ID)).toEqual({ login: "octo", email: null });
    mockPair(true, jsonResp(200, { state: "linked", provider: "github" }));
    await confirmGithubLink(signal, KEY_ID);

    mockPair(true, jsonResp(200, { authorization_url: "https://idp.example.test/wlink" }));
    expect(await startWorkLink(ENTRY, CONN_ID, signal, KEY_ID)).toBe("https://idp.example.test/wlink");
    mockPair(true, jsonResp(200, { state: "link_confirmation_required", attempt_id: ATTEMPT_ID, connection_id: CONN_ID, label: "Orion" }));
    const preview = await previewWorkLink(signal, KEY_ID);
    expect(preview).toEqual({ attemptId: ATTEMPT_ID, connection: CONN_ID, label: "Orion" });
    mockPair(true, new Response(null, { status: 204 }));
    await cancelWorkLink(ATTEMPT_ID, signal, KEY_ID);
    mockPair(true, jsonResp(200, { state: "linked", connection_id: CONN_ID }));
    await confirmWorkLink(preview, signal, KEY_ID);

    // resendVerification & browserAccount
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(jsonResp(200, { message: "sent" }));
    await resendVerification("a@example.test", signal);
    mockPair(true, jsonResp(200, { id: USER_ID, username: "alice", email: "a@example.test", avatar_url: null, github_linked: true }));
    const account = await browserAccount(signal);
    expect(account).toEqual({ id: USER_ID, username: "alice", email: "a@example.test", avatar_url: null, github_linked: true, bindingKeyId: KEY_ID });

    // Work admin test & request
    mockPair(true, jsonResp(200, { authorization_url: "https://idp.example.test/test" }));
    expect(await browserWorkTest(KEY_ID, ATTEMPT_ID, signal)).toBe("https://idp.example.test/test");
    await expect(browserWorkRequest(KEY_ID, "/bad/path", signal)).rejects.toThrow(BrowserSignInError);
    mockPair(true, jsonResp(200, { connections: [] }, { etag: '"1"' }));
    expect(await browserWorkRequest(KEY_ID, `/hive/api/organizations/${ORG_ID}/work-connections`, signal)).toEqual({
      status: 200, etag: '"1"', value: { connections: [] },
    });
    mockPair(true, new Response(null, { status: 409 }));
    expect(await browserWorkRequest(KEY_ID, `/hive/api/organizations/${ORG_ID}/work-connections/${CONN_ID}/enable`, signal, {
      id: ATTEMPT_ID, version: 1, body: { revision: 1 },
    })).toEqual({ status: 409, etag: null, value: undefined });

    // Profile patch & password change
    expect(await browserPatchProfile(account, { username: "alice" }, signal)).toBe(account);
    mockPair(true, jsonResp(200, { id: USER_ID, username: "alice2", email: "a@example.test", avatar_url: null }));
    expect((await browserPatchProfile(account, { username: "alice2" }, signal)).username).toBe("alice2");
    mockPair(true, jsonResp(200, { message: "changed" }));
    await browserChangePassword(KEY_ID, "Old12345!", "New12345!", signal);

    // Addresses
    mockPair(true, jsonResp(200, [{ id: ADDR_ID, email: "a@example.test", is_primary: true, is_verified: false }]));
    expect(await savedAddresses(KEY_ID, signal)).toEqual([{ id: ADDR_ID, email: "a@example.test", isPrimary: true, verified: false }]);
    await expect(requestAddressLink(KEY_ID, "bad", signal)).rejects.toThrow(BrowserSignInError);
    mockPair(true, new Response(null, { status: 202 }));
    await requestAddressLink(KEY_ID, ADDR_ID, signal);
    await expect(confirmAddressLink(KEY_ID, "bad", signal)).rejects.toThrow(BrowserSignInError);
    mockPair(true, new Response(null, { status: 204 }));
    await confirmAddressLink(KEY_ID, ENTRY, signal);

    // TOTP & authenticator change
    mockPair(true, jsonResp(200, { enabled: false, enrollment_available: true }));
    expect(await browserTotpStatus(KEY_ID, signal)).toEqual({ enabled: false, enrollmentAvailable: true });
    mockPair(true, jsonResp(201, { enrollment_id: ENROLL_ID, otpauth_uri: OTPAUTH }));
    const enroll = await browserBeginTotp(KEY_ID, signal);
    expect(enroll.id).toBe(ENROLL_ID);
    mockPair(true, jsonResp(200, { recovery_code: REC_CODE }));
    expect(await browserConfirmTotp(KEY_ID, enroll, "Pass1234!", "123456", signal)).toBe(REC_CODE);
    mockPair(true, new Response(null, { status: 204 }));
    await browserCancelTotp(KEY_ID, ENROLL_ID, signal);

    mockPair(true, jsonResp(201, { request_id: ATTEMPT_ID }));
    expect(await requestReplacement(KEY_ID, signal)).toBe(ATTEMPT_ID);
    const replaceChange = { kind: "replace" as const, keyId: KEY_ID, requestId: ATTEMPT_ID };
    mockPair(true, jsonResp(201, { enrollment_id: ENROLL_ID, otpauth_uri: OTPAUTH }));
    expect((await prepareApp(replaceChange, "", signal)).id).toBe(ENROLL_ID);
    mockPair(true, jsonResp(200, { recovery_code: REC_CODE }));
    expect(await confirmApp(replaceChange, ENROLL_ID, "123456", signal)).toBe(REC_CODE);
    mockPair(true, jsonResp(200, { state: "cancelled" }));
    await cancelApp(replaceChange, ENROLL_ID, signal);

    // Renew & Logout
    mockPair(true, new Response(null, { status: 204 }));
    await browserRenew(KEY_ID, signal);
    mockPair(true, new Response(null, { status: 204 }));
    await browserLogout(KEY_ID, signal);
  });

  it("handles browserStepUp password/invalid responses, non-step-up 403 mutations, and Hive step-up replay", async () => {
    vi.spyOn(browserKey, "browserBinding").mockResolvedValue(await testBinding());
    const fetch = vi.spyOn(globalThis, "fetch");
    const signal = new AbortController().signal;

    // browserStepUp with password factor and invalid response rejection.
    fetch.mockResolvedValueOnce(challengeResp(true))
      .mockResolvedValueOnce(jsonResp(200, { step_up_verified_at: "2026-12-28T00:00:00Z", max_age_secs: 300 }));
    await expect(browserStepUp(KEY_ID, { kind: "password", email: "a@example.test", password: "Pass1!" }, signal))
      .resolves.toEqual({ verifiedAt: "2026-12-28T00:00:00Z", maxAgeSecs: 300 });
    fetch.mockResolvedValueOnce(challengeResp(true)).mockResolvedValueOnce(jsonResp(200, { ok: true }));
    await expect(browserStepUp(KEY_ID, { kind: "totp", code: "123456" }, signal))
      .rejects.toMatchObject({ code: "invalid_response" });

    // Non-step-up 403 JSON and malformed 403 JSON on mutating IAM endpoints fall through cleanly.
    fetch.mockResolvedValueOnce(challengeResp(true))
      .mockResolvedValueOnce(jsonResp(403, { error: { error_code: "forbidden", message: "denied" } }));
    await expect(browserPatchProfile(
      { id: USER_ID, username: "alice", email: "a@example.test", avatar_url: null, github_linked: false, bindingKeyId: KEY_ID },
      { username: "alice2" },
      signal,
    )).rejects.toMatchObject({ code: "profile_forbidden" });

    fetch.mockResolvedValueOnce(challengeResp(true))
      .mockResolvedValueOnce(new Response("{not-json", { status: 403, headers: { "content-type": "application/json" } }));
    await expect(browserChangePassword(KEY_ID, "Old12345!", "New12345!", signal))
      .rejects.toMatchObject({ code: "session_unavailable" });

    // Non-step-up 403 malformed JSON on a non-session-validated mutating endpoint returns invalid_response.
    fetch.mockResolvedValueOnce(challengeResp(true))
      .mockResolvedValueOnce(new Response("{not-json", { status: 403, headers: { "content-type": "application/json" } }));
    await expect(browserWorkTest(KEY_ID, ATTEMPT_ID, signal))
      .rejects.toMatchObject({ code: "invalid_response" });

    // Valid non-step-up 403 JSON on a non-session-validated mutating endpoint surfaces parsed error.
    fetch.mockResolvedValueOnce(challengeResp(true))
      .mockResolvedValueOnce(jsonResp(403, { error: { code: "csrf_rejected", message: "denied" } }));
    await expect(browserWorkTest(KEY_ID, ATTEMPT_ID, signal))
      .rejects.toMatchObject({ code: "csrf_rejected" });

    // Repeated 403 step_up_required after replay fails closed with step_up_required (no loop).
    const unregisterAlways = registerStepUpHandler(() => Promise.resolve(true));
    try {
      fetch.mockResolvedValueOnce(challengeResp(true))
        .mockResolvedValueOnce(jsonResp(403, { error_code: STEP_UP_REQUIRED_CODE, action: "change_primary_email_or_password", max_age_secs: 300 }))
        .mockResolvedValueOnce(challengeResp(true))
        .mockResolvedValueOnce(jsonResp(403, { error_code: STEP_UP_REQUIRED_CODE, action: "change_primary_email_or_password", max_age_secs: 300 }));
      await expect(browserChangePassword(KEY_ID, "Old12345!", "New12345!", signal))
        .rejects.toMatchObject({ code: "step_up_required" });

      // Hive POST 403 step_up_required triggers step-up handler and transparently replays once.
      fetch.mockResolvedValueOnce(challengeResp(true))
        .mockResolvedValueOnce(jsonResp(403, { error_code: STEP_UP_REQUIRED_CODE, action: "organization_custody_change", max_age_secs: 300 }))
        .mockResolvedValueOnce(challengeResp(true))
        .mockResolvedValueOnce(jsonResp(200, { mode: "customer_managed" }));
      await expect(browserProtectionRequest(KEY_ID, ORG_ID, signal, { action: "rotate" }))
        .resolves.toMatchObject({ status: 200, value: { mode: "customer_managed" } });
    } finally {
      unregisterAlways();
    }

    // Hive POST 403 with malformed JSON falls through cleanly without throwing.
    fetch.mockResolvedValueOnce(challengeResp(true))
      .mockResolvedValueOnce(new Response("{bad-json", { status: 403, headers: { "content-type": "application/json" } }));
    await expect(browserProtectionRequest(KEY_ID, ORG_ID, signal, { action: "rotate" }))
      .resolves.toMatchObject({ status: 403, value: undefined });
  });

  it("enforces browserLifecycleRequest allowlist and clears session hint/binding on confirmed suspend", async () => {
    vi.spyOn(browserKey, "browserBinding").mockResolvedValue(await testBinding());
    const forgetSpy = vi.spyOn(browserKey, "forgetBrowserBinding").mockResolvedValue(undefined);
    const fetch = vi.spyOn(globalThis, "fetch");
    const signal = new AbortController().signal;

    // Disallowed path fails closed before any network call.
    await expect(browserLifecycleRequest(KEY_ID, "/iam/api/admin/override", "POST", signal, {}))
      .rejects.toMatchObject({ code: "invalid_response" });
    expect(fetch).not.toHaveBeenCalled();

    // Solo project archive path is allowlisted.
    fetch.mockResolvedValueOnce(challengeResp(true))
      .mockResolvedValueOnce(jsonResp(200, { archived: true }));
    await expect(browserLifecycleRequest(KEY_ID, `/manifesto/api/projects/${ORG_ID}/archive`, "POST", signal, {}))
      .resolves.toMatchObject({ status: 200, value: { archived: true } });

    // Confirmed suspend clears persisted session hint and forgets browser DPoP binding.
    window.localStorage.setItem(sessionHintKey, KEY_ID);
    fetch.mockResolvedValueOnce(challengeResp(true))
      .mockResolvedValueOnce(jsonResp(200, { status: "suspended" }));
    await expect(browserLifecycleRequest(KEY_ID, "/iam/api/me/lifecycle/suspend", "POST", signal, {}))
      .resolves.toMatchObject({ status: 200, value: { status: "suspended" } });
    expect(hasSessionHint()).toBe(false);
    expect(forgetSpy).toHaveBeenCalledWith(KEY_ID);
  });
});
