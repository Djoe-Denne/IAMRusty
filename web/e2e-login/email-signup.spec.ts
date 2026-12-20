import { getContrastRatio } from "@mui/material/styles";
import { expect, test } from "./coverageFixture.ts";
import { calculateThumbprint } from "dpop";
import { profiles } from "./profiles";

// STORY-001 v2 example 2; selected email contract in web-signup-account.md.
// Simulated browser boundary only: not real IAM session or mail-delivery proof.
test.use({ trace: "off", screenshot: "off" });

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

test("signup keeps the existing-account choice readable in all three profiles", { tag: ["@STORY-001"] }, async ({ page }) => {
  await page.goto("/signup");
  const main = page.getByRole("main");
  const appearance = main.getByRole("combobox", { name: "Apparence", exact: true });
  const existing = main.getByRole("link", { name: "Se connecter à un compte existant", exact: true });
  await expect(appearance.getByRole("option")).toHaveText(profiles.map(({ name }) => name));
  for (const { id } of profiles) {
    await appearance.selectOption(id);
    await expect(main).toHaveAttribute("data-appearance", id);
    await expect.poll(async () => {
      const { ink, surface } = await existing.evaluate((link) => {
        const card = link.closest(".MuiPaper-root");
        if (!card) throw new Error("Missing signup choice card");
        return { ink: getComputedStyle(link).color, surface: getComputedStyle(card).backgroundColor };
      });
      return getContrastRatio(ink, surface);
    }, { message: `${id}: rendered sign-in contrast` }).toBeGreaterThanOrEqual(4.5);
  }
});

