import { afterEach, describe, expect, it, vi } from "vitest";
import { browserAccount, browserBeginTotp, browserChangePassword, browserLogout, browserRenew, browserSignIn, browserStepUp, normalizeReturnTo, parseChallenge, parseProviderUrl, parseSignInResult, passwordChangeError } from "./browserClient";
import { computePayloadHash, STEP_UP_REQUIRED_CODE } from "./dpopPayload";
import { registerStepUpHandler } from "./stepUpCoordinator";

const mocks = vi.hoisted(() => ({ binding: vi.fn(), create: vi.fn(), discard: vi.fn(), proof: vi.fn() }));
vi.mock("./browserKey", () => ({
  browserBinding: mocks.binding,
  newBrowserBinding: mocks.create,
  forgetBrowserBinding: mocks.discard,
  BindingUnavailable: class extends Error {},
}));
vi.mock("dpop", () => ({ generateProof: mocks.proof }));
afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

const user = { id: "6f31cf47-09e7-4321-9998-f97423cb57bc", username: "example", email: "example@example.invalid", avatar_url: null };

describe("browser sign-in response boundaries", () => {
  it.each(["/", "/status", "/status/", "/account/settings", "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc"])("accepts only actual return routes: %s", (path) => {
    expect(normalizeReturnTo(path)).toBe(path);
    expect(parseSignInResult(200, { state: "authenticated", user, return_to: path }))
      .toEqual({ kind: "authenticated", userId: user.id, returnTo: path });
  });

  it.each([
    "https://evil.invalid", "//evil.invalid", "/\\evil", "/%73tatus", "/status?x=1", "/login", "/iam/api/browser/account", "/status\n",
    "/projects/6F31CF47-09E7-4321-9998-F97423CB57BC", "/projects/%36f31cf47-09e7-4321-9998-f97423cb57bc",
    "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc?x=1", "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc/",
    "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc\n",
  ])(
    "never follows an unsafe server return: %j", (path) => {
      expect(normalizeReturnTo(path)).toBe("/");
      expect(() => parseSignInResult(200, { state: "authenticated", user, return_to: path })).toThrow();
    },
  );

  it("distinguishes a pending factor from authenticated success", () => {
    expect(parseSignInResult(202, { state: "mfa_required", method: "totp" })).toEqual({ kind: "verification" });
    expect(() => parseSignInResult(200, { state: "mfa_required", method: "totp" })).toThrow();
    expect(() => parseSignInResult(202, { state: "authenticated", user, return_to: "/" })).toThrow();
    expect(() => parseSignInResult(200, { state: "authenticated", return_to: "/" })).toThrow();
  });

  it("accepts an already-linked provider account whose primary email is absent", () => {
    expect(parseSignInResult(200, {
      state: "authenticated", user: { ...user, email: null }, return_to: "/",
    })).toEqual({ kind: "authenticated", userId: user.id, returnTo: "/" });
  });

  it.each([undefined, 123, {}, []])("rejects malformed or missing primary email (%j)", (email) => {
    expect(() => parseSignInResult(200, {
      state: "authenticated", user: { ...user, email }, return_to: "/",
    })).toThrow();
  });

  it("checks the exact nonce lifetime and public key identifier", () => {
    const challenge = { nonce: "a".repeat(43), key_id: "b".repeat(43), server_time: 1_798_000_000, expires_in: 60 };
    expect(parseChallenge(challenge).keyId).toBe(challenge.key_id);
    for (const invalid of [{ ...challenge, nonce: "bad" }, { ...challenge, key_id: "" }, { ...challenge, expires_in: 61 }, {}]) {
      expect(() => parseChallenge(invalid)).toThrow();
    }
    const established = { ...challenge, nonce: "a".repeat(97) + "A" };
    expect(parseChallenge(established, true).nonce).toBe(established.nonce);
    expect(() => parseChallenge(challenge, true)).toThrow();
    expect(() => parseChallenge(established)).toThrow();
  });

  it("rejects script, insecure and credential-bearing provider destinations", () => {
    expect(parseProviderUrl({ authorization_url: "https://github.com/login/oauth/authorize?client_id=synthetic" }))
      .toBe("https://github.com/login/oauth/authorize?client_id=synthetic");
    for (const authorization_url of ["javascript:alert(1)", "http://github.com/login", "https://user:pass@github.com/login", "//github.com/login"]) {
      expect(() => parseProviderUrl({ authorization_url })).toThrow();
    }
  });
});

