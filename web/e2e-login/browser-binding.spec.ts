import { expect, test, type Request as BrowserRequest, type BrowserContext, type Page, type Route, type TestInfo } from "./coverageFixture.ts";
import { calculateThumbprint } from "dpop";
import { profiles } from "./profiles";

// Local response fixtures only: neither real IAM admission nor HTTPS cookies.
// Authentication requests must not be retained in traces or screenshots.
test.use({ trace: "off", screenshot: "off" });

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function publicJwk(value: unknown): value is JsonWebKey {
  return record(value) && value.kty === "EC" && value.crv === "P-256"
    && typeof value.x === "string" && typeof value.y === "string" && !("d" in value);
}

async function assertProof(request: BrowserRequest, publicKey: CryptoKey, nonce: string, method: "POST" | "GET" | "PATCH" | "DELETE") {
  expect("authorization" in request.headers(), "No bearer transport").toBe(false);
  const proof = request.headers().dpop;
  if (!proof) throw new Error("Missing bound proof");
  const parts = proof.split(".");
  const [headerPart, claimsPart, signaturePart] = parts;
  if (parts.length !== 3 || !headerPart || !claimsPart || !signaturePart) throw new Error("Invalid compact proof");
  const header: unknown = JSON.parse(Buffer.from(headerPart, "base64url").toString("utf8"));
  const claims: unknown = JSON.parse(Buffer.from(claimsPart, "base64url").toString("utf8"));
  if (!record(header) || !record(claims) || !publicJwk(header.jwk)) throw new Error("Invalid proof JSON");
  expect(header.alg).toBe("ES256");
  expect(header.typ).toBe("dpop+jwt");
  const headerKey = await crypto.subtle.importKey("jwk", header.jwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
  expect(await calculateThumbprint(headerKey)).toBe(await calculateThumbprint(publicKey));
  expect(claims.nonce === nonce, "The proof uses the current server nonce").toBe(true);
  expect(claims.htm).toBe(method);
  expect(request.method()).toBe(method);
  expect(claims.htu).toBe(request.url());
  expect("ath" in claims).toBe(false);
  expect(await crypto.subtle.verify(
    { name: "ECDSA", hash: "SHA-256" }, publicKey,
    Buffer.from(signaturePart, "base64url"), new TextEncoder().encode(`${headerPart}.${claimsPart}`),
  )).toBe(true);
}

test("binding fixture: distinct password attempts rotate keys and active MFA restores its exact signer", { tag: ["@STORY-010.01"] }, async ({ page }) => {
  let publicKey: CryptoKey | undefined;
  let keyId: string | undefined;
  let nonce = "";
  let operation = "";
  let passwordCount = 0;
  let codeCount = 0;
  const user = { id: "6f31cf47-09e7-4321-9998-f97423cb57bc", username: "fixture", email: "fixture@example.invalid", avatar_url: null };
  let accountReads = 0;
  await page.route(/\/login(?:\?.*)?$/, async (route) => {
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), "referrer-policy": "no-referrer" } });
  });
  await page.route("**/iam/api/browser/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (request.method() === "POST") {
      expect(await request.headerValue("origin")).toBe(new URL(request.url()).origin);
    }
    const body: unknown = request.method() === "GET" ? {} : request.postDataJSON();
    expect(record(body)).toBe(true);
    if (!record(body)) throw new Error("Missing JSON fixture request");
    if (path === "/iam/api/browser/challenge" || path === "/iam/api/browser/session-challenge") {
      expect(["password", "mfa", "account"]).toContain(body.operation);
      const established = body.operation === "account";
      expect(path.endsWith("/session-challenge")).toBe(established);
      if (body.operation === "password") {
        if (!publicJwk(body.public_jwk)) throw new Error("Missing public key");
        const key = await crypto.subtle.importKey("jwk", body.public_jwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
        const thumbprint = await calculateThumbprint(key);
        if (keyId !== undefined) expect(thumbprint === keyId, "A new attempt has a distinct signer").toBe(false);
        keyId = thumbprint;
        publicKey = key;
      } else {
        expect(body).not.toHaveProperty("public_jwk");
      }
      operation = typeof body.operation === "string" ? body.operation : "";
      nonce = Buffer.from(crypto.getRandomValues(new Uint8Array(established ? 73 : 32))).toString("base64url");
      await route.fulfill({ json: { nonce, key_id: keyId, server_time: Math.floor(Date.now() / 1000), expires_in: 60 } });
      return;
    }
    if (!publicKey) throw new Error("Missing bound key");
    await assertProof(request, publicKey, nonce, path.endsWith("/account") ? "GET" : "POST");
    if (path === "/iam/api/browser/password") {
      expect(operation).toBe("password");
      passwordCount += 1;
      await route.fulfill(passwordCount === 1
        ? { status: 401, json: { error: { code: "invalid_credentials", message: "Invalid credentials" } } }
        : { status: 202, json: { state: "mfa_required", method: "totp" } });
    } else if (path === "/iam/api/browser/mfa") {
      expect(operation).toBe("mfa");
      codeCount += 1;
      await route.fulfill(codeCount === 1
        ? { status: 400, json: { error: { code: "invalid_code", message: "Invalid code" } } }
        : { json: { state: "authenticated", return_to: "/status", user } });
    } else if (path === "/iam/api/browser/account") {
      expect(operation).toBe("account");
      expect(codeCount).toBe(2);
      accountReads += 1;
      await route.fulfill(accountReads === 1
        ? { status: 503, json: { error: { code: "authentication_unavailable", message: "Unavailable" } } }
        : { json: { ...user, github_linked: false } });
    } else {
      throw new Error("Unexpected browser operation");
    }
  });
  let releaseStatus = () => {};
  const statusGate = new Promise<void>((resolve) => { releaseStatus = resolve; });
  await page.route("**/iam/.well-known/jwks.json", async (route) => {
    await statusGate;
    await route.fulfill({ json: { keys: [] } });
  });
  async function password() {
    await page.locator('input[name="email"]').fill("fixture@example.invalid");
    await page.locator('input[name="password"]').fill("synthetic-fixture-only");
    await page.getByRole("button", { name: "Se connecter", exact: true }).click();
  }
  await page.goto("/login?return_to=%2Fstatus");
  await password();
  await expect(page.getByRole("alert", { name: "Connexion impossible" }))
    .toContainText("L’adresse e-mail ou le mot de passe est incorrect.");
  await expect(page.locator('input[name="email"]')).toHaveValue("fixture@example.invalid");
  await expect(page.locator('input[name="password"]')).toHaveValue("");
  await expect(page.locator('input[name="password"]')).toBeFocused();
  await page.reload();
  await password();
  const code = page.locator('input[name="code"]');
  await expect(code).toBeVisible();
  await expect(code).toBeFocused();
  await expect(page.locator('input[name="password"]')).toHaveCount(0);
  await code.fill("000000");
  await page.getByRole("button", { name: "Vérifier le code" }).click();
  await expect(page.getByRole("alert", { name: "Connexion impossible" })).toBeVisible();
  await expect(code).toHaveValue("");
  await code.fill("111111");
  await page.getByRole("button", { name: "Vérifier le code" }).click();
  await expect(page.getByRole("alert")).toContainText("momentanément indisponible");
  await expect(code).toHaveCount(0);
  const restart = page.getByRole("button", { name: "Recommencer la connexion" });
  await expect(restart).toBeEnabled();
  const retry = page.getByRole("button", { name: "Vérifier la session" });
  await expect(retry).toBeFocused();
  await retry.click();
  try {
    await expect(restart).toBeDisabled();
    expect(accountReads).toBe(2);
  } finally {
    releaseStatus();
  }
  await expect(page).toHaveURL(/\/status$/);
  await expect(page.getByText("Connecté en tant que fixture")).toBeVisible();
  expect(passwordCount).toBe(2);
  expect(codeCount).toBe(2);
  expect(accountReads).toBe(3);
});

const passwordChangeInputs = {
  incorrect: "Synthetic-Incorrect-42!",
  current: "Synthetic-Current-42!",
  next: "Synthetic-New-42!",
};

// Public, synthetic provisioning data; never a real account seed.
const totpInputs = {
  secret: "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP",
  password: "Synthetic-Totp-Current-42!",
  code: "012345",
};
const manualTotpSecret = totpInputs.secret;
const totpQrName = "QR code pour l’application d’authentification";

const workChoice = { connection_id: "bc388220-6305-4345-b491-916c938ece80", label: "Annuaire Recherche" };
const workAttempt = "25ad455b-69ca-4b9d-a64a-82d40f55cb61";
const workEntry = "A".repeat(43);

type GuidedLinkScenario = "reauthentication_required" | "verified_address_required" | "provider_email_conflict" | "provider_already_linked";