test("email signup: username precedes inbox and anonymous resend without platform credentials", { tag: ["@STORY-001"] }, async ({ page }) => {
  const email = "signup-fixture@example.invalid";
  const password = "Synthetic-signup-only-42!";
  const username = "signup-fixture";
  const occupiedUsername = "occupied-fixture";
  const keys = new Map<string, CryptoKey>();
  const challenges = new Map<string, CryptoKey>();
  const mutations: string[] = [];
  const unexpected: string[] = [];
  let pendingKeyId = "";
  let resendCount = 0;
  let usernameRefusals = 0;
  await page.route("**/iam/api/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    expect(await request.headerValue("authorization"), "Signup must not transport platform credentials").toBeNull();
    if (request.method() === "POST") {
      expect(await request.headerValue("origin")).toBe(new URL(request.url()).origin);
    }
    if (path === "/iam/api/auth/resend-verification") {
      expect(request.method()).toBe("POST");
      expect(request.postDataJSON()).toEqual({ email });
      expect(mutations).toEqual(["signup", "username"]);
      resendCount += 1;
      await route.fulfill({ json: { message: "If your email is registered, a verification email has been sent." } });
      return;
    }
    if (path === "/iam/api/browser/challenge") {
      expect(request.method()).toBe("POST");
      const body: unknown = request.postDataJSON();
      if (!record(body) || typeof body.operation !== "string") throw new Error("Missing signup challenge operation");
      // Pending registration never uses an established-session challenge envelope.
      if (body.public_jwk !== undefined) {
        const jwk = body.public_jwk;
        if (!record(jwk) || jwk.kty !== "EC" || jwk.crv !== "P-256"
          || typeof jwk.x !== "string" || typeof jwk.y !== "string" || "d" in jwk) {
          throw new Error("Missing public-only signup key");
        }
        const key = await crypto.subtle.importKey("jwk", jwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
        pendingKeyId = await calculateThumbprint(key);
        keys.set(pendingKeyId, key);
      }
      const key = keys.get(pendingKeyId);
      if (!key) throw new Error("Missing pending signup key");
      const nonce = Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString("base64url");
      challenges.set(nonce, key);
      await route.fulfill({ json: { nonce, key_id: pendingKeyId, server_time: Math.floor(Date.now() / 1000), expires_in: 60 } });
      return;
    }
    if (path === "/iam/api/browser/signup" || path === "/iam/api/browser/signup/complete") {
      expect(request.method()).toBe("POST");
      const proof = await request.headerValue("dpop");
      if (!proof) throw new Error("Missing signup proof");
      const parts = proof.split(".");
      const [headerPart, claimsPart, signaturePart] = parts;
      if (parts.length !== 3 || !headerPart || !claimsPart || !signaturePart) throw new Error("Invalid signup proof");
      const header: unknown = JSON.parse(Buffer.from(headerPart, "base64url").toString("utf8"));
      const claims: unknown = JSON.parse(Buffer.from(claimsPart, "base64url").toString("utf8"));
      if (!record(header) || !record(claims) || typeof claims.nonce !== "string") throw new Error("Invalid signup proof JSON");
      const key = challenges.get(claims.nonce);
      if (!key) throw new Error("Unknown or reused signup challenge");
      challenges.delete(claims.nonce);
      expect(header.alg).toBe("ES256");
      expect(header.typ).toBe("dpop+jwt");
      expect(claims.htm).toBe("POST");
      expect(claims.htu).toBe(request.url());
      expect(claims).not.toHaveProperty("ath");
      expect(await crypto.subtle.verify(
        { name: "ECDSA", hash: "SHA-256" }, key,
        Buffer.from(signaturePart, "base64url"), new TextEncoder().encode(`${headerPart}.${claimsPart}`),
      ), "Signup proof uses its own issued pending challenge").toBe(true);
      if (path === "/iam/api/browser/signup") {
        expect(request.postDataJSON()).toEqual({ email, password });
        expect(mutations).toEqual([]);
        mutations.push("signup");
        await route.fulfill({ status: 202, json: { state: "username_required" } });
      } else {
        expect(mutations).toEqual(["signup"]);
        if (usernameRefusals === 0) {
          expect(request.postDataJSON()).toEqual({ username: occupiedUsername });
          usernameRefusals += 1;
          await route.fulfill({ status: 409, json: { error: {
            code: "username_taken", message: "Choose another username",
          } } });
          return;
        }
        expect(request.postDataJSON()).toEqual({ username });
        mutations.push("username");
        await route.fulfill({ status: 202, json: { state: "verification_required" } });
      }
      return;
    }
    // Account/session access and legacy credential-producing endpoints are not
    // part of signup, even when their responses would later be discarded.
    unexpected.push(path);
    await route.fulfill({ status: 401, json: { error: { code: "session_unavailable", message: "Unavailable" } } });
  });

  await page.goto("/signup");
  const main = page.getByRole("main");
  await expect(main.getByRole("link", { name: /se connecter|connexion|compte existant/i })
    .or(main.getByRole("button", { name: /se connecter|connexion|compte existant/i }))).toBeVisible();
  await expect(main.locator('input[type="password"]')).toHaveCount(0);
  await main.getByRole("button", { name: /e.?mail/i })
    .or(main.getByRole("link", { name: /e.?mail/i })).click();
  const emailField = main.getByRole("textbox", { name: /e.?mail/i });
  await emailField.fill(email);
  const passwordField = main.getByLabel(/mot de passe/i);
  await expect(passwordField).toHaveAttribute("type", "password");
  await passwordField.fill(password);
  await main.locator('form button[type="submit"]').click();
  const usernameField = main.getByRole("textbox", { name: /utilisateur|pseudo/i });
  await expect(usernameField).toBeVisible();
  await expect(main.locator('input[type="password"]')).toHaveCount(0);
  await usernameField.fill(occupiedUsername);
  await main.locator('form button[type="submit"]').click();
  await expect(main.getByRole("alert")).toContainText("Ce nom d’utilisateur est déjà pris");
  await expect(usernameField).toHaveValue(occupiedUsername);
  await expect(main.locator('form button[type="submit"]')).toBeEnabled();
  await usernameField.fill(username);
  await main.locator('form button[type="submit"]').click();
  await expect(main).toContainText(/bo[iî]te|consultez.*mail|v[ée]rifiez.*mail|confirmation.*mail/i);
  const resend = main.getByRole("button", { name: /renvoyer|r[ée]exp[ée]dier/i });
  await expect(resend).toBeEnabled();
  await resend.click();
  await expect.poll(() => resendCount).toBe(1);
  await expect(main.getByRole("status").or(main.getByRole("alert"))).toContainText(/mail|envoi|envoy/i);
  await expect(page.getByRole("button", { name: /se d[ée]connecter/i })).toHaveCount(0);
  await expect(page.getByRole("link", { name: /param[eè]tres du compte/i })).toHaveCount(0);
  expect(mutations).toEqual(["signup", "username"]);
  expect(unexpected, "Registration must not access account/session or legacy auth APIs").toEqual([]);

  const persisted = await page.evaluate(async () => {
    const values: string[] = [document.cookie];
    for (const storage of [localStorage, sessionStorage]) {
      for (let index = 0; index < storage.length; index += 1) {
        const key = storage.key(index);
        if (key !== null) values.push(key, storage.getItem(key) ?? "");
      }
    }
    for (const database of await indexedDB.databases()) {
      const databaseName = database.name;
      if (!databaseName) continue;
      const db = await new Promise<IDBDatabase>((resolve, reject) => {
        const request = indexedDB.open(databaseName);
        request.onsuccess = () => { resolve(request.result); };
        request.onerror = () => { reject(new Error("Cannot inspect signup fixture storage")); };
      });
      try {
        for (const name of db.objectStoreNames) {
          values.push(await new Promise<string>((resolve, reject) => {
            const request = db.transaction(name).objectStore(name).getAll();
            request.onsuccess = () => { resolve(JSON.stringify(request.result)); };
            request.onerror = () => { reject(new Error("Cannot inspect signup fixture records")); };
          }));
        }
      } finally { db.close(); }
    }
    return values.join("\n");
  });
  expect(persisted, "Signup password must not be persisted").not.toContain(password);
  expect(persisted, "No Web-held platform access/refresh credentials").not.toMatch(/access[_-]?token|refresh[_-]?token|__Host-oodhive_session/i);
});
