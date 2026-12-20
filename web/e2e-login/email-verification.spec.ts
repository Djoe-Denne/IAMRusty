import { expect, test, type Page } from "./coverageFixture.ts";

// STORY-001 v2 E4/E5: fresh Playwright contexts represent independent browsers.
// Simulated IAM responses only, not Telegraph delivery or real session proof.
// Even synthetic verification URLs must not be captured in artifacts.
test.use({ trace: "off", screenshot: "off" });

const email = "independent-verification@example.invalid";
const token = "synthetic-verification-link-only-42";
const genericResend = "If your email is registered and unverified, a verification email has been sent.";

async function mockVerification(page: Page, expired: boolean) {
  const calls = { verify: 0, resend: 0, unexpected: [] as string[] };
  await page.route("**/iam/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    expect(await request.headerValue("authorization"), "Verification must not transport platform credentials").toBeNull();
    if (url.pathname === "/iam/api/auth/verify") {
      expect(request.method()).toBe("GET");
      expect([...url.searchParams.keys()].sort()).toEqual(["email", "token"]);
      expect(url.searchParams.get("email")).toBe(email);
      expect(url.searchParams.get("token")).toBe(token);
      calls.verify += 1;
      // Pinned sources: auth.rs verify_email; error.rs verification_failed;
      // rustycog-http ErrorDetails serializes error_code, message and status.
      await route.fulfill(expired ? {
        status: 400,
        json: { error: { error_code: "verification_token_expired", message: "Request validation failed", status: 400 } },
      } : {
        status: 200,
        json: { message: "Email verified successfully" },
      });
      return;
    }
    if (url.pathname === "/iam/api/auth/resend-verification") {
      expect(expired, "A valid verification link does not require resend").toBe(true);
      expect(request.method()).toBe("POST");
      expect(url.search).toBe("");
      expect(request.postDataJSON()).toEqual({ email });
      expect(await request.headerValue("origin")).toBe(url.origin);
      calls.resend += 1;
      await route.fulfill({ status: 200, json: { message: genericResend } });
      return;
    }
    // Fail observably if verification is mistaken for login, session setup,
    // account admission, refresh, or another authentication workflow.
    calls.unexpected.push(`${request.method()} ${url.pathname}`);
    await route.fulfill({ status: 401, json: { error: { code: "session_unavailable", message: "Unavailable" } } });
  });
  return calls;
}

async function expectNoVerificationPersistence(page: Page) {
  const persisted = await page.evaluate(async () => {
    const values: string[] = [];
    for (const storage of [localStorage, sessionStorage]) {
      for (let index = 0; index < storage.length; index += 1) {
        const key = storage.key(index);
        if (key !== null) values.push(key, storage.getItem(key) ?? "");
      }
    }
    for (const database of await indexedDB.databases()) {
      const name = database.name;
      if (!name) continue;
      const db = await new Promise<IDBDatabase>((resolve, reject) => {
        const request = indexedDB.open(name);
        request.onsuccess = () => { resolve(request.result); };
        request.onerror = () => { reject(new Error("Cannot inspect verification fixture storage")); };
      });
      try {
        for (const store of db.objectStoreNames) {
          values.push(await new Promise<string>((resolve, reject) => {
            const transaction = db.transaction(store);
            const keys = transaction.objectStore(store).getAllKeys();
            const records = transaction.objectStore(store).getAll();
            transaction.oncomplete = () => { resolve(JSON.stringify([keys.result, records.result])); };
            transaction.onabort = () => { reject(new Error("Cannot inspect verification fixture records")); };
            transaction.onerror = () => { reject(new Error("Cannot inspect verification fixture records")); };
          }));
        }
      } finally { db.close(); }
    }
    return values;
  });
  const cookies = await page.context().cookies();
  const allValues = JSON.stringify([persisted, cookies]);
  for (const value of [email, token, encodeURIComponent(email), encodeURIComponent(token)]) {
    expect(allValues, "Verification link values must not be persisted in browser storage").not.toContain(value);
  }
  expect(cookies.filter((cookie) => /^__Host-oodhive_(session|login)$/.test(cookie.name)),
    "Verification must not establish a session or pending sign-in").toEqual([]);
  expect(allValues, "No persisted platform credentials").not.toMatch(/access[_-]?token|refresh[_-]?token/i);
}

async function expectAnonymousSurface(page: Page) {
  await expect(page.getByRole("button", { name: /se d[ée]connecter/i })).toHaveCount(0);
  await expect(page.getByRole("link", { name: /param[eè]tres du compte/i })).toHaveCount(0);
}

test("email verification E4: independent valid link confirms email and offers separate sign-in", { tag: ["@STORY-001"] }, async ({ page }) => {
  expect(await page.context().cookies()).toEqual([]);
  const calls = await mockVerification(page, false);
  await page.goto(`/verify-email?${new URLSearchParams({ email, token })}`);
  const main = page.getByRole("main");
  await expect(main).toContainText(/(?:adresse|mail).*(?:confirm[ée]|v[ée]rifi[ée])|(?:confirm[ée]|v[ée]rifi[ée]).*(?:adresse|mail)/i);
  const signIn = main.getByRole("link", { name: /se connecter|connexion/i });
  await expect(signIn).toBeVisible();
  const href = await signIn.getAttribute("href");
  if (!href) throw new Error("Missing separate sign-in destination");
  const destination = new URL(href, page.url());
  expect(destination.origin).toBe(new URL(page.url()).origin);
  expect(destination.pathname).toBe("/login");
  expect(destination.searchParams.has("token")).toBe(false);
  expect(calls.verify).toBe(1);
  expect(calls.resend).toBe(0);
  await expectAnonymousSurface(page);
  await expectNoVerificationPersistence(page);
  await signIn.click();
  await expect(page).toHaveURL(destination.href);
  await expect(page.getByLabel(/mot de passe/i)).toBeVisible();
  await expectAnonymousSurface(page);
  await expectNoVerificationPersistence(page);
  expect(calls.unexpected, "Verification never admits an account or creates a session").toEqual([]);
});

test("email verification E5: independent expired link offers direct anonymous resend with generic acknowledgement", { tag: ["@STORY-001"] }, async ({ page }) => {
  expect(await page.context().cookies()).toEqual([]);
  const calls = await mockVerification(page, true);
  await page.goto(`/verify-email?${new URLSearchParams({ email, token })}`);
  const main = page.getByRole("main");
  await expect(main.getByRole("alert")).toContainText(/expir[ée]|plus valide|n.est plus valide/i);
  const resend = main.getByRole("button", { name: /renvoyer|r[ée]exp[ée]dier/i });
  await expect(resend).toBeEnabled();
  await expectAnonymousSurface(page);
  await expectNoVerificationPersistence(page);
  await resend.click();
  await expect.poll(() => calls.resend).toBe(1);
  const acknowledgement = main.getByRole("status").or(main.getByRole("alert")).filter({
    hasText: /(?:si|if).*(?:adresse|mail)|demande.*(?:enregistr|prise|envoy)|mail.*(?:envoy|sent)/i,
  });
  await expect(acknowledgement).toBeVisible();
  expect(new URL(page.url()).pathname, "Resend does not require visiting sign-in").toBe("/verify-email");
  expect(calls.verify).toBe(1);
  expect(calls.unexpected, "Expired verification and resend never admit an account or create a session").toEqual([]);
  await expectAnonymousSurface(page);
  await expectNoVerificationPersistence(page);
});