async function openAccountSettingsFixture(page: Page,
  linkScenario?: "success" | "resume" | "reauthentication" | "verified-address-required" | { workAppearance: string; guided?: GuidedLinkScenario },
  passwordChange = false,
  logoutScenario?: "retry" | "replacement",
  totpScenario?: "wrong-code" | "delayed-cancel",
  replacementAccount = false) {
  const saved: { id: string; username: string; email: string; avatar_url: string | null } = {
    id: "6f31cf47-09e7-4321-9998-f97423cb57bc",
    username: replacementAccount ? "replacement-profile-fixture" : "saved-profile-fixture",
    email: replacementAccount ? "replacement-profile@example.invalid" : "saved-profile@example.invalid",
    avatar_url: "https://avatar.example.invalid/saved-profile.svg",
  };
  let publicKey: CryptoKey | undefined;
  let keyId = "";
  const nonces = new Map<string, { method: "POST" | "GET" | "PATCH" | "DELETE"; target: string; publicKey: CryptoKey }>();
  let releaseLogout = () => {};
  const logoutGate = new Promise<void>((resolve) => { releaseLogout = resolve; });
  const logout = { challenges: [] as string[], attempts: 0, release: releaseLogout };
  const counts = { accountReads: 0, resourceChallenges: 0 };
  const writes: Record<string, unknown>[] = [];
  const unexpected: string[] = [];
  const password = { challenges: [] as string[], attempts: [] as Record<string, unknown>[], signIns: 0 };
  const passwordTarget = "/iam/api/auth/password/reset-authenticated";
  const totpTarget = "/iam/api/me/totp";
  const enrollmentTarget = `${totpTarget}/enrollment`;
  let releaseCancellation = () => {};
  const cancellationGate = new Promise<void>(resolve => { releaseCancellation = resolve; });
  const totp = {
    enabled: false, pending: null as string | null, reads: 0,
    begins: [] as string[], confirmations: [] as string[], cancellations: [] as string[],
    challenges: [] as { method: string; target: string; nonce: string }[],
    releaseCancellation,
  };
  const totpResources = new Map<string, "GET" | "POST" | "DELETE">([
    [totpTarget, "GET"], [enrollmentTarget, "POST"], [`${enrollmentTarget}/confirm`, "POST"],
  ]);
  const link = { operations: [] as string[], challenges: [] as string[], providerVisits: 0, confirmed: false };
  const guided = typeof linkScenario === "object" ? linkScenario.guided : undefined;
  let reauthenticated = false;
  const linkPaths = new Map([
    ["github_link_start", "/iam/api/browser/github/link/start"],
    ["github_link_complete", "/iam/api/browser/github/link/complete"],
    ["github_link_confirm", "/iam/api/browser/github/link/confirm"],
    ["enterprise_link_start", "/iam/api/browser/enterprise/link/start"],
    ["enterprise_link_complete", "/iam/api/browser/enterprise/link/complete"],
    ["enterprise_link_confirm", "/iam/api/browser/enterprise/link/confirm"],
    ["enterprise_link_cancel", "/iam/api/browser/enterprise/link/cancel"],
  ]);
  const providerURL = "https://provider.example.invalid/link-fixture";
  let settingsURL = "";
  if (linkScenario) {
    await page.route(providerURL, async (route) => {
      if (!settingsURL) throw new Error("Missing Link return destination");
      link.providerVisits += 1;
      await route.fulfill({ status: 303, headers: { location: settingsURL } });
    });
  }
  await page.route("https://avatar.example.invalid/**", (route) => route.fulfill({
    contentType: "image/svg+xml",
    body: '<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><circle cx="16" cy="16" r="16" fill="blue"/></svg>',
  }));
  async function handleSettingsRequest(route: Route) {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    expect(await request.headerValue("authorization"), "Account settings never uses bearer transport").toBeNull();
    if (typeof linkScenario === "object" && path === "/iam/api/browser/enterprise/connections") {
      expect(request.postDataJSON()).toEqual({ entry: workEntry });
      await route.fulfill({ json: { connections: [{ ...workChoice, signup_available: Boolean(guided) }] } });
      return;
    }
    if (path === "/iam/api/browser/challenge" || path === "/iam/api/browser/session-challenge") {
      const body: unknown = request.postDataJSON();
      if (!record(body)) throw new Error("Missing challenge body");
      const { operation } = body;
      if (operation !== "password" && operation !== "account" && operation !== "renew" && operation !== "request"
        && !((linkScenario === "reauthentication" || guided) && operation === "mfa")
        && !(logoutScenario && operation === "logout")
        && !(linkScenario && typeof operation === "string" && linkPaths.has(operation))) {
        throw new Error("Unexpected profile challenge operation");
      }
      const established = operation !== "password" && operation !== "mfa";
      expect(path.endsWith("/session-challenge")).toBe(established);
      if (operation === "password") {
        if (guided) expect(body.guided_existing).toBe(true);
        password.signIns += 1;
        if (passwordChange) expect(password.signIns, "Password change must retain the existing sign-in").toBe(1);
        if (!publicJwk(body.public_jwk)) throw new Error("Missing public key");
        publicKey = await crypto.subtle.importKey("jwk", body.public_jwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
        keyId = await calculateThumbprint(publicKey);
      } else {
        expect(body).not.toHaveProperty("public_jwk");
      }
      let method: "POST" | "GET" | "PATCH" | "DELETE" = operation === "account" ? "GET" : "POST";
      let target = `/iam/api/browser/${operation}`;
      if (operation === "request") {
        const totpMethod = typeof body.target === "string" ? totpResources.get(body.target) : undefined;
        if (totpMethod && typeof body.target === "string") {
          expect(request.method()).toBe("POST");
          expect(body).toEqual({ operation: "request", method: totpMethod, target: body.target });
          method = totpMethod;
          target = body.target;
        } else if (passwordChange) {
          expect(request.method()).toBe("POST");
          expect(body).toEqual({ operation: "request", method: "POST", target: passwordTarget });
          method = "POST";
          target = passwordTarget;
        } else {
          expect(body).toEqual({ operation: "request", method: "PATCH", target: "/iam/api/me" });
          method = "PATCH";
          target = "/iam/api/me";
        }
        if (!totpMethod) counts.resourceChallenges += 1;
      } else if (typeof operation === "string" && linkPaths.has(operation)) {
        expect(body).toEqual({ operation });
        target = linkPaths.get(operation) ?? "";
        link.challenges.push(operation);
      }
      const nonce = Buffer.from(crypto.getRandomValues(new Uint8Array(established ? 73 : 32))).toString("base64url");
      if (passwordChange && operation === "request" && target === passwordTarget) {
        expect(password.challenges).not.toContain(nonce);
        password.challenges.push(nonce);
      }
      if (!publicKey) throw new Error("Missing challenge signer");
      if (operation === "request" && totpResources.has(target)) {
        expect(totp.challenges.map((challenge) => challenge.nonce)).not.toContain(nonce);
        totp.challenges.push({ method, target, nonce });
      }
      if (operation === "logout") {
        expect(body).toEqual({ operation: "logout" });
        expect(logout.challenges).not.toContain(nonce);
        logout.challenges.push(nonce);
      }
      nonces.set(nonce, { method, target, publicKey });
      await route.fulfill({ json: { nonce, key_id: keyId, server_time: Math.floor(Date.now() / 1000), expires_in: 60 } });
      return;
    }
    const proof = await request.headerValue("dpop");
    const claimsPart = proof?.split(".")[1];
    if (!claimsPart || !publicKey) throw new Error("Missing bound key or proof");
    const claims: unknown = JSON.parse(Buffer.from(claimsPart, "base64url").toString("utf8"));
    if (!record(claims) || typeof claims.nonce !== "string") throw new Error("Missing proof nonce");
    const challenge = nonces.get(claims.nonce);
    if (!challenge) throw new Error("Missing or consumed profile challenge");
    nonces.delete(claims.nonce);
    expect(path).toBe(challenge.target);
    await assertProof(request, challenge.publicKey, claims.nonce, challenge.method);
    const linkOperation = [...linkPaths.entries()].find(([, target]) => target === path)?.[0];
    if (totpResources.has(path)) {
      expect(new URL(request.url()).search).toBe("");
      expect(request.method()).toBe(totpResources.get(path));
      if (request.method() === "GET") {
        expect(request.postData()).toBeNull();
        totp.reads += 1;
        await route.fulfill({ json: { enabled: totp.enabled, enrollment_available: !totp.enabled } });
      } else {
        expect(await request.headerValue("origin")).toBe(new URL(request.url()).origin);
        if (path === enrollmentTarget) {
          expect(request.postDataJSON()).toEqual({});
          expect(totp.enabled, "Starting setup must not replace an active factor").toBe(false);
          const id = `b7bafc20-01ea-4ecf-941a-${String(totp.begins.length + 1).padStart(12, "0")}`;
          totp.pending = id;
          totp.begins.push(id);
          totpResources.set(`${enrollmentTarget}/${id}`, "DELETE");
          await route.fulfill({ status: 201, json: {
            enrollment_id: id,
            otpauth_uri: `otpauth://totp/oodhive:${encodeURIComponent(saved.email)}?secret=${totpInputs.secret}&issuer=oodhive&algorithm=SHA1&digits=6&period=30`,
          } });
        } else if (path === `${enrollmentTarget}/confirm`) {
          expect(totp.pending).not.toBeNull();
          const invalid = totpScenario === "wrong-code" && totp.confirmations.length === 0;
          expect(request.postDataJSON()).toEqual({
            enrollment_id: totp.pending,
            current_password: totpInputs.password,
            code: invalid ? "654321" : totpInputs.code,
          });
          totp.confirmations.push(invalid ? "654321" : totpInputs.code);
          if (invalid) {
            await route.fulfill({ status: 401, json: { error: {
              error_code: "invalid_credentials", message: "Invalid credentials", status: 401,
            } } });
          } else {
            totp.enabled = true;
            totp.pending = null;
            await route.fulfill({ json: { recovery_code: "R".repeat(43) } });
          }
        } else {
          expect(request.postDataJSON()).toEqual({});
          const pending = totp.pending;
          if (!pending) throw new Error("Missing pending enrollment to cancel");
          expect(path).toBe(`${enrollmentTarget}/${pending}`);
          expect(totp.enabled).toBe(false);
          totp.cancellations.push(path);
          if (totpScenario === "delayed-cancel") await cancellationGate;
          totp.pending = null;
          await route.fulfill({ status: 204 });
        }
      }
    } else if (linkOperation && typeof linkScenario === "object") {
      const { connection_id, label } = workChoice;
      link.operations.push(linkOperation);
      if (linkOperation === "enterprise_link_start") {
        expect(request.postDataJSON()).toEqual({ entry: workEntry, connection_id });
        if (guided === "verified_address_required" || (guided === "reauthentication_required" && !reauthenticated)) {
          await route.fulfill({ status: 409, json: { error: { code: guided, message: "Link refused" } } });
          return;
        }
        settingsURL = new URL("/account/settings?link=work", request.url()).href;
        await route.fulfill({ json: { authorization_url: providerURL } });
      } else if (linkOperation === "enterprise_link_complete") {
        expect(link.providerVisits).toBe(1);
        expect(request.postDataJSON()).toEqual({});
        await route.fulfill({ json: {
          state: "link_confirmation_required", connection_id, label, attempt_id: workAttempt,
        } });
      } else if (linkOperation === "enterprise_link_cancel") {
        expect(request.postDataJSON()).toEqual({ attempt_id: workAttempt });
        await route.fulfill({ status: 204 });
      } else {
        expect(linkOperation).toBe("enterprise_link_confirm");
        expect(request.postDataJSON()).toEqual({ attempt_id: workAttempt });
        if (guided === "provider_email_conflict" || guided === "provider_already_linked") {
          await route.fulfill({ status: 409, json: { error: { code: guided, message: "Conflict" } } });
          return;
        }
        link.confirmed = true;
        await route.fulfill({ json: { state: "linked", connection_id } });
      }
    } else if (linkOperation && linkScenario) {
      expect(request.method()).toBe("POST");
      expect(await request.headerValue("origin")).toBe(new URL(request.url()).origin);
      expect(request.postDataJSON()).toEqual({});
      const previous = reauthenticated ? ["github_link_start"] : [];
      if (linkOperation === "github_link_start") {
        expect(link.operations).toEqual(previous);
        link.operations.push(linkOperation);
        if (linkScenario === "reauthentication" && !reauthenticated) {
          await route.fulfill({ status: 409, json: { error: {
            code: "reauthentication_required", message: "Sign in again with an established method",
          } } });
        } else if (linkScenario === "verified-address-required") {
          await route.fulfill({ status: 409, json: { error: {
            code: "verified_address_required", message: "An already verified address is required",
          } } });
        } else {
          settingsURL = new URL("/account/settings", request.url()).href;
          await route.fulfill({ status: 200, json: { authorization_url: providerURL } });
        }
      } else if (linkOperation === "github_link_complete") {
        expect(reauthenticated || linkScenario === "success" || linkScenario === "resume").toBe(true);
        const reads = link.operations.length - previous.length - 1;
        const maximumReads = linkScenario === "resume" ? 3 : 1;
        expect(reads).toBeLessThan(maximumReads);
        const previews = Array.from({ length: reads }, () => "github_link_complete");
        expect(link.operations).toEqual([...previous, "github_link_start", ...previews]);
        expect(link.providerVisits).toBe(1);
        link.operations.push(linkOperation);
        if (linkScenario === "resume" && reads === 0) {
          await route.fulfill({ status: 503, json: { error: {
            code: "authentication_unavailable", message: "Temporary unavailability",
          } } });
        } else {
          await route.fulfill({ status: 200, json: {
            state: "link_confirmation_required", provider: "github",
            provider_login: "linked-preview-fixture", email: null,
          } });
        }
      } else {
        expect(reauthenticated || linkScenario === "success" || linkScenario === "resume").toBe(true);
        const reads = linkScenario === "resume" ? 3 : 1;
        const previews = Array.from({ length: reads }, () => "github_link_complete");
        expect(link.operations).toEqual([...previous, "github_link_start", ...previews]);
        link.operations.push(linkOperation);
        link.confirmed = true;
        await route.fulfill({ status: 200, json: { state: "linked", provider: "github" } });
      }
    } else if (passwordChange && path === passwordTarget) {
      expect(request.method()).toBe("POST");
      expect(new URL(request.url()).search).toBe("");
      expect(await request.headerValue("origin")).toBe(new URL(request.url()).origin);
      const body: unknown = request.postDataJSON();
      const attempt = password.attempts.length;
      expect(attempt, "Only the rejected attempt and its explicit retry are allowed").toBeLessThan(2);
      expect(body).toEqual({
        current_password: attempt === 0 ? passwordChangeInputs.incorrect : passwordChangeInputs.current,
        new_password: passwordChangeInputs.next,
      });
      if (!record(body)) throw new Error("Missing password change payload");
      password.attempts.push(body);
      expect(password.challenges, "Each attempt pays for exactly one fresh challenge").toHaveLength(attempt + 1);
      await route.fulfill(attempt === 0
        ? { status: 400, json: {
            error: { error_code: "incorrect_current_password", message: "Current password is incorrect", status: 400 },
          } }
        : { status: 200, json: { message: "Password has been successfully changed" } });
    } else if (logoutScenario && path === "/iam/api/browser/logout") {
      expect(request.method()).toBe("POST");
      expect(await request.headerValue("origin")).toBe(new URL(request.url()).origin);
      expect(request.postDataJSON()).toEqual({});
      logout.attempts += 1;
      if (logoutScenario === "retry" && logout.attempts === 1) {
        await route.fulfill({ status: 503, json: { error: {
          code: "authentication_unavailable", message: "Unavailable",
        } } });
      } else {
        await logoutGate;
        await route.fulfill({ status: 204 });
      }
    } else if (path === "/iam/api/browser/password" && (guided || (linkScenario === "reauthentication" && password.signIns === 2))) {
      expect(request.postDataJSON()).toMatchObject({ email: saved.email, return_to: "/account/settings" });
      await route.fulfill({ status: 202, json: { state: "mfa_required", method: "totp" } });
    } else if (path === "/iam/api/browser/mfa" && (linkScenario === "reauthentication" || guided)) {
      if (!guided) expect(password.signIns).toBe(2);
      expect(request.postDataJSON()).toEqual({ code: "111111" });
      reauthenticated = password.signIns === 2;
      await route.fulfill({ json: { state: "authenticated", return_to: "/account/settings", user: saved } });
    } else if (path === "/iam/api/browser/password") {
      await route.fulfill({ json: {
        state: "authenticated", return_to: "/",
        user: { ...saved, username: "login-response-fixture", email: "login-response@example.invalid", avatar_url: null },
      } });
    } else if (path === "/iam/api/browser/account") {
      counts.accountReads += 1;
      await route.fulfill({ json: { ...saved, github_linked: link.confirmed } });
    } else if (path === "/iam/api/browser/renew") {
      await route.fulfill({ status: 204 });
    } else if (path === "/iam/api/me") {
      expect(request.method()).toBe("PATCH");
      const patch: unknown = request.postDataJSON();
      if (!record(patch)) throw new Error("Missing profile patch");
      expect(Object.keys(patch).every((field) => field === "username" || field === "avatar_url")).toBe(true);
      writes.push(patch);
      if (patch.username === "occupiedprofile") {
        await route.fulfill({ status: 409, json: {
          error: { error_code: "username_taken", message: "Username is already taken", status: 409 },
        } });
        return;
      }
      if ("username" in patch) {
        if (typeof patch.username !== "string") throw new Error("Invalid profile username");
        saved.username = patch.username;
      }
      if ("avatar_url" in patch) {
        if (patch.avatar_url !== null && typeof patch.avatar_url !== "string") throw new Error("Invalid profile avatar");
        saved.avatar_url = patch.avatar_url;
      }
      await route.fulfill({ json: saved });
    } else {
      unexpected.push(`${request.method()} ${path}`);
      await route.fulfill({ status: 401 });
    }
  }
  await page.route("**/iam/api/**", handleSettingsRequest);
  if (guided) return { saved, counts, writes, link, password, logout, totp, unexpected, handleSettingsRequest };
  await page.goto("/login");
  if (typeof linkScenario === "object") {
    await page.getByRole("combobox", { name: "Apparence", exact: true }).selectOption(linkScenario.workAppearance);
  }
  await page.locator('input[name="email"]').fill("fixture@example.invalid");
  await page.locator('input[name="password"]').fill("synthetic-fixture-only");
  await page.getByRole("button", { name: "Se connecter", exact: true }).click();
  await expect(page).toHaveURL(/\/$/);
  const settings = page.getByRole("link", { name: "Paramètres du compte", exact: true });
  await expect(settings).toHaveAttribute("href", "/account/settings");
  await settings.click();
  await expect(page).toHaveURL(/\/account\/settings$/);
  return { saved, counts, writes, link, password, logout, totp, unexpected, handleSettingsRequest };
}

test("STORY-004 TOTP QR: setup offers an accessible QR and manual key, then confirmation clears both", { tag: ["@STORY-004"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page);
  const main = page.getByRole("main");
  const qr = main.getByRole("img", { name: totpQrName, exact: true });
  await expect(main.getByRole("heading", { name: "Double authentification", exact: true })).toBeVisible();
  await expect(qr).toHaveCount(0);
  await main.getByRole("button", { name: "Activer la double authentification", exact: true }).click();
  await expect(qr).toBeVisible();
  const manual = main.getByRole("textbox", { name: "Clé de configuration" });
  await expect(manual).toBeVisible();
  await expect(manual).toHaveValue(manualTotpSecret);
  await expect(main.getByText(/^Dans ton application d’authentification/)).toBeFocused();
  await main.getByLabel("Mot de passe actuel", { exact: true }).fill(totpInputs.password);
  const code = main.getByLabel("Code de l’application", { exact: true });
  await code.fill(totpInputs.code);
  await expect(code).toHaveValue("012345");
  await expect(main.getByText("La double authentification est activée.", { exact: true })).toHaveCount(0);
  await main.getByRole("button", { name: "Activer", exact: true }).click();
  await expect(main.getByText("La double authentification est activée.", { exact: true })).toBeVisible();
  const backup = main.getByRole("textbox", { name: "Nouveau code de secours" });
  await expect(backup).toBeVisible();
  await expect(backup).toHaveValue("R".repeat(43));
  await main.getByRole("button", { name: "J’ai enregistré mon code" }).click();
  await expect(backup).toHaveCount(0);
  await expect(code).toHaveCount(0);
  await expect(main.getByLabel("Mot de passe actuel", { exact: true })).toHaveCount(0);
  await expect(manual).toHaveCount(0);
  await expect(qr).toHaveCount(0);
  expect(fixture.totp.confirmations).toEqual(["012345"]);
  expect(fixture.totp.begins).toHaveLength(1);
  const reads = fixture.totp.reads;
  await page.reload();
  await expect(main.getByText("La double authentification est activée.", { exact: true })).toBeVisible();
  expect(fixture.totp.reads).toBeGreaterThan(reads);
  expect(fixture.totp.begins).toHaveLength(1);
  await expect(main.getByRole("button", { name: "Activer la double authentification", exact: true })).toHaveCount(0);
  await expect(manual).toHaveCount(0);
  await expect(qr).toHaveCount(0);
  expect(fixture.unexpected).toEqual([]);
});

test("STORY-004 TOTP: wrong code keeps the account and pending enrollment for an explicit fresh-proof retry", { tag: ["@STORY-004"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page, undefined, false, undefined, "wrong-code");
  const main = page.getByRole("main");
  await expect(main.getByRole("heading", { name: "Double authentification", exact: true })).toBeVisible();
  await main.getByRole("button", { name: "Activer la double authentification", exact: true }).click();
  await main.getByLabel("Mot de passe actuel", { exact: true }).fill(totpInputs.password);
  await main.getByLabel("Code de l’application", { exact: true }).fill("654321");
  await main.getByRole("button", { name: "Activer", exact: true }).click();
  await expect(main.getByRole("alert")).toContainText(/code|mot de passe/i);
  await expect(main.getByLabel("Mot de passe actuel", { exact: true })).toBeFocused();
  await expect(page).toHaveURL(/\/account\/settings$/);
  await expect(main).toContainText(fixture.saved.email);
  await expect(main.getByText("La double authentification est activée.", { exact: true })).toHaveCount(0);
  expect(fixture.totp.confirmations).toEqual(["654321"]);
  expect(fixture.totp.begins).toHaveLength(1);
  await main.getByLabel("Mot de passe actuel", { exact: true }).fill(totpInputs.password);
  await main.getByLabel("Code de l’application", { exact: true }).fill(totpInputs.code);
  await main.getByRole("button", { name: "Activer", exact: true }).click();
  await expect(main.getByText("La double authentification est activée.", { exact: true })).toBeVisible();
  expect(fixture.totp.confirmations).toEqual(["654321", "012345"]);
  expect(fixture.totp.begins).toHaveLength(1);
  expect(fixture.totp.challenges.filter(({ target }) => target.endsWith("/confirm"))).toHaveLength(2);
  expect(fixture.password.signIns).toBe(1);
  expect(fixture.unexpected).toEqual([]);
});

test("STORY-004 TOTP QR: cancellation clears QR provisioning and reloading abandoned setup never resumes it", { tag: ["@STORY-004"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page, undefined, false, undefined, "delayed-cancel");
  const main = page.getByRole("main");
  const qr = main.getByRole("img", { name: totpQrName, exact: true });
  const start = main.getByRole("button", { name: "Activer la double authentification", exact: true });
  await expect(main.getByRole("heading", { name: "Double authentification", exact: true })).toBeVisible();
  await start.click();
  await expect(qr).toBeVisible();
  const manual = main.getByRole("textbox", { name: "Clé de configuration" });
  await expect(manual).toBeVisible();
  await expect(manual).toHaveValue(manualTotpSecret);
  await main.getByLabel("Mot de passe actuel", { exact: true }).fill(totpInputs.password);
  await main.getByLabel("Code de l’application", { exact: true }).fill(totpInputs.code);
  try {
    await main.getByRole("button", { name: "Annuler", exact: true }).click();
    await expect.poll(() => fixture.totp.cancellations.length).toBe(1);
    await expect(manual).toHaveCount(0);
    await expect(qr).toHaveCount(0);
    await expect(main.getByLabel("Mot de passe actuel", { exact: true })).toHaveCount(0);
    await expect(main.getByLabel("Code de l’application", { exact: true })).toHaveCount(0);
  } finally {
    fixture.totp.releaseCancellation();
  }
  await expect(start).toBeEnabled();
  await expect(start).toBeFocused();
  const cancelled = fixture.totp.begins[0];
  if (!cancelled) throw new Error("Missing started enrollment");
  expect(fixture.totp.cancellations).toEqual([`/iam/api/me/totp/enrollment/${cancelled}`]);
  expect(fixture.totp.confirmations).toEqual([]);

  await start.click();
  await expect(qr).toBeVisible();
  await expect(manual).toBeVisible();
  await expect(manual).toHaveValue(manualTotpSecret);
  await expect(main.getByLabel("Mot de passe actuel", { exact: true })).toHaveValue("");
  await expect(main.getByLabel("Code de l’application", { exact: true })).toHaveValue("");
  expect(fixture.totp.begins).toHaveLength(2);
  const reads = fixture.totp.reads;
  await page.reload();
  await expect(start).toBeEnabled();
  expect(fixture.totp.reads).toBeGreaterThan(reads);
  expect(fixture.totp.begins).toHaveLength(2);
  expect(fixture.totp.confirmations).toEqual([]);
  await expect(manual).toHaveCount(0);
  await expect(qr).toHaveCount(0);
  await expect(main.getByLabel("Code de l’application", { exact: true })).toHaveCount(0);
  await expect(main.getByText("La double authentification est activée.", { exact: true })).toHaveCount(0);
  const storage = await page.evaluate(() => JSON.stringify([Object.entries(localStorage), Object.entries(sessionStorage)]));
  for (const value of [totpInputs.secret, totpInputs.password, ...fixture.totp.begins]) {
    expect(storage.includes(value), "Provisioning and password must not be persisted in Web Storage").toBe(false);
  }
  expect(fixture.unexpected).toEqual([]);
});

test("STORY-011 protected logout: failure stays on account and retry navigates only after confirmation", { tag: ["@STORY-011"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page, undefined, false, "retry");
  const main = page.getByRole("main");
  // The home page also offers logout and can remain visible during navigation.
  const settingsNavigation = main.getByRole("navigation", { name: "Navigation principale", exact: true });
  const logout = settingsNavigation.getByRole("button", { name: "Se déconnecter", exact: true });
  try {
    await expect(logout, "A verified protected account exposes logout").toBeVisible();
    const [rejection] = await Promise.all([
      page.waitForResponse((response) =>
        new URL(response.url()).pathname === "/iam/api/browser/logout" && response.request().method() === "POST"),
      logout.press("Enter"),
    ]);
    expect(rejection.status()).toBe(503);
    await expect(main.getByRole("alert")).toContainText("Impossible de confirmer ta déconnexion");
    await expect(logout).toBeFocused();
    await expect(page).toHaveURL(/\/account\/settings$/);
    await expect(main.getByText(fixture.saved.email, { exact: true })).toBeVisible();
    await expect(logout).toBeEnabled();
    expect(fixture.logout.attempts).toBe(1);

    await page.keyboard.press("Enter");
    await expect.poll(() => fixture.logout.attempts).toBe(2);
    await expect(settingsNavigation.getByRole("button", { name: "Déconnexion en cours…" })).toBeFocused();
    await expect(page).toHaveURL(/\/account\/settings$/);
    await expect(main.getByText(fixture.saved.email, { exact: true })).toBeVisible();
    expect(fixture.logout.challenges).toHaveLength(2);
    fixture.logout.release();
    await expect(page).toHaveURL(/\/$/);
    await expect(page.getByRole("heading", { name: "oodhive is coming" })).toBeFocused();
    await expect(page.getByRole("link", { name: "Se connecter", exact: true })).toBeVisible();
    await expect(page.getByRole("link", { name: "Paramètres du compte", exact: true })).toHaveCount(0);
    expect(fixture.unexpected).toEqual([]);
  } finally {
    fixture.logout.release();
  }
});

test("STORY-011 protected logout: a late confirmation cannot clear a replacement session", { tag: ["@STORY-011"] }, async ({ page, context }) => {
  const fixture = await openAccountSettingsFixture(page, undefined, false, "replacement");
  let replacement: Page | undefined;
  try {
    const logout = page.getByRole("button", { name: "Se déconnecter", exact: true });
    await expect(logout, "A verified protected account exposes logout").toBeVisible();
    await page.getByRole("button", { name: "Activer la double authentification", exact: true }).click();
    const manual = page.getByRole("textbox", { name: "Clé de configuration" });
    await expect(manual).toBeVisible();
    await expect(manual).toHaveValue(manualTotpSecret);
    await logout.click();
    await expect.poll(() => fixture.logout.attempts).toBe(1);
    await expect(page).toHaveURL(/\/account\/settings$/);

    // Same browser profile, independent sign-in and signer, while the old
    // protected page remains alive to receive its delayed logout response.
    replacement = await context.newPage();
    const next = await openAccountSettingsFixture(replacement, undefined, false, undefined, undefined, true);
    await expect(replacement.getByRole("main").getByText(next.saved.email, { exact: true })).toBeVisible();
    await expect(manual).toHaveCount(0);
    // Future requests in either tab now see the replacement's IAM session.
    // The old response is still held by its original route callback.
    await page.route("**/iam/api/**", next.handleSettingsRequest);
    const confirmation = page.waitForResponse((response) =>
      new URL(response.url()).pathname === "/iam/api/browser/logout" && response.status() === 204);
    fixture.logout.release();
    await confirmation;
    await expect(page.getByRole("main").getByText(next.saved.email, { exact: true })).toBeVisible();
    await expect(page).toHaveURL(/\/account\/settings$/);
    await expect(page.getByRole("main").getByText(fixture.saved.email, { exact: true })).toHaveCount(0);
    await replacement.reload();
    await expect(replacement).toHaveURL(/\/account\/settings$/);
    await expect(replacement.getByRole("main").getByText(next.saved.email, { exact: true })).toBeVisible();
    await expect(replacement.getByRole("button", { name: "Se déconnecter", exact: true })).toBeVisible();
    expect(next.password.signIns).toBe(1);
    expect(next.counts.accountReads).toBeGreaterThan(1);
    expect(fixture.logout.attempts).toBe(1);
    expect(fixture.unexpected).toEqual([]);
    expect(next.unexpected).toEqual([]);
  } finally {
    fixture.logout.release();
    await replacement?.close();
  }
});

test("STORY-011 protected logout: a replacement-key challenge refreshes settings without submitting logout", { tag: ["@STORY-011"] }, async ({ page, context }) => {
  const replacement = await context.newPage();
  const next = await openAccountSettingsFixture(replacement, undefined, false, "retry", undefined, true);
  const original = await openAccountSettingsFixture(page, undefined, false, "retry");
  const main = page.getByRole("main");
  await expect(main.getByText(original.saved.email, { exact: true })).toBeVisible();
  await expect(main.getByRole("button", { name: "Activer la double authentification", exact: true })).toBeEnabled();
  // Model a cookie change that reaches IAM before the tab sees a storage hint.
  await page.route("**/iam/api/**", next.handleSettingsRequest);
  await main.getByRole("button", { name: "Se déconnecter", exact: true }).click();
  await expect(main.getByText(next.saved.email, { exact: true })).toBeVisible();
  await expect(main.getByRole("alert")).toHaveCount(0);
  await expect(page).toHaveURL(/\/account\/settings$/);
  expect(next.logout.challenges).toHaveLength(1);
  expect(next.logout.attempts).toBe(0);
  expect(original.logout.attempts).toBe(0);
  expect(next.unexpected).toEqual([]);
});

test("STORY-003 E5: signed-in password change requires both passwords and retries with fresh existing-key proof", { tag: ["@STORY-003"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page, undefined, true);
  const original = { ...fixture.saved };
  const main = page.getByRole("main");
  const change = main.getByRole("button", { name: "Changer le mot de passe", exact: true });
  await expect(change).toBeVisible();
  await change.focus();
  await page.keyboard.press("Enter");
  const current = main.getByLabel(/mot de passe actuel/i);
  const next = main.getByLabel(/^nouveau mot de passe/i);
  await expect(current).toBeVisible();
  await expect(current).toBeFocused();
  await expect(next).toBeVisible();
  const submit = main.getByRole("button", { name: /changer le mot de passe|enregistrer|confirmer/i });
  async function expectIncompleteRefused(reason: string) {
    // Both disabled-submit and native/custom form validation satisfy this contract.
    if (await submit.isEnabled()) await submit.click();
    expect(fixture.password.attempts, reason).toEqual([]);
    expect(fixture.password.challenges, reason).toEqual([]);
  }
  await expectIncompleteRefused("Both passwords are mandatory");
  await current.fill(passwordChangeInputs.incorrect);
  await expectIncompleteRefused("A new password is mandatory");
  await current.fill("");
  await next.fill(passwordChangeInputs.next);
  await expectIncompleteRefused("The current password is mandatory");
  await current.fill(passwordChangeInputs.incorrect);
  await submit.click();
  const error = main.getByRole("alert");
  await expect(error).toContainText(/mot de passe actuel.*(?:incorrect|invalide)|(?:incorrect|invalide).*mot de passe actuel/i);
  await expect(current).toBeFocused();
  await expect(next).toHaveValue(passwordChangeInputs.next);
  for (const input of Object.values(passwordChangeInputs)) await expect(error).not.toContainText(input);
  expect(fixture.password.attempts).toHaveLength(1);
  expect(fixture.password.challenges).toHaveLength(1);
  await expect(page).toHaveURL(/\/account\/settings$/);
  await expect(main).toContainText(original.email);
  await current.fill(passwordChangeInputs.current);
  await next.fill(passwordChangeInputs.next);
  await submit.click();
  await expect(main.getByRole("status").or(main.getByRole("alert")).filter({
    hasText: /mot de passe.*(?:modifi[ée]|chang[ée]|r[ée]initialis[ée])|modification.*(?:r[ée]ussi|effectu[ée])/i,
  })).toBeVisible();
  await expect(page).toHaveURL(/\/account\/settings$/);
  await expect(main).toContainText(original.username);
  await expect(main).toContainText(original.email);
  expect(fixture.saved, "Changing the password retains the same account").toEqual(original);
  expect(fixture.password.signIns, "No second sign-in is required").toBe(1);
  expect(fixture.password.attempts).toHaveLength(2);
  expect(fixture.password.challenges).toHaveLength(2);
  expect(fixture.writes).toEqual([]);
  expect(fixture.link.operations).toEqual([]);
  expect(fixture.unexpected).toEqual([]);
});

// STORY-012: the account read, not the login response, supplies saved values.
// Simulated response fixtures do not prove real IAM admission or persistence.
test("account settings read: authenticated entry displays saved profile with text-only email", { tag: ["@STORY-012"] }, async ({ page }) => {
  const { saved, counts } = await openAccountSettingsFixture(page);
  const main = page.getByRole("main");
  await expect(main).toContainText(saved.username);
  await expect(main).toContainText(saved.email);
  const avatar = main.getByRole("img", { name: /avatar/i });
  await expect(avatar).toBeVisible();
  await expect(avatar).toHaveAttribute("src", saved.avatar_url ?? "");
  await expect(main).not.toContainText("login-response-fixture");
  await expect(main).not.toContainText("login-response@example.invalid");
  await expect(main.locator('input[type="email"], input[name="email"], textarea[name="email"]')).toHaveCount(0);
  expect(counts.accountReads, "Saved profile is obtained through the bound account read").toBeGreaterThan(0);
});

for (const { id, accent, display } of profiles) {
  test(`Work link: ${id} cancels the exact preview before returning to settings`, { tag: ["@STORY-024.02"] }, async ({ page }) => {
    const fixture = await openAccountSettingsFixture(page, { workAppearance: id });
    await page.goto(`/account/settings#work=${workEntry}`);
    const panel = page.getByRole("region", { name: "Compte professionnel", exact: true });
    await panel.getByRole("button", { name: "Lier Annuaire Recherche", exact: true }).click();
    await panel.getByRole("button", { name: "Annuler", exact: true }).click();
    await expect(page).toHaveURL(/\/account\/settings$/);
    await expect(panel).toHaveCount(0);
    await expect(page.getByRole("main")).toHaveAttribute("data-appearance", id);
    expect(fixture.link.operations).toEqual(["enterprise_link_start", "enterprise_link_complete", "enterprise_link_cancel"]);
    expect(fixture.link.challenges).toEqual(fixture.link.operations);
    expect(fixture.link.confirmed).toBe(false);
  });

  test(`Work link: ${id} survives the provider return and keeps separate session proofs`, { tag: ["@STORY-024.02"] }, async ({ page }, testInfo) => {
    const fixture = await openAccountSettingsFixture(page, { workAppearance: id });
    await page.goto(`/account/settings#work=${workEntry}`);
    const panel = page.getByRole("region", { name: "Compte professionnel", exact: true });
    const start = panel.getByRole("button", { name: "Lier Annuaire Recherche", exact: true });
    const checkProfile = async (stage: string) => {
      await expect(page.getByRole("main")).toHaveAttribute("data-appearance", id);
      await expect(panel.getByRole("heading")).toHaveCSS("font-family", display);
      for (const width of [1280, 390]) {
        await page.setViewportSize({ width, height: 900 });
        expect(await panel.evaluate((node) => node.scrollWidth <= node.clientWidth)).toBe(true);
        if (process.env.OODHIVE_UI_PREVIEW === "1") {
          await panel.screenshot({ path: testInfo.outputPath(`${id}-${stage}-${String(width)}.png`) });
        }
      }
    };
    await expect(start).toHaveCSS("background-color", accent);
    await checkProfile("selection");
    await start.click();
    const confirm = panel.getByRole("button", { name: "Confirmer la liaison", exact: true });
    await expect(confirm).toHaveCSS("background-color", accent);
    expect(fixture.link.confirmed).toBe(false);
    expect(fixture.link.operations).toEqual(["enterprise_link_start", "enterprise_link_complete"]);
    await checkProfile("preview");
    await confirm.click();
    await expect(panel.getByText("Compte professionnel lié.", { exact: true })).toBeVisible();
    expect(fixture.link.operations).toEqual(["enterprise_link_start", "enterprise_link_complete", "enterprise_link_confirm"]);
    expect(fixture.link.challenges).toEqual(fixture.link.operations);
    expect(fixture.writes).toEqual([]);
    await checkProfile("success");
  });
}

for (const guided of ["reauthentication_required", "verified_address_required", "provider_email_conflict", "provider_already_linked"] as const) {
  test(`Work signup: guided account link handles ${guided} after established sign-in and MFA`, { tag: ["@STORY-006", "@STORY-024.02"] }, async ({ page }) => {
    const fixture = await openAccountSettingsFixture(page, { workAppearance: "carnet", guided });
    await workSignupChoice(page, "carnet");
    await page.getByRole("link", { name: "Se connecter à un compte existant" }).click();
    const panel = page.getByRole("region", { name: "Compte professionnel", exact: true });
    const start = panel.getByRole("button", { name: `Lier ${workChoice.label}` });
    const signIn = async () => {
      await expect(page).toHaveURL(/\/login\?return_to=%2Faccount%2Fsettings&guided_existing=1$/);
      await page.locator('input[name="email"]').fill(fixture.saved.email);
      await page.locator('input[name="password"]').fill("synthetic-fixture-only");
      await page.getByRole("button", { name: "Se connecter", exact: true }).click();
      await page.locator('input[name="code"]').fill("111111");
      expect(fixture.link.providerVisits).toBe(0);
      await page.getByRole("button", { name: "Vérifier le code" }).click();
      await expect(page).toHaveURL(/\/account\/settings$/);
      await expect(start).toBeVisible();
      expect(fixture.link.confirmed).toBe(false);
    };
    await signIn();
    expect(fixture.link.operations).toEqual([]);
    await start.click();
    if (guided === "verified_address_required") {
      await expect(panel.getByRole("alert")).toContainText("Vérifiez d’abord une adresse e-mail");
      expect(fixture.link.providerVisits).toBe(0);
    } else {
      if (guided === "reauthentication_required") {
        await panel.getByRole("link", { name: "Se reconnecter pour lier ce compte" }).click();
        await signIn();
        expect(fixture.link.operations).toEqual(["enterprise_link_start"]);
        await start.click();
      }
      const confirm = panel.getByRole("button", { name: "Confirmer la liaison" });
      await expect(confirm).toBeVisible();
      expect(fixture.link.confirmed).toBe(false);
      await confirm.click();
      if (guided === "reauthentication_required") await expect(panel.getByRole("status")).toContainText("Compte professionnel lié.");
      else await expect(panel.getByRole("alert")).toContainText(
        guided === "provider_email_conflict" ? "ne peut pas être utilisée" : "déjà lié",
      );
    }
    expect(fixture.link.confirmed).toBe(guided === "reauthentication_required");
    expect(fixture.writes).toEqual([]);
    expect(fixture.link.operations).toEqual(fixture.link.challenges);
  });
}

test("GitHub link: established proof previews provider and explicit confirmation preserves current profile", { tag: ["@STORY-005"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page, "success");
  const original = { ...fixture.saved };
  const main = page.getByRole("main");
  await expect(main).toContainText(original.email);
  await main.getByRole("button", { name: /lier github/i }).click();
  await expect(page).toHaveURL(/\/account\/settings$/);
  await expect(page.getByText("linked-preview-fixture")).toBeVisible();
  const confirmation = page.getByRole("button", { name: /confirmer|lier ce compte/i });
  await expect(confirmation).toBeEnabled();
  expect(fixture.link.operations).toEqual(["github_link_start", "github_link_complete"]);
  expect(fixture.link.challenges).toEqual(["github_link_start", "github_link_complete"]);
  expect(fixture.link.confirmed, "Provider authentication alone must not add the method").toBe(false);
  expect(fixture.writes).toEqual([]);
  await confirmation.click();
  await expect(page.getByRole("status").or(page.getByRole("alert")).filter({
    hasText: /github.*(?:li[ée]|associ)|(?:li[ée]|associ).*github/i,
  })).toBeVisible();
  expect(fixture.link.operations).toEqual(["github_link_start", "github_link_complete", "github_link_confirm"]);
  expect(fixture.link.challenges, "Every Link step needs its own established challenge")
    .toEqual(["github_link_start", "github_link_complete", "github_link_confirm"]);
  expect(fixture.link.confirmed).toBe(true);
  expect(fixture.link.providerVisits).toBe(1);
  await expect(page).toHaveURL(/\/account\/settings$/);
  await expect(main).toContainText(original.username);
  await expect(main).toContainText(original.email);
  await expect(main.getByRole("img", { name: /avatar/i })).toHaveAttribute("src", original.avatar_url ?? "");
  expect(fixture.saved).toEqual(original);
  expect(fixture.writes, "Linking must not PATCH the saved profile").toEqual([]);
  await page.reload();
  await expectGithubLinked(main);
  expect(fixture.link.operations).toEqual(["github_link_start", "github_link_complete", "github_link_confirm"]);
});

async function expectGithubLinked(main: ReturnType<Page["getByRole"]>) {
  await expect(main.getByRole("status").filter({ hasText: "GitHub est lié à votre compte." })).toBeVisible();
  await expect(main.getByRole("button", { name: "Lier GitHub", exact: true })).toHaveCount(0);
}

test("GitHub link: a temporary error and reload resume the same unconfirmed preview", { tag: ["@STORY-005"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page, "resume");
  const main = page.getByRole("main");
  await main.getByRole("button", { name: /lier github/i }).click();
  await main.getByRole("button", { name: "Réafficher le compte GitHub", exact: true }).click();
  const confirmation = main.getByRole("button", { name: "Confirmer la liaison", exact: true });
  await expect(confirmation).toBeEnabled();
  await page.reload();
  await expect(confirmation).toBeEnabled();
  expect(fixture.link.confirmed).toBe(false);
  expect(fixture.link.providerVisits).toBe(1);
  await confirmation.click();
  await expect(main.getByRole("status")).toContainText("GitHub est lié");
  expect(fixture.link.challenges).toEqual([
    "github_link_start", "github_link_complete", "github_link_complete", "github_link_complete", "github_link_confirm",
  ]);
});

test("GitHub link: guided refusal explains the verified oodhive address requirement", { tag: ["@STORY-005"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page, "verified-address-required");
  const main = page.getByRole("main");
  await main.getByRole("button", { name: /lier github/i }).click();
  await expect(main.getByRole("alert")).toContainText("Vérifiez d’abord une adresse e-mail de votre compte oodhive");
  await expect(main.getByRole("button", { name: /lier github/i })).toHaveCount(0);
  await expect(page).toHaveURL(/\/account\/settings$/);
  expect(fixture.link.operations).toEqual(["github_link_start"]);
  expect(fixture.link.providerVisits).toBe(0);
  expect(fixture.link.confirmed).toBe(false);
});

test("STORY-005 E7: stale GitHub link requires fresh sign-in, a required factor and explicit confirmation", { tag: ["@STORY-005"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page, "reauthentication");
  const main = page.getByRole("main");
  await main.getByRole("button", { name: /lier github/i }).click();
  await expect(main.getByRole("alert").or(main.getByRole("status")).filter({
    hasText: /authentif|reconnect|connectez.*(?:nouveau|m[ée]thode)|connexion.*(?:r[ée]cente|n[ée]cessaire)/i,
  })).toBeVisible();
  const signIn = main.getByRole("link", { name: "Se connecter à nouveau", exact: true });
  await expect(signIn).toBeVisible();
  const href = await signIn.getAttribute("href");
  if (!href) throw new Error("Missing established sign-in destination");
  const destination = new URL(href, page.url());
  expect(destination.origin).toBe(new URL(page.url()).origin);
  expect(destination.pathname).toBe("/login");
  expect(destination.searchParams.get("return_to")).toBe("/account/settings");
  await expect(page).toHaveURL(/\/account\/settings$/);
  await expect(main).toContainText(fixture.saved.username);
  await expect(main).toContainText(fixture.saved.email);
  await expect(main.getByRole("heading", { name: "Paramètres du compte", exact: true })).toBeVisible();
  expect(fixture.link.operations).toEqual(["github_link_start"]);
  expect(fixture.link.challenges).toEqual(["github_link_start"]);
  expect(fixture.link.providerVisits).toBe(0);
  expect(fixture.link.confirmed).toBe(false);
  expect(fixture.writes).toEqual([]);

  await signIn.click();
  await page.locator('input[name="email"]').fill(fixture.saved.email);
  await page.locator('input[name="password"]').fill("synthetic-fixture-only");
  await page.getByRole("button", { name: "Se connecter", exact: true }).click();
  const code = page.locator('input[name="code"]');
  await expect(code).toBeFocused();
  expect(fixture.link.providerVisits).toBe(0);
  expect(fixture.link.confirmed).toBe(false);
  await code.fill("111111");
  await page.getByRole("button", { name: "Vérifier le code" }).click();
  await expect(page).toHaveURL(/\/account\/settings$/);
  await expect(main).toContainText(fixture.saved.email);
  expect(fixture.link.operations).toEqual(["github_link_start"]);
  await main.getByRole("button", { name: /lier github/i }).click();
  await expect(page.getByText("linked-preview-fixture")).toBeVisible();
  expect(fixture.link.providerVisits).toBe(1);
  expect(fixture.link.confirmed).toBe(false);
  await main.getByRole("button", { name: /confirmer|lier ce compte/i }).click();
  await expectGithubLinked(main);
  expect(fixture.link.operations).toEqual([
    "github_link_start", "github_link_start", "github_link_complete", "github_link_confirm",
  ]);
  expect(fixture.writes).toEqual([]);
});

test("account settings edit: saving changed fields replaces the snapshot and cancel makes no request", { tag: ["@STORY-012"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page);
  const main = page.getByRole("main");
  const originalEmail = fixture.saved.email;
  const originalAvatar = fixture.saved.avatar_url;
  const edit = main.getByRole("button", { name: /modifier/i });
  await edit.click();
  const username = main.getByRole("textbox", { name: /utilisateur|pseudo/i });
  const avatar = main.getByRole("textbox", { name: /avatar/i });
  const save = main.getByRole("button", { name: /enregistrer|sauvegarder/i });
  const cancel = main.getByRole("button", { name: /annuler/i });
  await username.fill("updatedprofile");
  await save.click();
  await expect(main).toContainText("updatedprofile");
  await expect(edit).toBeVisible();
  expect(fixture.writes).toEqual([{ username: "updatedprofile" }]);
  expect(fixture.saved.avatar_url).toBe(originalAvatar);
  await expect(main).toContainText(originalEmail);
  await expect(main.locator('input[type="email"], input[name="email"], textarea[name="email"]')).toHaveCount(0);

  await edit.click();
  await avatar.fill("https://avatar.example.invalid/updated-profile.svg");
  await save.click();
  await expect(main.locator('img[src="https://avatar.example.invalid/updated-profile.svg"]')).toBeVisible();
  await expect(edit).toBeVisible();
  expect(fixture.writes).toEqual([
    { username: "updatedprofile" },
    { avatar_url: "https://avatar.example.invalid/updated-profile.svg" },
  ]);
  expect(fixture.saved.username).toBe("updatedprofile");
  expect(fixture.saved.email).toBe(originalEmail);

  await edit.click();
  await expect(username).toHaveValue("updatedprofile");
  await expect(avatar).toHaveValue("https://avatar.example.invalid/updated-profile.svg");
  await username.fill("discardedprofile");
  await avatar.fill("https://avatar.example.invalid/discarded-profile.svg");
  const writesBeforeCancel = fixture.writes.length;
  const challengesBeforeCancel = fixture.counts.resourceChallenges;
  await cancel.click();
  await expect(edit).toBeVisible();
  await expect(main).toContainText("updatedprofile");
  await expect(main.locator('img[src="https://avatar.example.invalid/updated-profile.svg"]')).toBeVisible();
  await edit.click();
  await expect(username).toHaveValue("updatedprofile");
  await expect(avatar).toHaveValue("https://avatar.example.invalid/updated-profile.svg");
  expect(fixture.writes).toHaveLength(writesBeforeCancel);
  expect(fixture.counts.resourceChallenges, "Cancel must not request resource admission").toBe(challengesBeforeCancel);
});

test("account settings edit: duplicate username explains correction and preserves saved values and pending edits", { tag: ["@STORY-012"] }, async ({ page }) => {
  const fixture = await openAccountSettingsFixture(page);
  const original = { ...fixture.saved };
  const main = page.getByRole("main");
  await main.getByRole("button", { name: /modifier/i }).click();
  const username = main.getByRole("textbox", { name: /utilisateur|pseudo/i });
  const avatar = main.getByRole("textbox", { name: /avatar/i });
  await username.fill("occupiedprofile");
  await avatar.fill("https://avatar.example.invalid/pending-profile.svg");
  await main.getByRole("button", { name: /enregistrer|sauvegarder/i }).click();
  await expect(main.getByRole("alert")).toContainText(/(?:nom|pseudo).*(?:utilis[ée]|pris|indisponible)|(?:utilis[ée]|pris|indisponible).*(?:nom|pseudo)/i);
  await expect(username).toHaveValue("occupiedprofile");
  await expect(avatar).toHaveValue("https://avatar.example.invalid/pending-profile.svg");
  await expect(main.getByRole("button", { name: /enregistrer|sauvegarder/i })).toBeEnabled();
  await expect(main).toContainText(original.email);
  await expect(main.locator('input[type="email"], input[name="email"]')).toHaveCount(0);
  expect(fixture.writes).toEqual([{
    username: "occupiedprofile", avatar_url: "https://avatar.example.invalid/pending-profile.svg",
  }]);
  expect(fixture.saved, "A refused update must not alter the persisted fixture snapshot").toEqual(original);
  await main.getByRole("button", { name: /annuler/i }).click();
  await expect(main).toContainText(original.username);
  const savedAvatar = main.getByRole("img", { name: /avatar/i });
  await expect(savedAvatar).toBeVisible();
  await expect(savedAvatar).toHaveAttribute("src", original.avatar_url ?? "");
  expect(fixture.writes).toHaveLength(1);
});

test("account settings read: anonymous direct access offers sign-in with settings return target and no profile", { tag: ["@STORY-012"] }, async ({ page }) => {
  await page.route("**/iam/api/browser/**", (route) => route.fulfill({
    status: 401,
    json: { error: { code: "session_unavailable", message: "Unavailable" } },
  }));
  await page.goto("/account/settings");
  await expect(page).toHaveURL(/\/account\/settings$/);
  const main = page.getByRole("main");
  const signIn = main.getByRole("link", { name: "Se connecter", exact: true });
  await expect(signIn).toBeVisible();
  const href = await signIn.getAttribute("href");
  if (!href) throw new Error("Missing settings sign-in destination");
  const destination = new URL(href, page.url());
  expect(destination.pathname).toBe("/login");
  expect(destination.searchParams.get("return_to")).toBe("/account/settings");
  await expect(main).not.toContainText("saved-profile-fixture");
  await expect(main).not.toContainText("saved-profile@example.invalid");
  await expect(main.locator('img[src="https://avatar.example.invalid/saved-profile.svg"]')).toHaveCount(0);
  await signIn.click();
  await expect(page).toHaveURL(destination.href);
});

test("binding fixture: unavailable IndexedDB never submits credentials or falls back", { tag: ["@STORY-010.01"] }, async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(globalThis, "indexedDB", { get() { throw new Error("Synthetic storage refusal"); } });
  });
  let requests = 0;
  await page.route("**/iam/api/browser/**", (route) => { requests += 1; return route.abort(); });
  await page.goto("/login");
  await page.locator('input[name="email"]').fill("fixture@example.invalid");
  await page.locator('input[name="password"]').fill("synthetic-fixture-only");
  await page.getByRole("button", { name: "Se connecter", exact: true }).click();
  await expect(page.getByRole("alert", { name: "Connexion impossible" })).toContainText("session sécurisée");
  expect(requests).toBe(0);
});

