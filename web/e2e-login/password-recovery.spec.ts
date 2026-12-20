import { expect, test, type Page } from "./coverageFixture.ts";

// STORY-003: public recovery UI contract, not real IAM/mail/session proof.
// Synthetic recovery values must not enter screenshots or traces.
test.use({ trace: "off", screenshot: "off" });

const token = "synthetic-password-recovery-token-42";
const newPassword = "Synthetic-Recovery-42!";
const knownEmail = "recovery-known@example.invalid";
const unknownEmail = "recovery-unknown@example.invalid";
const genericMessage = "If an account with that email exists, a password reset link has been sent.";

async function recoveryFixture(
  page: Page,
  rejection?: "token_expired" | "token_already_used",
  confirmRefusal?: "token_expired" | "validation_failed",
  firstValidation?: { status: number; json: unknown },
) {
  const calls = { emails: [] as string[], validate: 0, confirm: 0, unexpected: [] as string[] };
  await page.route("**/iam/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    expect(await request.headerValue("authorization"), "Recovery must be anonymous").toBeNull();
    expect(await request.headerValue("cookie"), "Recovery must not transport session credentials").toBeNull();
    expect(await request.headerValue("referer"), "Recovery must omit its referrer").toBeNull();
    const path = url.pathname;
    if (path === "/iam/api/auth/password/reset-request") {
      expect(request.method()).toBe("POST");
      expect(url.search).toBe("");
      const body: unknown = request.postDataJSON();
      expect([ { email: knownEmail }, { email: unknownEmail } ]).toContainEqual(body);
      if (typeof body !== "object" || body === null || !("email" in body) || typeof body.email !== "string")
        throw new Error("Missing synthetic recovery email");
      calls.emails.push(body.email);
      // password_reset.rs request_password_reset: identical known/unknown envelope.
      await route.fulfill({ status: 200, json: { message: genericMessage } });
      return;
    }
    if (path === "/iam/api/auth/password/reset-validate") {
      expect(request.method()).toBe("POST");
      expect(url.search).toBe("");
      expect(request.postDataJSON()).toEqual({ token });
      calls.validate += 1;
      if (firstValidation && calls.validate === 1) {
        await route.fulfill(firstValidation);
        return;
      }
      // error.rs password_reset_validate_failed; ErrorDetails uses error_code.
      await route.fulfill(rejection ? {
        status: 400,
        json: { error: { error_code: rejection, message: "Invalid or expired reset token", status: 400 } },
      } : {
        status: 200,
        json: { valid: true, message: "Reset token is valid", email: "r***@example.invalid" },
      });
      return;
    }
    if (path === "/iam/api/auth/password/reset-confirm") {
      expect(rejection, "Rejected links must never change a password").toBeUndefined();
      expect(request.method()).toBe("POST");
      expect(url.search).toBe("");
      expect(request.postDataJSON()).toEqual({ token, new_password: newPassword });
      calls.confirm += 1;
      await route.fulfill(confirmRefusal ? {
        status: 400,
        json: { error: { error_code: confirmRefusal, message: "Reset refused", status: 400 } },
      } : {
        status: 200, json: { message: "Password has been successfully reset" },
      });
      return;
    }
    calls.unexpected.push(`${request.method()} ${path}`);
    await route.fulfill({ status: 401, json: { error: { error_code: "session_unavailable", message: "Unavailable", status: 401 } } });
  });
  return calls;
}

function acknowledgement(page: Page) {
  return page.getByRole("main").getByRole("status").or(page.getByRole("main").getByRole("alert")).filter({
    hasText: /(?:si|if).*(?:adresse|mail|compte)|demande.*(?:enregistr|prise|envoy)|(?:mail|lien).*(?:envoy|sent)/i,
  });
}

async function submitRequest(page: Page, email: string) {
  await page.getByRole("main").getByLabel(/e-?mail|adresse [ée]lectronique/i).fill(email);
  await page.getByRole("main").getByRole("button", { name: /envoyer|demander|recevoir/i }).click();
  await expect(acknowledgement(page)).toBeVisible();
  return (await acknowledgement(page).innerText()).trim();
}