describe("browser proof operation wiring (synthetic binding)", () => {
  const keyId = "b".repeat(43);
  const publicJwk = { kty: "EC", crv: "P-256", x: "synthetic", y: "synthetic" };
  const pair = { privateKey: "synthetic-private-key", publicKey: "synthetic-public-key" };
  const challenge = { nonce: "a".repeat(43), key_id: keyId, server_time: 1_798_000_000, expires_in: 60 };
  const sessionChallenge = { ...challenge, nonce: "a".repeat(97) + "A" };

  function setup() {
    vi.stubGlobal("navigator", { locks: { request: (_: string, _options: LockOptions, run: () => Promise<unknown>) => run() } });
    vi.stubGlobal("window", { location: { origin: "https://oodhive.example" } });
    mocks.binding.mockResolvedValue({ keyId, publicJwk, pair });
    mocks.create.mockResolvedValue({ keyId, publicJwk, pair });
    mocks.proof.mockResolvedValue("synthetic-proof");
    const fetch = vi.fn<typeof globalThis.fetch>();
    vi.stubGlobal("fetch", fetch);
    return fetch;
  }

  it.each([
    "otpauth://totp/oodhive:fixture%40example.invalid?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=oodhive&algorithm=SHA1&digits=6&period=30",
    "otpauth://totp/oodhive:fixture%40example.invalid?period=30&digits=6&algorithm=SHA1&issuer=%6Fodhive&secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP",
    "OTPAUTH://totp/oodhive:fixture%40example.invalid?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=oodhive&algorithm=SHA1&digits=6&period=30",
  ])("TOTP QR: retains the exact validated server provisioning URI: %s", async (uri) => {
    const id = "b7bafc20-01ea-4ecf-941a-000000000001";
    setup()
      .mockResolvedValueOnce(Response.json(sessionChallenge))
      .mockResolvedValueOnce(Response.json({ enrollment_id: id, otpauth_uri: uri }, { status: 201 }));

    await expect(browserBeginTotp(keyId, new AbortController().signal)).resolves.toEqual({
      id,
      key: "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP",
      issuer: "oodhive",
      uri,
    });
  });

  it("TOTP QR: refuses whitespace that URL parsing would otherwise strip", async () => {
    setup()
      .mockResolvedValueOnce(Response.json(sessionChallenge))
      .mockResolvedValueOnce(Response.json({
        enrollment_id: "b7bafc20-01ea-4ecf-941a-000000000001",
        otpauth_uri: "otpauth://totp/oodhive:fixture?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=ood\thive&algorithm=SHA1&digits=6&period=30",
      }, { status: 201 }));

    await expect(browserBeginTotp(keyId, new AbortController().signal))
      .rejects.toMatchObject({ code: "invalid_response" });
  });

  it("binds a fresh proof to the exact operation, URI, method and server nonce without bearer transport", async () => {
    const fetch = setup()
      .mockResolvedValueOnce(Response.json(challenge))
      .mockResolvedValueOnce(Response.json({ state: "mfa_required", method: "totp" }, { status: 202 }));
    await expect(browserSignIn("password", { email: "example@example.invalid", password: "synthetic" }, new AbortController().signal))
      .resolves.toEqual({ kind: "verification" });
    expect(mocks.create).toHaveBeenCalledExactlyOnceWith(expect.any(AbortSignal));
    expect(mocks.binding).not.toHaveBeenCalled();
    const expectedHash = await computePayloadHash(
      JSON.stringify({ email: "example@example.invalid", password: "synthetic" }),
    );
    expect(mocks.proof).toHaveBeenCalledExactlyOnceWith(
      pair, "https://oodhive.example/iam/api/browser/password", "POST", challenge.nonce,
      undefined, { payload_hash: expectedHash },
    );
    expect(fetch.mock.calls.map((call) => call[0])).toEqual([
      "/iam/api/browser/challenge", "/iam/api/browser/password",
    ]);
    const options = fetch.mock.calls[1]?.[1];
    expect(options).toMatchObject({
      credentials: "same-origin", cache: "no-store", redirect: "error",
      headers: { DPoP: "synthetic-proof", "Content-Type": "application/json" },
    });
    expect(new Headers(options?.headers).has("Authorization")).toBe(false);
  });

  it("refuses a server key mismatch without signing or sending credentials", async () => {
    const fetch = setup().mockResolvedValue(Response.json({ ...challenge, key_id: "c".repeat(43) }));
    await expect(browserSignIn("password", { email: "example@example.invalid", password: "synthetic" }, new AbortController().signal)).rejects.toThrow();
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(mocks.proof).not.toHaveBeenCalled();
    expect(mocks.binding).not.toHaveBeenCalled();
  });

  it("does not submit a password change for a different account binding", async () => {
    const fetch = setup().mockResolvedValueOnce(Response.json({ ...sessionChallenge, key_id: "c".repeat(43) }));
    await expect(browserChangePassword(keyId, "synthetic-old", "synthetic-new", new AbortController().signal))
      .rejects.toMatchObject({ code: "session_changed" });
    expect(fetch.mock.calls.map((call) => call[0])).toEqual(["/iam/api/browser/session-challenge"]);
    expect(mocks.binding).not.toHaveBeenCalled();
    expect(mocks.proof).not.toHaveBeenCalled();
  });

  it("restores rather than creates a key for completion and never sends return navigation to it", async () => {
    const fetch = setup()
      .mockResolvedValueOnce(Response.json(challenge))
      .mockResolvedValueOnce(Response.json({ state: "authenticated", user, return_to: "/status" }));
    await expect(browserSignIn("complete", {}, new AbortController().signal))
      .resolves.toEqual({ kind: "authenticated", userId: user.id, returnTo: "/status" });
    expect(mocks.binding).toHaveBeenCalledExactlyOnceWith(keyId, expect.any(AbortSignal));
    expect(mocks.create).not.toHaveBeenCalled();
    const body = fetch.mock.calls[0]?.[1]?.body;
    if (typeof body !== "string") throw new Error("Missing JSON request");
    expect(JSON.parse(body)).toEqual({ operation: "complete" });
  });

  it("cancellation during fresh key creation prevents any challenge or visible result", async () => {
    const fetch = setup();
    const controller = new AbortController();
    mocks.create.mockImplementation(() => { controller.abort(); return Promise.resolve({ keyId, publicJwk, pair }); });
    await expect(browserSignIn("password", {}, controller.signal)).rejects.toThrow();
    expect(fetch).not.toHaveBeenCalled();
  });

  it("requests continuation's authoritative key ID before restoring the matching retained signer", async () => {
    const fetch = setup()
      .mockResolvedValueOnce(Response.json({ ...challenge, key_id: "c".repeat(43) }))
      .mockResolvedValueOnce(Response.json({ state: "mfa_required", method: "totp" }, { status: 202 }));
    mocks.binding.mockImplementation((selected: string) => {
      expect(fetch).toHaveBeenCalledTimes(1);
      return Promise.resolve({ keyId: selected, publicJwk, pair });
    });
    await expect(browserSignIn("complete", {}, new AbortController().signal))
      .resolves.toEqual({ kind: "verification" });
    expect(mocks.binding).toHaveBeenCalledExactlyOnceWith("c".repeat(43), expect.any(AbortSignal));
    expect(mocks.create).not.toHaveBeenCalled();
  });

  it("fails closed when the authoritative continuation key cannot be restored", async () => {
    const fetch = setup().mockResolvedValueOnce(Response.json(challenge));
    mocks.binding.mockRejectedValue(new Error("Synthetic missing key"));
    await expect(browserSignIn("mfa", { code: "000000" }, new AbortController().signal)).rejects.toThrow();
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(mocks.create).not.toHaveBeenCalled();
    expect(mocks.proof).not.toHaveBeenCalled();
  });

  it("does not retry or fall back after an operation fails", async () => {
    const fetch = setup()
      .mockResolvedValueOnce(Response.json(challenge))
      .mockResolvedValueOnce(Response.json({ error: { code: "session_unavailable", message: "Unavailable" } }, { status: 401 }));
    await expect(browserSignIn("complete", {}, new AbortController().signal)).rejects.toThrow();
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(mocks.proof).toHaveBeenCalledTimes(1);
  });

  it("preserves provider cancellation as the exact completion error without retry", async () => {
    const fetch = setup()
      .mockResolvedValueOnce(Response.json(challenge))
      .mockResolvedValueOnce(Response.json({ error: { code: "provider_cancelled", message: "Cancelled" } }, { status: 400 }));
    await expect(browserSignIn("complete", {}, new AbortController().signal))
      .rejects.toMatchObject({ code: "provider_cancelled" });
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(mocks.proof).toHaveBeenCalledTimes(1);
  });

  it("uses a fresh account challenge and an exact proof-bound GET with no body or bearer", async () => {
    const fetch = setup()
      .mockResolvedValueOnce(Response.json(sessionChallenge))
      .mockResolvedValueOnce(Response.json({ ...user, email: null, github_linked: true }));
    await expect(browserAccount(new AbortController().signal))
      .resolves.toEqual({ ...user, email: null, github_linked: true, bindingKeyId: keyId });
    expect(mocks.binding).toHaveBeenCalledExactlyOnceWith(keyId, expect.any(AbortSignal));
    expect(mocks.create).not.toHaveBeenCalled();
    expect(mocks.proof).toHaveBeenCalledExactlyOnceWith(
      pair, "https://oodhive.example/iam/api/browser/account", "GET", sessionChallenge.nonce,
    );
    expect(fetch.mock.calls[0]?.[0]).toBe("/iam/api/browser/session-challenge");
    const challengeBody = fetch.mock.calls[0]?.[1]?.body;
    if (typeof challengeBody !== "string") throw new Error("Missing JSON challenge");
    expect(JSON.parse(challengeBody)).toEqual({ operation: "account" });
    expect(fetch.mock.calls[1]?.[0]).toBe("/iam/api/browser/account");
    const options = fetch.mock.calls[1]?.[1];
    expect(options).toMatchObject({
      method: "GET", credentials: "same-origin", cache: "no-store",
      headers: { DPoP: "synthetic-proof" },
    });
    expect(options).not.toHaveProperty("body");
    expect(new Headers(options?.headers).has("Authorization")).toBe(false);
  });

  it("does not submit logout for a replacement session", async () => {
    const fetch = setup().mockResolvedValueOnce(Response.json(sessionChallenge));
    await expect(browserLogout("c".repeat(43), new AbortController().signal))
      .rejects.toMatchObject({ code: "session_changed" });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(mocks.binding).not.toHaveBeenCalled();
    expect(mocks.discard).not.toHaveBeenCalled();
  });

  it("preserves the retained signer when Envoy cannot confirm a session operation", async () => {
    const fetch = setup().mockResolvedValueOnce(new Response(null, { status: 503 }));
    await expect(browserLogout(keyId, new AbortController().signal))
      .rejects.toMatchObject({ code: "authentication_unavailable" });
    expect(fetch.mock.calls.map((call) => call[0])).toEqual(["/iam/api/browser/session-challenge"]);
    expect(mocks.discard).not.toHaveBeenCalled();
    expect(mocks.proof).not.toHaveBeenCalled();
  });

  it("renews only with a fresh established challenge and the exact retained signer", async () => {
    const fetch = setup()
      .mockResolvedValueOnce(Response.json(sessionChallenge))
      .mockResolvedValueOnce(new Response(null, { status: 204 }));
    await expect(browserRenew(keyId, new AbortController().signal)).resolves.toBeUndefined();
    expect(fetch.mock.calls.map((call) => call[0])).toEqual([
      "/iam/api/browser/session-challenge", "/iam/api/browser/renew",
    ]);
    const challenge = fetch.mock.calls[0]?.[1];
    const renewal = fetch.mock.calls[1]?.[1];
    expect(challenge?.body).toBe('{"operation":"renew"}');
    expect(renewal).toMatchObject({
      method: "POST", body: "{}", credentials: "same-origin", signal: challenge?.signal,
      headers: { DPoP: "synthetic-proof" },
    });
    expect(new Headers(renewal?.headers).has("Authorization")).toBe(false);
    expect(mocks.binding).toHaveBeenCalledExactlyOnceWith(keyId, challenge?.signal);
    const emptyObjectHash = await computePayloadHash("{}");
    expect(mocks.proof).toHaveBeenCalledExactlyOnceWith(
      pair, "https://oodhive.example/iam/api/browser/renew", "POST", sessionChallenge.nonce,
      undefined, { payload_hash: emptyObjectHash },
    );
    expect(mocks.create).not.toHaveBeenCalled();
    expect(mocks.discard).not.toHaveBeenCalled();
  });

  it("refuses to renew a replacement session", async () => {
    const fetch = setup().mockResolvedValueOnce(Response.json(sessionChallenge));
    await expect(browserRenew("c".repeat(43), new AbortController().signal))
      .rejects.toMatchObject({ code: "session_changed" });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(mocks.proof).not.toHaveBeenCalled();
    expect(mocks.discard).not.toHaveBeenCalled();
  });

  it.each([200, 202, 401, 503])("does not retry or discard the signer after renewal returns %s", async (status) => {
    const fetch = setup()
      .mockResolvedValueOnce(Response.json(sessionChallenge))
      .mockResolvedValueOnce(new Response(null, { status }));
    await expect(browserRenew(keyId, new AbortController().signal)).rejects.toThrow();
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(mocks.proof).toHaveBeenCalledTimes(1);
    expect(mocks.discard).not.toHaveBeenCalled();
  });

  it("stops reading an oversized response before the stream completes", async () => {
    const canceled = vi.fn();
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new Uint8Array(10_000));
        controller.enqueue(new Uint8Array(7_000));
      },
      cancel: canceled,
    });
    const fetch = setup().mockResolvedValueOnce(new Response(stream, {
      headers: { "Content-Type": "application/json" },
    }));
    await expect(browserAccount(new AbortController().signal))
      .rejects.toMatchObject({ code: "invalid_response" });
    expect(canceled).toHaveBeenCalledOnce();
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it.each([
    { ...user, github_linked: false, email: 123 },
    { ...user, github_linked: false, id: "invalid" },
    { ...user, github_linked: "true" },
    user,
    { state: "authenticated", user },
  ])(
    "rejects invalid protected-account identity (%j)", async (account) => {
      setup()
        .mockResolvedValueOnce(Response.json(sessionChallenge))
        .mockResolvedValueOnce(Response.json(account));
      await expect(browserAccount(new AbortController().signal)).rejects.toThrow();
    },
  );

  it("replays a mutating request once after 403 step_up_required and preserves inputs on cancel", async () => {
    const fetch = setup()
      .mockResolvedValueOnce(Response.json(sessionChallenge))
      .mockResolvedValueOnce(Response.json(
        { error_code: STEP_UP_REQUIRED_CODE, action: "change_primary_email_or_password", max_age_secs: 300 },
        { status: 403 },
      ))
      .mockResolvedValueOnce(Response.json(sessionChallenge))
      .mockResolvedValueOnce(Response.json({ step_up_verified_at: "2026-12-28T00:00:00Z", max_age_secs: 300 }))
      .mockResolvedValueOnce(Response.json(sessionChallenge))
      .mockResolvedValueOnce(Response.json({ message: "Password has been successfully changed" }));

    const unregister = registerStepUpHandler(async (req) => {
      expect(req.challenge.action).toBe("change_primary_email_or_password");
      const verified = await browserStepUp(req.keyId, { kind: "totp", code: "123456" }, req.signal);
      expect(verified.maxAgeSecs).toBe(300);
      return true;
    });
    try {
      await expect(browserChangePassword(keyId, "old-pass", "New-Pass-42!", new AbortController().signal))
        .resolves.toBeUndefined();
    } finally {
      unregister();
    }
    expect(fetch.mock.calls.map((call) => call[0])).toEqual([
      "/iam/api/browser/session-challenge",
      "/iam/api/auth/password/reset-authenticated",
      "/iam/api/browser/session-challenge",
      "/iam/api/browser/step-up",
      "/iam/api/browser/session-challenge",
      "/iam/api/auth/password/reset-authenticated",
    ]);

    const cancelFetch = setup()
      .mockResolvedValueOnce(Response.json(sessionChallenge))
      .mockResolvedValueOnce(Response.json(
        { error_code: STEP_UP_REQUIRED_CODE, action: "change_primary_email_or_password", max_age_secs: 300 },
        { status: 403 },
      ));
    const unregisterCancel = registerStepUpHandler(() => Promise.resolve(false));
    try {
      await expect(browserChangePassword(keyId, "old-pass", "New-Pass-42!", new AbortController().signal))
        .rejects.toMatchObject({ code: "step_up_cancelled" });
    } finally {
      unregisterCancel();
    }
    expect(cancelFetch).toHaveBeenCalledTimes(2);
    expect(passwordChangeError({ code: "unknown" })).not.toHaveProperty("preserveInputs");
  });
});