type ProviderSignupScenario =
  | { kind: "signup"; emailRequired: boolean; suggestion: string | null }
  | { kind: "conflict"; code: "existing_account" | "provider_sign_in_required" | "provider_cancelled" };

async function providerSignupFixture(context: BrowserContext, baseURL: string, scenario: ProviderSignupScenario, work = false) {
  const provider = work ? "enterprise" : "github";
  const providerURL = "https://provider.example.invalid/signup-fixture";
  const user = {
    id: "6f31cf47-09e7-4321-9998-f97423cb57bc",
    username: "chosengithubsignup",
    email: scenario.kind === "signup" && scenario.emailRequired
      ? "manual+github-signup@example.invalid" : "github-signup@example.invalid",
    avatar_url: null,
  };
  const paths = new Map([
    [`${provider}_signup_start`, `/iam/api/browser/${provider}/signup/start`],
    [`${provider}_signup_complete`, `/iam/api/browser/${provider}/signup/complete`],
    [`${provider}_signup_confirm`, `/iam/api/browser/${provider}/signup/confirm`],
    ["account", "/iam/api/browser/account"],
    ["renew", "/iam/api/browser/renew"],
  ]);
  if (work) paths.set("enterprise_signup_cancel", "/iam/api/browser/enterprise/signup/cancel");
  let publicKey: CryptoKey | undefined;
  let keyId = "";
  let confirmed = false;
  const counts = { providerVisits: 0 };
  const operations: string[] = [];
  const challengeOperations: string[] = [];
  const challenges = new Map<string, { operation: string; method: "POST" | "GET" }>();
  const unexpected: string[] = [];
  const factorStatusPath = "/iam/api/me/totp";
  let releaseAccount = () => {};
  const accountGate = new Promise<void>((resolve) => { releaseAccount = resolve; });
  await context.route(providerURL, async (route) => {
    counts.providerVisits += 1;
    const callback = work ? "/signup/complete?method=work" : "/signup/complete";
    await route.fulfill({ status: 302, headers: { location: new URL(callback, baseURL).href } });
  });
  await context.route("**/iam/api/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    expect(await request.headerValue("authorization"), "Signup must not use legacy bearer transport").toBeNull();
    expect(await request.headerValue("x-oodhive-login-key")).toBeNull();
    if (work && path === "/iam/api/browser/enterprise/connections") {
      expect(request.postDataJSON()).toEqual({ entry: workEntry });
      await route.fulfill({ json: { connections: [
        { ...workChoice, signup_available: true },
        { connection_id: workAttempt, label: "Login uniquement", signup_available: false },
      ] } });
      return;
    }
    if (request.method() === "POST") {
      expect(await request.headerValue("origin")).toBe(new URL(request.url()).origin);
    }
    if (path === "/iam/api/browser/challenge" || path === "/iam/api/browser/session-challenge") {
      const body: unknown = request.postDataJSON();
      if (!record(body) || typeof body.operation !== "string") {
        throw new Error("Unexpected GitHub signup challenge");
      }
      const factorStatus = body.operation === "request";
      if (factorStatus) {
        expect(body).toEqual({ operation: "request", method: "GET", target: factorStatusPath });
      } else if (!paths.has(body.operation)) {
        throw new Error("Unexpected GitHub signup challenge");
      }
      const operation = factorStatus ? "totp_status" : body.operation;
      challengeOperations.push(operation);
      const established = factorStatus || operation === "account" || operation === "renew";
      expect(path.endsWith("/session-challenge")).toBe(established);
      if (operation === `${provider}_signup_start`) {
        expect(publicKey, "Creation must start a single provider attempt").toBeUndefined();
        if (!publicJwk(body.public_jwk)) throw new Error("Missing signup public key");
        publicKey = await crypto.subtle.importKey("jwk", body.public_jwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
        keyId = await calculateThumbprint(publicKey);
      } else {
        expect(body).not.toHaveProperty("public_jwk");
      }
      if (!publicKey) throw new Error("Missing original signup signer");
      const nonce = Buffer.from(crypto.getRandomValues(new Uint8Array(established ? 73 : 32))).toString("base64url");
      challenges.set(nonce, { operation, method: factorStatus || operation === "account" ? "GET" : "POST" });
      await route.fulfill({ json: { nonce, key_id: keyId, server_time: Math.floor(Date.now() / 1000), expires_in: 60 } });
      return;
    }
    if (path !== factorStatusPath && ![...paths.values()].includes(path)) {
      unexpected.push(path);
      await route.fulfill({ status: 401, json: { error: { code: "session_unavailable", message: "Unavailable" } } });
      return;
    }
    const proof = await request.headerValue("dpop");
    const claimsPart = proof?.split(".")[1];
    if (!claimsPart || !publicKey) throw new Error("Missing retained signup key or proof");
    const claims: unknown = JSON.parse(Buffer.from(claimsPart, "base64url").toString("utf8"));
    if (!record(claims) || typeof claims.nonce !== "string") throw new Error("Missing signup proof nonce");
    const challenge = challenges.get(claims.nonce);
    if (!challenge) throw new Error("Unknown or reused signup challenge");
    challenges.delete(claims.nonce);
    expect(path).toBe(challenge.operation === "totp_status" ? factorStatusPath : paths.get(challenge.operation));
    await assertProof(request, publicKey, claims.nonce, challenge.method);
    operations.push(challenge.operation);
    if (challenge.operation === `${provider}_signup_start`) {
      if (work) expect(request.postDataJSON()).toEqual({ entry: workEntry, connection_id: workChoice.connection_id, return_to: "/status" });
      await route.fulfill({ json: { authorization_url: providerURL } });
    } else if (challenge.operation === "enterprise_signup_cancel") {
      expect(request.postDataJSON()).toEqual({});
      expect(confirmed).toBe(false);
      await route.fulfill({ status: 204 });
    } else if (challenge.operation === `${provider}_signup_complete`) {
      expect(request.postDataJSON()).toEqual({});
      if (scenario.kind === "conflict") {
        await route.fulfill({ status: scenario.code === "provider_cancelled" ? 400 : 409, json: { error: {
          code: scenario.code,
          message: scenario.code === "existing_account" ? "An account already uses this email" : "Provider identity already linked",
        } } });
      } else {
        await route.fulfill({ status: 200, json: {
          state: "signup_required", username_suggestion: scenario.suggestion,
          email: scenario.emailRequired ? null : user.email, email_required: scenario.emailRequired,
        } });
      }
    } else if (challenge.operation === `${provider}_signup_confirm`) {
      if (scenario.kind !== "signup") throw new Error("Conflict guidance must not confirm signup");
      if (work && scenario.emailRequired && operations.filter(value => value === challenge.operation).length === 1) {
        expect(request.postDataJSON()).toMatchObject({ username: "taken" });
        await route.fulfill({ status: 409, json: { error: { code: "username_taken", message: "Unavailable" } } });
        return;
      }
      expect(request.postDataJSON()).toEqual(scenario.emailRequired
        ? { username: user.username, email: user.email } : { username: user.username });
      confirmed = true;
      await route.fulfill({ json: { state: "authenticated", user, return_to: work ? "/status" : "/" } });
    } else if (challenge.operation === "account") {
      expect(confirmed, "No account read before explicit confirmation").toBe(true);
      await accountGate;
      await route.fulfill({ json: { ...user, github_linked: !work } });
    } else if (challenge.operation === "totp_status") {
      expect(confirmed).toBe(true);
      await route.fulfill({ json: { enabled: false, enrollment_available: false } });
    } else {
      expect(confirmed).toBe(true);
      await route.fulfill({ status: 204 });
    }
  });
  return { user, counts, operations, challengeOperations, unexpected, releaseAccount };
}