async function expectAnonymous(page: Page) {
  await expect(page.getByRole("button", { name: /se d[ée]connecter/i })).toHaveCount(0);
  const cookies = await page.context().cookies();
  expect(cookies.filter((cookie) => /^__Host-oodhive_(session|login)$/.test(cookie.name)),
    "Recovery never establishes a session or pending sign-in").toEqual([]);
}

test("STORY-003: login offers the public forgotten-password entry", { tag: ["@STORY-003"] }, async ({ page }) => {
  const calls = await recoveryFixture(page);
  await page.goto("/login");
  const entry = page.getByRole("link", { name: "Mot de passe oublié ?", exact: true });
  await expect(entry).toBeVisible();
  await expect(entry).toHaveAttribute("href", "/reset-password");
  await entry.click();
  await expect(page).toHaveURL(/\/reset-password$/);
  await expect(page.getByRole("main").getByLabel(/e-?mail|adresse [ée]lectronique/i)).toBeVisible();
  expect(calls.validate).toBe(0);
  expect(calls.unexpected).toEqual([]);
  await expectAnonymous(page);
});

test("STORY-003: direct anonymous requests acknowledge known and unknown emails identically", { tag: ["@STORY-003"] }, async ({ page }) => {
  const calls = await recoveryFixture(page);
  await page.goto("/reset-password");
  const knownAcknowledgement = await submitRequest(page, knownEmail);
  await page.goto("/reset-password");
  const unknownAcknowledgement = await submitRequest(page, unknownEmail);
  expect(unknownAcknowledgement, "Public feedback must not reveal account existence").toBe(knownAcknowledgement);
  expect(calls.emails).toEqual([knownEmail, unknownEmail]);
  expect(calls.validate).toBe(0);
  expect(calls.confirm).toBe(0);
  expect(calls.unexpected).toEqual([]);
  await expectAnonymous(page);
});

test("STORY-003: valid link changes the password and invites separate sign-in", { tag: ["@STORY-003"] }, async ({ page }) => {
  const calls = await recoveryFixture(page);
  await page.goto(`/reset-password#${new URLSearchParams({ token })}`);
  const main = page.getByRole("main");
  await main.getByLabel(/^nouveau mot de passe$/i).fill(newPassword);
  await expect(page).toHaveURL(/\/reset-password$/);
  // A repeated-password field is optional in the agreed public contract.
  const repeat = main.getByLabel(/confirm.*mot de passe|r[ée]p[ée]t.*mot de passe/i);
  if (await repeat.count()) await repeat.fill(newPassword);
  await main.getByRole("button", { name: /r[ée]initialiser|modifier|changer|enregistrer/i }).click();
  await expect(main.getByRole("status").or(main.getByRole("alert"))).toContainText(
    /mot de passe.*(?:r[ée]initialis[ée]|modifi[ée]|chang[ée])|(?:r[ée]initialisation|modification).*(?:r[ée]ussi|effectu[ée])/i,
  );
  const signIn = main.getByRole("link", { name: /se connecter|connexion/i });
  await expect(signIn).toBeVisible();
  await expect(signIn).toHaveAttribute("href", "/login");
  expect(new URL(page.url()).pathname, "Success must not automatically navigate to sign-in").toBe("/reset-password");
  expect(calls.validate).toBe(1);
  expect(calls.confirm).toBe(1);
  expect(calls.emails).toEqual([]);
  await expectAnonymous(page);
  await signIn.click();
  await expect(page).toHaveURL(/\/login$/);
  await expect(page.getByLabel(/mot de passe/i)).toBeVisible();
  expect(calls.unexpected, "Recovery must not sign in, refresh or admit an account").toEqual([]);
  await expectAnonymous(page);
});

for (const [label, invalidResponse] of [
  ["empty envelope", { status: 400, json: {} }],
  ["invalid envelope", { status: 422, json: [] }],
  ["unknown error code", {
    status: 400,
    json: { error: { error_code: "unexpected_failure", message: "Unexpected", status: 400 } },
  }],
] as const) {
  test(`STORY-003: ${label} keeps the recovery link retryable`, { tag: ["@STORY-003"] }, async ({ page }) => {
    const calls = await recoveryFixture(page, undefined, undefined, invalidResponse);
    await page.goto(`/reset-password#${new URLSearchParams({ token })}`);
    const main = page.getByRole("main");
    await expect(main.getByRole("alert")).toContainText(/indisponible/i);
    await expect(page).toHaveURL(/\/reset-password$/);
    await main.getByRole("button", { name: "Réessayer", exact: true }).click();
    await expect(main.getByLabel("Nouveau mot de passe", { exact: true })).toBeVisible();
    expect(calls.validate).toBe(2);
    expect(calls.confirm).toBe(0);
    expect(calls.emails).toEqual([]);
    await expectAnonymous(page);
  });
}

