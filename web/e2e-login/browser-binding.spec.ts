import { expect, test, type Request as BrowserRequest } from "@playwright/test";
import { calculateThumbprint } from "dpop";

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

async function assertProof(request: BrowserRequest, publicKey: CryptoKey, nonce: string, method: "POST" | "GET") {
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

test("binding fixture: distinct password attempts rotate keys and active MFA restores its exact signer", async ({ page }) => {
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
        : { json: user });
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

test("binding fixture: unavailable IndexedDB never submits credentials or falls back", async ({ page }) => {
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

test("binding fixture: provider continuation and logout keep their exact signer", async ({ page, context, baseURL }) => {
  if (!baseURL) throw new Error("Missing local fixture origin");
  const account = { id: "6f31cf47-09e7-4321-9998-f97423cb57bc", username: "linked-fixture", email: null, avatar_url: null };
  const keys = new Map<string, CryptoKey>();
  const challenges = new Map<string, { keyId: string; nonce: string }>();
  let sessionKey = "";
  let providerKey = "";
  let accountReads = 0;
  let completions = 0;
  let terminations = 0;
  let renewals = 0;
  let canRenew = true;
  await context.route("https://provider.example.invalid/local-response-fixture", (route) => route.fulfill({
    contentType: "text/html",
    body: `<a href="${new URL("/login/complete", baseURL).href}">Return from synthetic provider</a>`,
  }));
  await context.route("**/iam/api/browser/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (path === "/iam/api/browser/challenge" || path === "/iam/api/browser/session-challenge") {
      const body: unknown = request.postDataJSON();
      if (!record(body) || typeof body.operation !== "string") throw new Error("Missing challenge operation");
      const operation = body.operation;
      const established = operation === "account" || operation === "renew" || operation === "logout";
      expect(path.endsWith("/session-challenge")).toBe(established);
      let keyId: string;
      if (operation === "password" || operation === "github_start") {
        if (!publicJwk(body.public_jwk)) throw new Error("Missing public key");
        const key = await crypto.subtle.importKey("jwk", body.public_jwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
        keyId = await calculateThumbprint(key);
        expect(keys.has(keyId), "Every initial attempt has a fresh key").toBe(false);
        keys.set(keyId, key);
        if (operation === "password") sessionKey = keyId;
        else providerKey = keyId;
      } else {
        expect(["account", "complete", "renew", "logout"]).toContain(operation);
        expect("public_jwk" in body).toBe(false);
        keyId = operation === "complete" ? providerKey : sessionKey;
      }
      if (!keyId || !keys.has(keyId)) throw new Error("Unknown fixture key");
      const nonce = Buffer.from(crypto.getRandomValues(new Uint8Array(established ? 73 : 32))).toString("base64url");
      challenges.set(operation, { nonce, keyId });
      await route.fulfill({ json: { nonce, key_id: keyId, server_time: Math.floor(Date.now() / 1000), expires_in: 60 } });
      return;
    }
    const operation = path === "/iam/api/browser/github/start" ? "github_start" : path.split("/").at(-1);
    if (!operation) throw new Error("Missing fixture operation");
    const challenge = challenges.get(operation);
    const key = challenge && keys.get(challenge.keyId);
    if (!challenge || !key) throw new Error("Missing fixture challenge");
    challenges.delete(operation);
    await assertProof(request, key, challenge.nonce, operation === "account" ? "GET" : "POST");
    if (operation === "github_start") {
      expect(sessionKey === providerKey).toBe(false);
      await route.fulfill({ json: { authorization_url: "https://provider.example.invalid/local-response-fixture" } });
    } else if (operation === "account") {
      expect(request.postData()).toBe(null);
      expect(challenge.keyId).toBe(sessionKey);
      accountReads += 1;
      await route.fulfill({ json: account });
    } else if (operation === "password" || operation === "complete") {
      if (operation === "complete") {
        expect(challenge.keyId).toBe(providerKey);
        completions += 1;
        sessionKey = providerKey;
      }
      await route.fulfill({ json: { state: "authenticated", user: account, return_to: operation === "complete" ? "/status" : "/" } });
    } else if (operation === "renew") {
      expect(challenge.keyId).toBe(sessionKey);
      expect(request.postDataJSON()).toEqual({});
      renewals += 1;
      await route.fulfill(canRenew
        ? { status: 204 }
        : { status: 401, json: { error: { code: "session_unavailable", message: "Unavailable" } } });
    } else if (operation === "logout") {
      expect(challenge.keyId).toBe(sessionKey);
      terminations += 1;
      await route.fulfill(terminations === 1
        ? { status: 503, json: { error: { code: "authentication_unavailable", message: "Unavailable" } } }
        : { status: 204 });
    } else {
      throw new Error("Unexpected fixture operation");
    }
  });
  await context.route("**/iam/.well-known/jwks.json", (route) => route.fulfill({ json: { keys: [] } }));
  async function signInWithPassword() {
    await page.goto("/login");
    await page.locator('input[name="email"]').fill("fixture@example.invalid");
    await page.locator('input[name="password"]').fill("synthetic-fixture-only");
    await page.getByRole("button", { name: "Se connecter", exact: true }).click();
  }
  await signInWithPassword();
  await expect(page).toHaveURL(new URL("/", baseURL).href);
  await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
  await page.goto("/login");
  await page.getByRole("button", { name: "Continuer avec GitHub" }).click();
  await expect(page).toHaveURL("https://provider.example.invalid/local-response-fixture");

  const otherTab = await context.newPage();
  try {
    await otherTab.goto("/");
    // The previously bound session is usable while a different provider key is pending.
    await expect(otherTab.getByText("Connecté en tant que linked-fixture")).toBeVisible();
    expect(accountReads).toBe(3);
  } finally {
    await otherTab.close();
  }
  await page.getByRole("link", { name: "Return from synthetic provider" }).click();
  await expect(page).toHaveURL(new URL("/status", baseURL).href);
  await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
  expect(completions).toBe(1);
  expect(accountReads).toBe(5);
  expect(renewals).toBe(0);
  await page.keyboard.press("Tab");
  await expect.poll(() => renewals).toBe(1);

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
  expect(terminations).toBe(2);
  expect(renewals).toBe(1);

  await signInWithPassword();
  await expect(page.getByText("Connecté en tant que linked-fixture")).toBeVisible();
  canRenew = false;
  await page.keyboard.press("Tab");
  await expect(page.getByRole("link", { name: "Se connecter" })).toBeVisible();
  await expect(page.getByText("Connecté en tant que linked-fixture")).toHaveCount(0);
  expect(renewals).toBe(2);
});

test("binding fixture: capacity refuses new keys without evicting retained signers, then reclaims only an expired key", async ({ page }) => {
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