async function reviewWorkScreen(page: Page, testInfo: TestInfo, id: string, stage: string) {
  const main = page.getByRole("main");
  await expect(main).toHaveAttribute("data-appearance", id);
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 900 });
    expect(await main.evaluate(node => node.scrollWidth <= node.clientWidth)).toBe(true);
    if (process.env.WORK_SIGNUP_REVIEW === "1") {
      await page.screenshot({ fullPage: true, path: testInfo.outputPath(`${id}-work-${stage}-${String(width)}.png`) });
    }
  }
}

async function workSignupChoice(page: Page, appearance: string, review?: TestInfo) {
  await page.goto(`/login?entry=${workEntry}&return_to=%2Fstatus`);
  await page.getByRole("combobox", { name: "Apparence", exact: true }).selectOption(appearance);
  if (review) await reviewWorkScreen(page, review, appearance, "login");
  await page.getByRole("link", { name: "Créer un compte", exact: true }).click();
  await expect(page).toHaveURL(/\/signup$/);
  const start = page.getByRole("button", { name: `Créer un compte avec ${workChoice.label}` });
  await expect(start).toBeVisible();
  await expect(page.getByRole("button", { name: /Login uniquement/ })).toHaveCount(0);
  return start;
}

for (const { id } of profiles) {
  test(`Work signup: ${id} collects missing email, retries a taken username and verifies the first session`, { tag: ["@STORY-006", "@STORY-024.02"] }, async ({ page, context, baseURL }, testInfo) => {
    if (!baseURL) throw new Error("Missing local fixture origin");
    const fixture = await providerSignupFixture(context, baseURL, { kind: "signup", emailRequired: true, suggestion: null }, true);
    try {
      const start = await workSignupChoice(page, id, testInfo);
      await reviewWorkScreen(page, testInfo, id, "choice");
      await start.click();
      await expect(page).toHaveURL(/\/signup\/complete\?method=work$/);
      const username = page.locator('input[name="username"]');
      await expect(username).toHaveValue("");
      await reviewWorkScreen(page, testInfo, id, "missing-email");
      await page.reload();
      await username.fill("taken");
      await page.locator('input[name="email"]').fill(fixture.user.email);
      const confirm = page.getByRole("button", { name: "Créer mon compte", exact: true });
      await confirm.click();
      await expect(page.getByRole("alert")).toContainText("déjà pris");
      await username.fill(fixture.user.username);
      fixture.releaseAccount();
      await confirm.click();
      await expect(page).toHaveURL(/\/status$/);
      await expect(page.getByText(`Connecté en tant que ${fixture.user.username}`)).toBeVisible();
      expect(fixture.operations.filter(op => op.startsWith("enterprise_"))).toEqual([
        "enterprise_signup_start", "enterprise_signup_complete", "enterprise_signup_complete",
        "enterprise_signup_confirm", "enterprise_signup_confirm",
      ]);
      expect(fixture.unexpected).toEqual([]);
    } finally { fixture.releaseAccount(); }
  });
}