test("STORY-003: a link that expires during password entry still offers another request", { tag: ["@STORY-003"] }, async ({ page }) => {
  const calls = await recoveryFixture(page, undefined, "token_expired");
  await page.goto(`/reset-password#${new URLSearchParams({ token })}`);
  const main = page.getByRole("main");
  await main.getByLabel("Nouveau mot de passe", { exact: true }).fill(newPassword);
  await main.getByRole("button", { name: "Réinitialiser le mot de passe", exact: true }).click();
  await expect(main.getByRole("alert")).toContainText(/expiré/i);
  await expect(main.getByRole("link", { name: "Se connecter", exact: true })).toHaveCount(0);
  await main.getByRole("link", { name: "Demander un nouveau lien", exact: true }).click();
  await submitRequest(page, knownEmail);
  expect(calls.confirm).toBe(1);
  expect(calls.unexpected).toEqual([]);
  await expectAnonymous(page);
});

test("STORY-003: invalid new-password feedback keeps the valid link usable", { tag: ["@STORY-003"] }, async ({ page }) => {
  const calls = await recoveryFixture(page, undefined, "validation_failed");
  await page.goto(`/reset-password#${new URLSearchParams({ token })}`);
  const main = page.getByRole("main");
  const password = main.getByLabel("Nouveau mot de passe", { exact: true });
  await password.fill(newPassword);
  await main.getByRole("button", { name: "Réinitialiser le mot de passe", exact: true }).click();
  await expect(main.getByRole("alert")).toContainText(/nouveau mot de passe.*critères/i);
  await expect(password).toBeFocused();
  await expect(main.getByRole("link", { name: "Demander un nouveau lien", exact: true })).toHaveCount(0);
  expect(calls.confirm).toBe(1);
  expect(calls.unexpected).toEqual([]);
});

test("STORY-003: duplicate tokens in a fragment do not reach IAM", { tag: ["@STORY-003"] }, async ({ page }) => {
  const calls = await recoveryFixture(page);
  await page.goto("/reset-password#token=synthetic-first&token=synthetic-second");
  const main = page.getByRole("main");
  await expect(main.getByRole("link", { name: "Demander un nouveau lien", exact: true })).toBeVisible();
  expect(calls.validate).toBe(0);
  expect(calls.confirm).toBe(0);
  expect(calls.unexpected).toEqual([]);
});

for (const rejection of ["token_expired", "token_already_used"] as const) {
  test(`STORY-003: ${rejection} offers a direct anonymous request without changing the password`, { tag: ["@STORY-003"] }, async ({ page }) => {
    const calls = await recoveryFixture(page, rejection);
    await page.goto(`/reset-password#${new URLSearchParams({ token })}`);
    const main = page.getByRole("main");
    await expect(main.getByRole("alert")).toContainText(/expir[ée]|utilis[ée]|plus valide|invalide/i);
    await expect(main.getByLabel(/^nouveau mot de passe$/i)).toHaveCount(0);
    const requestAction = main.getByRole("link", { name: /nouveau lien|nouvelle demande|demander.*lien|renvoyer|r[ée]essayer/i })
      .or(main.getByRole("button", { name: /nouveau lien|nouvelle demande|demander.*lien|renvoyer|r[ée]essayer/i }));
    await expect(requestAction).toBeVisible();
    await requestAction.click();
    expect(new URL(page.url()).pathname, "A rejected link must not force sign-in").toBe("/reset-password");
    await expect(main.getByLabel(/e-?mail|adresse [ée]lectronique/i)).toBeFocused();
    await submitRequest(page, knownEmail);
    expect(calls.emails).toEqual([knownEmail]);
    expect(calls.validate).toBe(1);
    expect(calls.confirm).toBe(0);
    expect(calls.unexpected).toEqual([]);
    await expectAnonymous(page);
  });
}
