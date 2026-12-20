import { expect, test, type Page } from "./coverageFixture.ts";
import { calculateThumbprint } from "dpop";

// STORY-001 v2 E3. Simulated responses prove Web handling, not IAM admission.
test.use({ trace: "off", screenshot: "off" });

type Rejection = {
  status: 401 | 409;
  code: "email_not_verified" | "registration_incomplete" | "invalid_credentials";
};

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

async function mockPasswordRejection(page: Page, rejection: Rejection) {
  const challenges = new Map<string, CryptoKey>();
  const calls = { passwords: 0, resends: 0, submittedEmail: "", unexpected: [] as string[] };
  await page.route("**/iam/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    expect(await request.headerValue("authorization"), "No platform bearer transport").toBeNull();
    expect(request.method()).toBe("POST");
    expect(await request.headerValue("origin")).toBe(url.origin);
    if (url.pathname === "/iam/api/browser/challenge") {
      const body: unknown = request.postDataJSON();
      if (!record(body) || !record(body.public_jwk)) throw new Error("Missing password challenge key");
      const jwk = body.public_jwk;
      expect(body.operation).toBe("password");
      expect(jwk.kty).toBe("EC");
      expect(jwk.crv).toBe("P-256");
      expect(jwk).not.toHaveProperty("d");
      if (typeof jwk.x !== "string" || typeof jwk.y !== "string") throw new Error("Missing public key coordinates");
      const key = await crypto.subtle.importKey("jwk", jwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
      // Initial pending nonce, never an established-session envelope.
      const nonce = Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString("base64url");
      challenges.set(nonce, key);
      await route.fulfill({ json: {
        nonce, key_id: await calculateThumbprint(key), server_time: Math.floor(Date.now() / 1000), expires_in: 60,
      } });
      return;
    }
    if (url.pathname === "/iam/api/browser/password") {
      const proof = await request.headerValue("dpop");
      const parts = proof?.split(".");
      const [headerPart, claimsPart, signaturePart] = parts ?? [];
      if (parts?.length !== 3 || !headerPart || !claimsPart || !signaturePart) throw new Error("Missing password proof");
      const header: unknown = JSON.parse(Buffer.from(headerPart, "base64url").toString("utf8"));
      const claims: unknown = JSON.parse(Buffer.from(claimsPart, "base64url").toString("utf8"));
      if (!record(header) || !record(claims) || typeof claims.nonce !== "string") throw new Error("Invalid password proof");
      const key = challenges.get(claims.nonce);
      if (!key) throw new Error("Unknown or reused password challenge");
      challenges.delete(claims.nonce);
      expect(header.alg).toBe("ES256");
      expect(header.typ).toBe("dpop+jwt");
      expect(claims.htm).toBe("POST");
      expect(claims.htu).toBe(request.url());
      expect(claims).not.toHaveProperty("ath");
      expect(await crypto.subtle.verify(
        { name: "ECDSA", hash: "SHA-256" }, key,
        Buffer.from(signaturePart, "base64url"), new TextEncoder().encode(`${headerPart}.${claimsPart}`),
      )).toBe(true);
      const body: unknown = request.postDataJSON();
      if (!record(body) || typeof body.email !== "string") throw new Error("Missing submitted email");
      calls.submittedEmail = body.email;
      calls.passwords += 1;
      const message = rejection.code === "invalid_credentials" ? "The email address or password is incorrect."
        : rejection.code === "registration_incomplete" ? "Registration incomplete" : "Email not verified";
      await route.fulfill({ status: rejection.status, json: { error: { code: rejection.code, message } } });
      return;
    }
    if (url.pathname === "/iam/api/auth/resend-verification") {
      expect(rejection.code, "Only an unverified completed registration offers resend").toBe("email_not_verified");
      expect(request.postDataJSON()).toEqual({ email: calls.submittedEmail });
      calls.resends += 1;
      await route.fulfill({ json: {
        message: "If your email is registered and unverified, a verification email has been sent.",
      } });
      return;
    }
    calls.unexpected.push(url.pathname);
    await route.fulfill({ status: 401, json: { error: { code: "session_unavailable", message: "Unavailable" } } });
  });
  return calls;
}