test("Work signup: supplied email is not resubmitted and the edited username creates the session", { tag: ["@STORY-006", "@STORY-024.02"] }, async ({ page, context, baseURL }) => {
  if (!baseURL) throw new Error("Missing local fixture origin");
  const fixture = await providerSignupFixture(context, baseURL, { kind: "signup", emailRequired: false, suggestion: "suggestion" }, true);
  fixture.releaseAccount();
  await (await workSignupChoice(page, "carnet")).click();
  const username = page.locator('input[name="username"]');
  await expect(username).toHaveValue("suggestion");
  await username.fill(fixture.user.username);
  await expect(page.locator('input[name="email"]')).toHaveCount(0);
  await page.getByRole("button", { name: "Créer mon compte", exact: true }).click();
  await expect(page).toHaveURL(/\/status$/);
  await expect(page.getByText(`Connecté en tant que ${fixture.user.username}`)).toBeVisible();
  expect(fixture.operations.filter(op => op === "enterprise_signup_confirm")).toHaveLength(1);
  expect(fixture.counts.providerVisits).toBe(1);
});

test("Work signup: editable suggestion and supplied email, signed cancellation leaves no resumable signup", { tag: ["@STORY-006", "@STORY-024.02"] }, async ({ page, context, baseURL }) => {
  if (!baseURL) throw new Error("Missing local fixture origin");
  const fixture = await providerSignupFixture(context, baseURL, { kind: "signup", emailRequired: false, suggestion: "suggestion" }, true);
  await (await workSignupChoice(page, "carnet")).click();
  const username = page.locator('input[name="username"]');
  await expect(username).toHaveValue("suggestion");
  await username.fill("edited");
  await expect(page.locator('input[name="email"]')).toHaveCount(0);
  await page.getByRole("button", { name: "Annuler l’inscription" }).click();
  await expect(page).toHaveURL(/\/signup$/);
  await page.goto("/signup/complete?method=work");
  await expect(page.getByRole("alert")).toContainText("plus valide");
  expect(fixture.operations).toEqual(["enterprise_signup_start", "enterprise_signup_complete", "enterprise_signup_cancel"]);
  expect(fixture.challengeOperations).toEqual(fixture.operations);
});

for (const code of ["existing_account", "provider_sign_in_required", "provider_cancelled"] as const) {
  test(`Work signup: ${code} never signs in or associates automatically`, { tag: ["@STORY-006", "@STORY-024.02"] }, async ({ page, context, baseURL }) => {
    if (!baseURL) throw new Error("Missing local fixture origin");
    const fixture = await providerSignupFixture(context, baseURL, { kind: "conflict", code }, true);
    await (await workSignupChoice(page, "carnet")).click();
    const alert = page.getByRole("alert");
    if (code === "provider_cancelled") await expect(alert).toContainText("annulée");
    else if (code === "existing_account") {
      await expect(alert).toContainText("déjà cette adresse");
      await page.getByRole("link", { name: "Se connecter à un compte existant" }).click();
      await expect(page).toHaveURL(/\/login\?return_to=%2Faccount%2Fsettings&guided_existing=1$/);
    } else {
      await expect(alert).toContainText("déjà lié");
      await page.getByRole("link", { name: "Se connecter avec mon compte professionnel" }).click();
      await expect(page.getByRole("button", { name: workChoice.label, exact: true })).toBeVisible();
    }
    expect(fixture.operations).toEqual(["enterprise_signup_start", "enterprise_signup_complete"]);
    expect(fixture.challengeOperations).toEqual(fixture.operations);
  });
}

async function chooseGithubCreation(page: Page, baseURL: string) {
  await page.goto("/signup");
  const main = page.getByRole("main");
  await expect(main.getByRole("link", { name: /se connecter|connexion|compte existant/i })
    .or(main.getByRole("button", { name: /se connecter|connexion|compte existant/i }))).toBeVisible();
  await main.getByRole("button", { name: /github/i }).click();
  await expect(page).toHaveURL(new URL("/signup/complete", baseURL).href);
}