async function submitPassword(page: Page, email: string) {
  await page.goto("/login");
  await page.getByLabel("Adresse e-mail", { exact: true }).fill(email);
  await page.getByLabel("Mot de passe", { exact: true }).fill("Synthetic-pending-sign-in-only-42!");
  await page.getByRole("button", { name: "Se connecter", exact: true }).click();
}

async function expectNoAuthenticatedSurface(page: Page) {
  await expect(page.getByRole("button", { name: /se d[ée]connecter/i })).toHaveCount(0);
  await expect(page.getByRole("link", { name: /param[eè]tres du compte/i })).toHaveCount(0);
  const cookies = await page.context().cookies();
  expect(cookies.filter((cookie) => cookie.name === "__Host-oodhive_session")).toEqual([]);
}

test("email signup E3: unverified password refusal offers anonymous resend to the submitted email", { tag: ["@STORY-001", "@STORY-002"] }, async ({ page }) => {
  const submittedEmail = "pending+sign-in@example.invalid";
  const calls = await mockPasswordRejection(page, { status: 409, code: "email_not_verified" });
  await submitPassword(page, submittedEmail);
  const main = page.getByRole("main");
  const guidance = main.getByRole("alert").or(main.getByRole("status")).filter({
    hasText: /(?:mail|adresse).*(?:v[ée]rif|confirm)|(?:v[ée]rif|confirm).*(?:mail|adresse)/i,
  });
  await expect(guidance).toBeVisible();
  await expect(main).not.toContainText("L’adresse e-mail ou le mot de passe est incorrect.");
  const resend = main.getByRole("button", { name: /renvoyer|r[ée]exp[ée]dier/i });
  await expect(resend).toBeEnabled();
  // The unverified state must not retain an entered password, whether it keeps
  // the sign-in form visible or replaces it with verification guidance.
  await expect.poll(() => main.locator('input[type="password"]').evaluateAll((inputs) =>
    inputs.some((input) => input instanceof HTMLInputElement && input.value !== ""),
  )).toBe(false);
  await resend.click();
  await expect.poll(() => calls.resends).toBe(1);
  await expect(main.getByRole("status").filter({
    hasText: /(?:si|if).*(?:adresse|mail)|demande.*(?:enregistr|prise|envoy)|mail.*(?:envoy|sent)/i,
  })).toBeVisible();
  expect(calls.submittedEmail).toBe(submittedEmail);
  expect(calls.passwords).toBe(1);
  expect(calls.unexpected, "Pending registration never admits account/session or legacy auth requests").toEqual([]);
  await expectNoAuthenticatedSurface(page);
});

test("email signup E3: incomplete registration has no resend and wrong or unknown credentials stay generic", { tag: ["@STORY-001", "@STORY-002"] }, async ({ page }) => {
  const rejection: Rejection = { status: 409, code: "registration_incomplete" };
  const calls = await mockPasswordRejection(page, rejection);
  await submitPassword(page, "incomplete-sign-in@example.invalid");
  const main = page.getByRole("main");
  await expect(main.getByRole("alert")).toContainText(/inscription.*(?:incompl|termin|finalis)|(?:termin|finalis).*inscription/i);
  await expect(main.getByRole("button", { name: /renvoyer|r[ée]exp[ée]dier/i })).toHaveCount(0);
  await expectNoAuthenticatedSurface(page);
  rejection.status = 401;
  rejection.code = "invalid_credentials";
  let genericMessage: string | null = null;
  for (const address of ["wrong-password@example.invalid", "unknown-address@example.invalid"]) {
    await submitPassword(page, address);
    const alert = main.getByRole("alert", { name: "Connexion impossible" });
    await expect(alert).toContainText("L’adresse e-mail ou le mot de passe est incorrect.");
    if (genericMessage === null) genericMessage = await alert.textContent();
    else expect(await alert.textContent()).toBe(genericMessage);
    await expect(main.getByRole("button", { name: /renvoyer|r[ée]exp[ée]dier/i })).toHaveCount(0);
    await expect(page.getByLabel("Mot de passe", { exact: true })).toHaveValue("");
    await expectNoAuthenticatedSurface(page);
  }
  expect(calls.passwords).toBe(3);
  expect(calls.resends).toBe(0);
  expect(calls.unexpected).toEqual([]);
});