for (const scenario of [
  { name: "GitHub signup E1 E8: editable suggestion confirms once and guarded account read precedes navigation", emailRequired: false, suggestion: "githubsuggestion" },
  { name: "GitHub signup E6: missing provider email and empty suggestion accept manually chosen values", emailRequired: true, suggestion: "" },
]) {
  test(scenario.name, { tag: ["@STORY-006"] }, async ({ page, context, baseURL }) => {
    if (!baseURL) throw new Error("Missing local fixture origin");
    const { user, counts, operations, unexpected, releaseAccount } =
      await providerSignupFixture(context, baseURL, { kind: "signup", ...scenario });
    try {
      await chooseGithubCreation(page, baseURL);
      const main = page.getByRole("main");
      const username = main.getByRole("textbox", { name: /utilisateur|pseudo/i });
      await expect(username).toHaveValue(scenario.suggestion);
      await expect(username).toBeEditable();
      if (scenario.emailRequired) {
        const email = main.getByRole("textbox", { name: /e.?mail/i });
        await expect(email).toBeEditable();
        await expect(email).toHaveValue("");
        await email.fill(user.email);
      } else {
        await expect(main).toContainText(user.email);
      }
      await expect(page.getByRole("button", { name: /se d[ée]connecter/i })).toHaveCount(0);
      await username.fill(user.username);
      await main.locator('form button[type="submit"]').click();
      await expect.poll(() => operations.includes("account"), {
        message: "Confirmation must perform a bound account read before navigation",
      }).toBe(true);
      expect(new URL(page.url()).pathname, "Authentication response alone cannot navigate").toBe("/signup/complete");
      await expect(page.getByRole("link", { name: "Paramètres du compte", exact: true })).toHaveCount(0);
      releaseAccount();
      await expect(page).toHaveURL(new URL("/", baseURL).href);
      await expect(page.getByText(`Connecté en tant que ${user.username}`)).toBeVisible();
      expect(operations.filter((operation) => operation.startsWith("github_signup_"))).toEqual([
        "github_signup_start", "github_signup_complete", "github_signup_confirm",
      ]);
      expect(operations).toContain("account");
      expect(counts.providerVisits, "Signup must not ask for a second provider login").toBe(1);
      expect(unexpected).toEqual([]);
      await page.getByRole("link", { name: "Paramètres du compte", exact: true }).click();
      await expectGithubLinked(main);
      await expect(main.getByText("La configuration n’est pas disponible pour ce compte.", { exact: true })).toBeVisible();
      await page.reload();
      await expectGithubLinked(main);
      const persisted = await page.evaluate(async () => {
        const values = [JSON.stringify(Object.entries(localStorage)), JSON.stringify(Object.entries(sessionStorage))];
        for (const database of await indexedDB.databases()) {
          const name = database.name;
          if (!name) continue;
          const db = await new Promise<IDBDatabase>((resolve, reject) => {
            const request = indexedDB.open(name);
            request.onsuccess = () => { resolve(request.result); };
            request.onerror = () => { reject(new Error("Cannot inspect signup fixture storage")); };
          });
          try {
            for (const store of db.objectStoreNames) {
              values.push(await new Promise<string>((resolve, reject) => {
                const transaction = db.transaction(store);
                const keys = transaction.objectStore(store).getAllKeys();
                const records = transaction.objectStore(store).getAll();
                transaction.oncomplete = () => { resolve(JSON.stringify([keys.result, records.result])); };
                transaction.onabort = () => { reject(new Error("Cannot inspect signup fixture records")); };
                transaction.onerror = () => { reject(new Error("Cannot inspect signup fixture records")); };
              }));
            }
          } finally { db.close(); }
        }
        return values.join("\n");
      });
      expect(persisted, "Only browser key material/public hints, not platform bearer credentials, may persist")
        .not.toMatch(/access[_-]?token|refresh[_-]?token|bearer\s/i);
    } finally {
      releaseAccount();
    }
  });
}

for (const scenario of [
  {
    name: "GitHub signup E3: occupied email guides to an existing account without confirmation",
    code: "existing_account" as const,
    guidance: /(?:adresse|mail).*(?:d[ée]j[àa]|utilis|associ|compte)|compte.*(?:existe|existant)/i,
  },
  {
    name: "GitHub signup E4: already linked identity guides to provider sign-in without confirmation",
    code: "provider_sign_in_required" as const,
    guidance: /github.*(?:d[ée]j[àa]|li[ée]|associ)|(?:li[ée]|associ).*github/i,
  },
]) {
  test(scenario.name, { tag: ["@STORY-006"] }, async ({ page, context, baseURL }) => {
    if (!baseURL) throw new Error("Missing local fixture origin");
    const fixture = await providerSignupFixture(context, baseURL, { kind: "conflict", code: scenario.code });
    try {
      await chooseGithubCreation(page, baseURL);
      const main = page.getByRole("main");
      await expect(main.getByRole("alert").or(main.getByRole("status")).filter({
        hasText: scenario.guidance,
      })).toBeVisible();
      await expect(main.getByRole("link", { name: /se connecter|connexion/i })
        .or(main.getByRole("button", { name: /se connecter|connexion/i }))).toBeVisible();
      await expect(main.locator('form button[type="submit"]:enabled')).toHaveCount(0);
      await expect(page.getByRole("button", { name: /se d[ée]connecter/i })).toHaveCount(0);
      await expect(page.getByRole("link", { name: "Paramètres du compte", exact: true })).toHaveCount(0);
      expect(fixture.operations).toEqual(["github_signup_start", "github_signup_complete"]);
      expect(fixture.challengeOperations, "Guidance must not prepare confirmation or account admission")
        .toEqual(["github_signup_start", "github_signup_complete"]);
      expect(fixture.counts.providerVisits).toBe(1);
      expect(fixture.unexpected).toEqual([]);
      if (scenario.code === "existing_account") {
        const signIn = main.getByRole("link", { name: /se connecter|connexion/i });
        await expect(signIn).toHaveAttribute("href", /\/login\?.*return_to=%2Faccount%2Fsettings/);
        const challengeRequest = page.waitForRequest(request =>
          new URL(request.url()).pathname === "/iam/api/browser/challenge");
        await page.route("**/iam/api/browser/challenge", route => route.fulfill({
          status: 503,
          json: { error: { code: "authentication_unavailable", message: "Unavailable" } },
        }));
        await signIn.click();
        await page.locator('input[name="email"]').fill("existing-account@example.invalid");
        await page.locator('input[name="password"]').fill("Synthetic-guide-only-42!");
        await page.getByRole("button", { name: "Se connecter", exact: true }).click();
        const request = await challengeRequest;
        expect(request.postDataJSON()).toMatchObject({ operation: "password", guided_existing: true });
      }
    } finally {
      fixture.releaseAccount();
    }
  });
}

async function linkedProviderFixture(
  context: BrowserContext, baseURL: string, outcome: "success" | "factor" | "cancelled" | "unlinked" | "race",
  work?: { entry: string; connection_id: string },
) {
  const account = { id: "6f31cf47-09e7-4321-9998-f97423cb57bc", username: "linked-fixture", email: null, avatar_url: null };
  const keys = new Map<string, CryptoKey>();
  const pending = new Map<Page, Map<string, { keyId: string; nonce: string }>>();
  const providers = new Map<Page, string>();
  let sessionKey = "";
  const observed = { accountReads: 0, completions: 0, terminations: 0, renewals: 0, canRenew: true, conflicts: 0 };
  let destination = "";
  await context.route("https://provider.example.invalid/local-response-fixture", (route) => route.fulfill({
    contentType: "text/html",
    body: `<a href="${new URL(work ? "/login/complete?method=work" : "/login/complete", baseURL).href}">Return from synthetic provider</a>`,
  }));
  await context.route("**/iam/api/browser/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    const tab = request.frame().page();
    const providerKey = providers.get(tab);
    const challenges = pending.get(tab) ?? new Map<string, { keyId: string; nonce: string }>();
    pending.set(tab, challenges);
    const selector = request.headers()["x-oodhive-login-key"];
    if (work && path === "/iam/api/browser/enterprise/connections") {
      expect(selector).toBeUndefined();
      expect(request.postDataJSON()).toEqual({ entry: work.entry });
      await route.fulfill({ json: { connections: [{ connection_id: work.connection_id, label: "Annuaire Recherche" }] } });
      return;
    }
    if (path === "/iam/api/browser/challenge" || path === "/iam/api/browser/session-challenge") {
      const body: unknown = request.postDataJSON();
      if (!record(body) || typeof body.operation !== "string") throw new Error("Missing challenge operation");
      const operation = body.operation;
      const established = operation === "account" || operation === "renew" || operation === "logout";
      expect(path.endsWith("/session-challenge")).toBe(established);
      const continuation = operation === "complete" || operation === "mfa";
      expect(selector === (work && continuation ? providerKey : undefined), "Only work continuation selects a pending key").toBe(true);
      if (work && !established) await expectBootstrapLock(tab, operation === "enterprise_start");
      let keyId: string;
      if (operation === "password" || operation === "github_start" || operation === "enterprise_start") {
        if (!publicJwk(body.public_jwk)) throw new Error("Missing public key");
        const key = await crypto.subtle.importKey("jwk", body.public_jwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
        keyId = await calculateThumbprint(key);
        expect(keys.has(keyId), "Every initial attempt has a fresh key").toBe(false);
        keys.set(keyId, key);
        if (operation === "password") sessionKey = keyId;
        else providers.set(tab, keyId);
      } else {
        expect(["account", "complete", "mfa", "renew", "logout"]).toContain(operation);
        expect("public_jwk" in body).toBe(false);
        keyId = continuation ? providerKey ?? "" : sessionKey;
      }
      if (!keyId || !keys.has(keyId)) throw new Error("Unknown fixture key");
      const nonce = Buffer.from(crypto.getRandomValues(new Uint8Array(established ? 73 : 32))).toString("base64url");
      challenges.set(operation, { nonce, keyId });
      await route.fulfill({ json: { nonce, key_id: keyId, server_time: Math.floor(Date.now() / 1000), expires_in: 60 } });
      return;
    }
    const operation = path === "/iam/api/browser/github/start" ? "github_start"
      : path === "/iam/api/browser/enterprise/start" ? "enterprise_start" : path.split("/").at(-1);
    if (!operation) throw new Error("Missing fixture operation");
    const challenge = challenges.get(operation);
    const key = challenge && keys.get(challenge.keyId);
    if (!challenge || !key) throw new Error("Missing fixture challenge");
    challenges.delete(operation);
    const workLogin = work && ["enterprise_start", "complete", "mfa"].includes(operation);
    expect(selector === (workLogin ? challenge.keyId : undefined), "Selector must match this tab's proof").toBe(true);
    if (workLogin) await expectBootstrapLock(tab, operation === "enterprise_start");
    await assertProof(request, key, challenge.nonce, operation === "account" ? "GET" : "POST");
    if (operation === "github_start" || operation === "enterprise_start") {
      expect(sessionKey).not.toBe(providerKey);
      const body: unknown = request.postDataJSON();
      if (!record(body) || typeof body.return_to !== "string") throw new Error("Missing login destination");
      if (work) {
        expect(operation).toBe("enterprise_start");
        expect(body).toEqual({ ...work, return_to: "/status" });
      } else {
        expect(operation).toBe("github_start");
      }
      destination = body.return_to;
      await route.fulfill({ json: { authorization_url: "https://provider.example.invalid/local-response-fixture" } });
    } else if (operation === "account") {
      expect(request.postData()).toBeNull();
      expect(challenge.keyId).toBe(sessionKey);
      observed.accountReads += 1;
      await route.fulfill({ json: { ...account, github_linked: observed.completions > 0 } });
    } else if (operation === "password" || operation === "complete" || operation === "mfa") {
      if (operation === "complete") {
        expect(challenge.keyId).toBe(providerKey);
        observed.completions += 1;
        if (outcome === "unlinked") {
          await route.fulfill({ status: 400, json: { error: { code: "provider_authentication_failed", message: "Refused" } } });
          return;
        }
        if (outcome === "cancelled") {
          await route.fulfill({ status: 400, json: { error: { code: "provider_cancelled", message: "Cancelled" } } });
          return;
        }
        if (outcome === "factor" || outcome === "race") {
          await route.fulfill({ status: 202, json: { state: "mfa_required", method: "totp" } });
          return;
        }
        sessionKey = challenge.keyId;
      } else if (operation === "mfa") {
        expect(["factor", "race"]).toContain(outcome);
        expect(observed.completions).toBe(outcome === "race" ? 2 : 1);
        if (outcome === "race" && sessionKey) {
          expect(challenge.keyId).not.toBe(sessionKey);
          observed.conflicts += 1;
          await route.fulfill({ status: 409, json: { error: { code: "flow_unavailable", message: "Expired" } } });
          return;
        }
        expect(request.postDataJSON()).toEqual({ code: "111111" });
        sessionKey = challenge.keyId;
      }
      await route.fulfill({ json: { state: "authenticated", user: account, return_to: operation === "password" ? "/" : destination } });
    } else if (operation === "renew") {
      expect(challenge.keyId).toBe(sessionKey);
      expect(request.postDataJSON()).toEqual({});
      observed.renewals += 1;
      await route.fulfill(observed.canRenew
        ? { status: 204 }
        : { status: 401, json: { error: { code: "session_unavailable", message: "Unavailable" } } });
    } else if (operation === "logout") {
      expect(challenge.keyId).toBe(sessionKey);
      observed.terminations += 1;
      await route.fulfill(observed.terminations === 1
        ? { status: 503, json: { error: { code: "authentication_unavailable", message: "Unavailable" } } }
        : { status: 204 });
    } else {
      throw new Error("Unexpected fixture operation");
    }
  });
  await context.route("**/iam/.well-known/jwks.json", (route) => route.fulfill({ json: { keys: [] } }));
  return observed;
}

async function expectBootstrapLock(tab: Page, expected: boolean) {
  const held = await tab.evaluate(async () => (await navigator.locks.query()).held
    ?.some(lock => lock.name === "oodhive-enterprise-login-bootstrap"));
  expect(held).toBe(expected);
}

test("work login: changing the login query aborts a pending start and ignores its late redirect", { tag: ["@STORY-025"] }, async ({ page, context, baseURL }) => {
  if (!baseURL) throw new Error("Missing local fixture origin");
  await linkedProviderFixture(context, baseURL, "factor", { entry: workEntry, connection_id: workChoice.connection_id });
  await page.goto(`/login?entry=${workEntry}&return_to=%2Fstatus`);
  await page.evaluate(() => {
    const fetch = window.fetch.bind(window);
    window.fetch = (url, init) => {
      if (url !== "/iam/api/browser/enterprise/start") return fetch(url, init);
      document.body.dataset.startPending = "yes";
      return new Promise<Response>(resolve => {
        init?.signal?.addEventListener("abort", () => {
          document.body.dataset.startAborted = "yes";
          resolve(Response.json({ authorization_url: "https://provider.example.invalid/local-response-fixture" }));
        }, { once: true });
      });
    };
  });
  await page.getByRole("button", { name: workChoice.label, exact: true }).click();
  await expect(page.locator("body")).toHaveAttribute("data-start-pending", "yes");
  await page.getByRole("link", { name: "Se connecter à un compte existant" }).click();
  await expect(page.locator("body")).toHaveAttribute("data-start-aborted", "yes", { timeout: 3000 });
  await expect(page).toHaveURL(/\/login\?return_to=%2Faccount%2Fsettings&guided_existing=1$/);
  await expect(page.locator('input[name="email"]')).toBeEnabled();
  expect(await page.evaluate(() => sessionStorage.getItem("oodhive-enterprise-login-key") === null)).toBe(true);
});

test("work login: two independent tabs reach MFA and the losing proof cannot clear the first session", { tag: ["@STORY-025"] }, async ({ page, context, baseURL }) => {
  if (!baseURL) throw new Error("Missing local fixture origin");
  const other = await context.newPage();
  const work = { entry: workEntry, connection_id: workChoice.connection_id };
  const observed = await linkedProviderFixture(context, baseURL, "race", work);
  try {
    const tabs = [page, other];
    await Promise.all(tabs.map(async tab => {
      await tab.goto(`/login?entry=${work.entry}&return_to=%2Fstatus`);
      await tab.getByRole("button", { name: workChoice.label }).click();
      await expect(tab.getByRole("link", { name: "Return from synthetic provider" })).toBeVisible();
    }));
    await Promise.all(tabs.map(async tab => {
      await tab.getByRole("link", { name: "Return from synthetic provider" }).click();
      await expect(tab.locator('input[name="code"]')).toBeVisible();
      expect(await tab.evaluate(() => localStorage.getItem("oodhive-browser-session-key") === null)).toBe(true);
      await tab.locator('input[name="code"]').fill("111111");
    }));
    await other.getByRole("button", { name: "Vérifier le code" }).click();
    await expect(other.getByText("Connecté en tant que linked-fixture")).toBeVisible();
    await page.getByRole("button", { name: "Vérifier le code" }).click();
    await expect(page.getByRole("alert")).toContainText("n’est plus valide");
    for (const tab of tabs) {
      expect(await tab.evaluate(() => sessionStorage.getItem("oodhive-enterprise-login-key") === null)).toBe(true);
    }
    expect(observed.conflicts).toBe(1);
    expect(observed.terminations).toBe(0);
    const reads = observed.accountReads;
    await other.reload();
    await expect(other.getByText("Connecté en tant que linked-fixture")).toBeVisible();
    expect(observed.accountReads).toBeGreaterThan(reads);
  } finally {
    await other.close();
  }
});

test("work login: an unlinked identity offers separate guided sign-in without opening a session", { tag: ["@STORY-025"] }, async ({ page, context, baseURL }) => {
  if (!baseURL) throw new Error("Missing local fixture origin");
  const observed = await linkedProviderFixture(context, baseURL, "unlinked", { entry: workEntry, connection_id: workChoice.connection_id });
  await page.goto(`/login?entry=${workEntry}&return_to=%2Fstatus`);
  await page.getByRole("button", { name: workChoice.label, exact: true }).click();
  await page.getByRole("link", { name: "Return from synthetic provider" }).click();
  await expect(page.getByRole("alert")).toContainText("n’est pas lié");
  await page.getByRole("link", { name: "Se connecter à un compte existant" }).click();
  await expect(page).toHaveURL(/\/login\?return_to=%2Faccount%2Fsettings&guided_existing=1$/);
  expect(observed.accountReads).toBe(0);
});

for (const replaced of [false, true]) {
  test(`work login: MFA restart clears only its original selector (replaced=${String(replaced)})`, { tag: ["@STORY-025"] }, async ({ page, context, baseURL }) => {
    if (!baseURL) throw new Error("Missing local fixture origin");
    const observed = await linkedProviderFixture(context, baseURL, "factor", { entry: workEntry, connection_id: workChoice.connection_id });
    await page.goto(`/login?entry=${workEntry}&return_to=%2Fstatus`);
    await page.getByRole("button", { name: workChoice.label, exact: true }).click();
    await page.getByRole("link", { name: "Return from synthetic provider" }).click();
    const code = page.locator('input[name="code"]');
    await expect(code).toBeVisible();
    if (replaced) {
      await page.evaluate(() => {
        sessionStorage.setItem("oodhive-enterprise-login-key", JSON.stringify({ keyId: "d".repeat(43), expires: Date.now() + 60_000 }));
      });
      await code.fill("111111");
      await page.getByRole("button", { name: "Vérifier le code" }).click();
      await expect(page.getByRole("alert")).toContainText("n’est plus valide");
    }
    await page.getByRole("button", { name: "Recommencer la connexion" }).click();
    await expect(page).toHaveURL(/\/login$/);
    expect(await page.evaluate(() => sessionStorage.getItem("oodhive-enterprise-login-key") !== null)).toBe(replaced);
    expect(observed.accountReads).toBe(0);
  });
}

for (const outcome of ["factor", "cancelled"] as const) {
  test(`STORY-025: work sign-in handles ${outcome} with the bound browser key`, { tag: ["@STORY-025"] }, async ({ page, context, baseURL }) => {
    if (!baseURL) throw new Error("Missing local fixture origin");
    const work = { entry: "A".repeat(43), connection_id: "f1088db5-45c5-4bb4-97a5-dfe364cb09e6" };
    const observed = await linkedProviderFixture(context, baseURL, outcome, work);
    await page.goto(`/login?entry=${work.entry}&return_to=%2Fstatus`);
    await page.getByRole("button", { name: "Annuaire Recherche" }).click();
    await page.getByRole("link", { name: "Return from synthetic provider" }).click();
    if (outcome === "cancelled") {
      await expect(page.getByRole("alert")).toContainText("compte professionnel");
      expect(observed.accountReads).toBe(0);
    } else {
      const code = page.locator('input[name="code"]');
      await expect(code).toBeFocused();
      expect(observed.accountReads).toBe(0);
      await code.fill("111111");
      await page.getByRole("button", { name: "Vérifier le code" }).click();
      await expect(page).toHaveURL(new URL("/status", baseURL).href);
      await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
      expect(observed.accountReads).toBeGreaterThan(0);
    }
    expect(observed.completions).toBe(1);
  });
}

for (const outcome of ["success", "factor", "cancelled"] as const) {
  test(`STORY-007: linked GitHub login handles ${outcome} before protected navigation`, { tag: ["@STORY-007", "@STORY-007.03"] }, async ({ page, context, baseURL }) => {
    if (!baseURL) throw new Error("Missing local fixture origin");
    const observed = await linkedProviderFixture(context, baseURL, outcome);
    await page.goto(outcome === "factor" ? "/login?return_to=%2Fstatus" : "/login");
    await page.getByRole("button", { name: "Continuer avec GitHub" }).click();
    await page.getByRole("link", { name: "Return from synthetic provider" }).click();
    if (outcome === "cancelled") {
      await expect(page.getByRole("alert")).toContainText("La connexion avec GitHub n’a pas abouti");
      await expect(page.getByRole("button", { name: "Continuer avec GitHub" })).toBeEnabled();
      expect(observed.accountReads).toBe(0);
      expect(observed.completions).toBe(1);
      return;
    }
    if (outcome === "factor") {
      const code = page.locator('input[name="code"]');
      await expect(code).toBeFocused();
      await expect(page).toHaveURL(/\/login\/complete$/);
      expect(observed.accountReads).toBe(0);
      await code.fill("111111");
      await page.getByRole("button", { name: "Vérifier le code" }).click();
    }
    await expect(page).toHaveURL(new URL(outcome === "factor" ? "/status" : "/", baseURL).href);
    await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
    expect(observed.completions).toBe(1);
    expect(observed.accountReads).toBeGreaterThan(0);
  });
}

test("binding fixture: provider continuation and logout keep their exact signer", { tag: ["@STORY-010.01"] }, async ({ page, context, baseURL }) => {
  if (!baseURL) throw new Error("Missing local fixture origin");
  const observed = await linkedProviderFixture(context, baseURL, "success");
  async function signInWithPassword() {
    await page.goto("/login");
    await page.locator('input[name="email"]').fill("fixture@example.invalid");
    await page.locator('input[name="password"]').fill("synthetic-fixture-only");
    await page.getByRole("button", { name: "Se connecter", exact: true }).click();
  }
  await signInWithPassword();
  await expect(page).toHaveURL(new URL("/", baseURL).href);
  await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
  await page.goto("/login?return_to=%2Fstatus");
  await page.getByRole("button", { name: "Continuer avec GitHub" }).click();
  await expect(page).toHaveURL("https://provider.example.invalid/local-response-fixture");

  const otherTab = await context.newPage();
  try {
    await otherTab.goto("/");
    // The previously bound session is usable while a different provider key is pending.
    await expect(otherTab.getByText("Connecté en tant que linked-fixture")).toBeVisible();
    expect(observed.accountReads).toBe(3);
  } finally {
    await otherTab.close();
  }
  await page.getByRole("link", { name: "Return from synthetic provider" }).click();
  await expect(page).toHaveURL(new URL("/status", baseURL).href);
  await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
  expect(observed.completions).toBe(1);
  expect(observed.accountReads).toBe(5);
  expect(observed.renewals).toBe(0);
  await page.keyboard.press("Tab");
  await expect.poll(() => observed.renewals).toBe(1);

  await page.getByRole("link", { name: "oodhive", exact: true }).click();
  await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
  await page.keyboard.press("Tab");
  await page.goBack();
  await expect(page).toHaveURL(new URL("/status", baseURL).href);
  await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
  const logout = page.getByRole("button", { name: "Se déconnecter" });
  await logout.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert")).toContainText("Déconnexion non confirmée");
  await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
  await expect(logout).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("link", { name: "Se connecter" })).toBeFocused();
  expect(observed.terminations).toBe(2);
  expect(observed.renewals).toBe(1);

  await signInWithPassword();
  await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
  observed.canRenew = false;
  await page.keyboard.press("Tab");
  await expect(page.getByRole("link", { name: "Se connecter" })).toBeVisible();
  await expect(page.getByText("Connecté en tant que linked-fixture")).toHaveCount(0);
  expect(observed.renewals).toBe(2);
});

test("binding fixture: capacity refuses new keys without evicting retained signers, then reclaims only an expired key", { tag: ["@STORY-010.01"] }, async ({ page }) => {
  test.setTimeout(60_000);
  await page.goto("/");
  const result = await page.evaluate(async () => {
    type Binding = { keyId: string };
    type Keys = {
      newBrowserBinding: () => Promise<Binding>;
      browserBinding: (keyId: string) => Promise<Binding>;
    };
    function hasKeys(value: unknown): value is Keys {
      return typeof value === "object" && value !== null
        && "newBrowserBinding" in value && typeof value.newBrowserBinding === "function"
        && "browserBinding" in value && typeof value.browserBinding === "function";
    }
    const moduleUrl = "/src/features/sign-in/browserKey.ts";
    const client: unknown = await import(/* @vite-ignore */ moduleUrl);
    if (!hasKeys(client)) throw new Error("Missing binding helpers");
    const created: Binding[] = [];
    for (let index = 0; index < 128; index += 1) created.push(await client.newBrowserBinding());
    const first = created[0];
    const last = created.at(-1);
    if (!first || !last) throw new Error("Missing fixture signers");
    let refused = false;
    try { await client.newBrowserBinding(); } catch { refused = true; }
    const retained = await client.browserBinding(first.keyId);

    // Controlled local retention boundary, not a server session time oracle.
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      const request = indexedDB.open("oodhive-browser-binding", 2);
      request.onsuccess = () => { resolve(request.result); };
      request.onerror = () => { reject(new Error("Fixture database unavailable")); };
    });
    try {
      await new Promise<void>((resolve, reject) => {
        const tx = db.transaction("keys", "readwrite");
        const store = tx.objectStore("keys");
        const request = store.get(last.keyId);
        request.onsuccess = () => {
          const value: unknown = request.result;
          if (typeof value !== "object" || value === null) { tx.abort(); return; }
          store.put({ ...value, retainUntil: Date.now() - 1 }, last.keyId);
        };
        tx.oncomplete = () => { resolve(); };
        tx.onerror = tx.onabort = () => { reject(new Error("Fixture retention update failed")); };
      });
    } finally {
      db.close();
    }
    const replacement = await client.newBrowserBinding();
    const retainedAfterCleanup = await client.browserBinding(first.keyId);
    let expiredRefused = false;
    try { await client.browserBinding(last.keyId); } catch { expiredRefused = true; }
    let refusedAgain = false;
    try { await client.newBrowserBinding(); } catch { refusedAgain = true; }
    return {
      refused, refusedAgain, expiredRefused,
      distinct: new Set(created.map((binding) => binding.keyId)).size,
      retained: retained.keyId === first.keyId && retainedAfterCleanup.keyId === first.keyId,
      replacement: !created.some((binding) => binding.keyId === replacement.keyId),
    };
  });
  expect(result).toEqual({ refused: true, refusedAgain: true, expiredRefused: true, distinct: 128, retained: true, replacement: true });
});
