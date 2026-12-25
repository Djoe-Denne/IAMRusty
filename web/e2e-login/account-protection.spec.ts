import { expect, test, type Page } from "./coverageFixture.ts";
import { calculateThumbprint } from "dpop";

test.use({ trace: "off", screenshot: "off" });

const user = { id: "61cf918a-419e-48dd-9b25-2c8321f06e90", username: "Camille", email: "camille@example.invalid", avatar_url: null };
const addressId = "e80c7ce6-b0dd-45df-8a0f-1e4c9130d3f0";
const setupId = "be5619a2-ff0d-4c15-a046-287db5c00147";
const demoCode = "R".repeat(43);
const emailProof = "V".repeat(43);

function object(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

// Only UI state is simulated here. Native and hosted tests own writer and gateway evidence.
async function fixture(page: Page, scenario: "mail" | "notice" | "replace" | "recover") {
  const observed = { requests: 0, confirmations: 0, accountReads: 0, signIns: 0, changes: [] as string[] };
  let key = "";
  let destination = "/";
  let signedIn = false;
  await page.route("**/iam/api/**", async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname.slice("/iam/api/".length);
    const body: unknown = request.postData() ? request.postDataJSON() : {};
    if (!object(body)) throw new Error("Missing UI fixture request");
    if (path === "browser/challenge" || path === "browser/session-challenge") {
      const established = path === "browser/session-challenge";
      if (established && !signedIn) return route.fulfill({ status: 403 });
      if (body.operation === "password") {
        const jwk = body.public_jwk;
        if (!object(jwk) || jwk.kty !== "EC" || typeof jwk.x !== "string" || typeof jwk.y !== "string") {
          throw new Error("Missing browser public key");
        }
        const publicKey = await crypto.subtle.importKey("jwk", { kty: "EC", crv: "P-256", x: jwk.x, y: jwk.y },
          { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
        key = await calculateThumbprint(publicKey);
      }
      const nonce = Buffer.from(crypto.getRandomValues(new Uint8Array(established ? 73 : 32))).toString("base64url");
      return route.fulfill({ json: { nonce, key_id: key, server_time: Math.floor(Date.now() / 1000), expires_in: 60 } });
    }
    expect(await request.headerValue("dpop")).toBeTruthy();
    if (path === "browser/password") {
      observed.signIns += 1;
      destination = String(body.return_to);
      if (scenario === "recover" || (scenario === "replace" && observed.signIns === 2)) {
        return route.fulfill({ status: 202, json: { state: "mfa_required", method: "totp" } });
      }
      signedIn = true;
      return route.fulfill({ json: { state: "authenticated", user, return_to: destination, recommend_totp: scenario === "notice" } });
    }
    if (path === "browser/mfa" && !body.action) {
      expect(scenario).toBe("replace");
      signedIn = true;
      return route.fulfill({ json: { state: "authenticated", user, return_to: destination } });
    }
    if (path === "browser/account") {
      observed.accountReads += 1;
      return route.fulfill({ json: { ...user, github_linked: false } });
    }
    if (path === "browser/renew") return route.fulfill({ status: 204 });
    if (path === "me/totp") {
      return route.fulfill({ json: { enabled: scenario === "replace", enrollment_available: scenario !== "replace" } });
    }
    if (path === "me/email-addresses") return route.fulfill({ json: [
      { id: user.id, email: user.email, is_primary: true, is_verified: true },
      { id: addressId, email: "camille.travail@example.invalid", is_primary: false, is_verified: false },
    ] });
    if (path === "me/email-verification/request") {
      expect(body).toEqual({ address_id: addressId });
      observed.requests += 1;
      return route.fulfill({ status: observed.requests === 1 ? 202 : 429 });
    }
    if (path === "me/email-verification/confirm") {
      expect(body.token).toBe(emailProof);
      observed.confirmations += 1;
      return route.fulfill({ status: observed.confirmations === 1 ? 404 : 204 });
    }
    if (path === "browser/authenticator" || path === "browser/mfa") {
      observed.changes.push(String(body.action));
      expect(path).toBe(scenario === "replace" ? "browser/authenticator" : "browser/mfa");
      if (body.action === "request") return route.fulfill({ status: 201, json: { request_id: setupId } });
      if (body.action === "recover" && body.recovery_code !== demoCode) {
        return route.fulfill({ status: 400, json: { error: { code: "invalid_code", message: "Invalid" } } });
      }
      if (body.action === "begin" || body.action === "recover") {
        if (body.action === "begin") expect(body.request_id).toBe(setupId);
        return route.fulfill({ status: 201, json: {
          enrollment_id: setupId,
          otpauth_uri: `otpauth://totp/oodhive:Camille?secret=${"A".repeat(32)}&issuer=oodhive&algorithm=SHA1&digits=6&period=30`,
        } });
      }
      expect(body.enrollment_id).toBe(setupId);
      if (body.action === "cancel") return route.fulfill({ json: { state: "cancelled" } });
      expect(body.action).toBe("confirm");
      return route.fulfill({ json: { recovery_code: "N".repeat(43) } });
    }
    throw new Error("Unexpected account request");
  });
  return observed;
}

async function signIn(page: Page) {
  await page.locator('input[name="email"]').fill(user.email);
  await page.locator('input[name="password"]').fill("synthetic-demo-only");
  await page.getByRole("button", { name: "Se connecter", exact: true }).click();
}

test("008: opening a link is passive, a refusal is neutral, and retry requires explicit confirmation", { tag: ["@STORY-008"] }, async ({ page }) => {
  const observed = await fixture(page, "mail");
  await page.goto(`/account/settings#${emailProof}`);
  await page.getByRole("link", { name: "Se connecter", exact: true }).last().click();
  expect(page.url()).not.toContain(emailProof);
  await signIn(page);
  await expect(page).toHaveURL(/\/account\/settings$/);
  const confirm = page.getByRole("button", { name: "Confirmer l’adresse" });
  await expect(confirm).toHaveCount(0);
  // Verification tokens are never persisted in browser storage; reopen the email link.
  await page.goto(`/account/settings#${emailProof}`);
  await expect(confirm).toBeVisible();
  expect(observed.confirmations).toBe(0);
  await confirm.click();
  await expect(page.getByRole("alert")).toContainText("Ce lien ne peut pas");
  await expect(page.getByText("camille.travail@example.invalid")).toHaveCount(0);
  await page.getByRole("link", { name: "Utiliser un autre compte" }).click();
  await signIn(page);
  await expect(page).toHaveURL(/\/account\/settings$/);
  await expect(confirm).toHaveCount(0);
  await page.goto(`/account/settings#${emailProof}`);
  await confirm.click();
  await expect(page.getByText("Adresse e-mail vérifiée.")).toBeVisible();
  expect(observed.confirmations).toBe(2);
  expect(observed.requests).toBe(0);
  await page.reload();
  await expect(page.getByText(user.email, { exact: true })).toBeVisible();
  await expect(confirm).toHaveCount(0);
});

test("008: the saved address list requests only the chosen unverified address", { tag: ["@STORY-008"] }, async ({ page }) => {
  const observed = await fixture(page, "mail");
  await page.goto("/login?return_to=%2Faccount%2Fsettings");
  await signIn(page);
  await page.getByRole("button", { name: "Afficher mes adresses" }).click();
  await expect(page.getByRole("button", { name: /^Envoyer un lien de vérification :/ })).toHaveCount(1);
  await page.getByRole("button", { name: "Envoyer un lien de vérification : camille.travail@example.invalid" }).click();
  await expect(page.getByText(/Demande enregistrée/)).toBeVisible();
  expect(observed.requests).toBe(1);
  await page.getByRole("button", { name: /^Renvoyer le lien/ }).click();
  await expect(page.getByText(/Patiente une minute/)).toBeVisible();
  expect(observed.requests).toBe(2);
  expect(observed.confirmations).toBe(0);
});

test("008: a new fragment supersedes the open prompt; leaving settings drops it", { tag: ["@STORY-008"] }, async ({ page }) => {
  const observed = await fixture(page, "mail");
  await page.goto("/login?return_to=%2Faccount%2Fsettings");
  await signIn(page);
  await expect(page.getByText(user.email, { exact: true })).toBeVisible();
  const confirm = page.getByRole("button", { name: "Confirmer l’adresse" });
  for (const fragment of ["P".repeat(43), emailProof]) {
    await page.evaluate(value => { window.location.hash = value; }, fragment);
    await expect(page).toHaveURL(/\/account\/settings$/);
    await expect(confirm).toBeVisible();
    expect(observed.confirmations).toBe(0);
  }
  await confirm.click();
  await expect(page.getByRole("alert")).toContainText("Ce lien ne peut pas");
  await page.getByRole("link", { name: "oodhive", exact: true }).click();
  await expect(page.getByRole("link", { name: "Paramètres du compte" })).toBeVisible();
  await page.goBack();
  await expect(page.getByText(user.email, { exact: true })).toBeVisible();
  await expect(confirm).toHaveCount(0);
  await expect(page.getByText(/Ce lien ne peut pas/)).toHaveCount(0);
  expect(observed.confirmations).toBe(1);
  expect(observed.requests).toBe(0);
});

test("009: a nonblocking recommendation leads to activation without activating the factor", { tag: ["@STORY-009"] }, async ({ page }) => {
  await fixture(page, "notice");
  await page.goto("/login");
  await signIn(page);
  await expect(page.getByText("Renforce la protection de ton compte")).toBeVisible();
  await expect(page.getByRole("link", { name: "Paramètres du compte" })).toBeVisible();
  await page.getByRole("link", { name: "Activer la double authentification" }).click();
  await expect(page.getByRole("heading", { name: "Double authentification" })).toBeFocused();
  await expect(page.getByRole("button", { name: "Activer la double authentification" })).toBeVisible();
  await page.goBack();
  await expect(page.getByText("Connecté en tant que Camille")).toBeVisible();
  await expect(page.getByText("Renforce la protection de ton compte")).toHaveCount(0);
});

test("009: not now dismisses the notice and leaves the account accessible without activation", { tag: ["@STORY-009"] }, async ({ page }) => {
  const observed = await fixture(page, "notice");
  await page.goto("/login");
  await signIn(page);
  await page.getByRole("button", { name: "Pas maintenant" }).click();
  await expect(page.getByText("Renforce la protection de ton compte")).toHaveCount(0);
  await page.getByRole("link", { name: "Paramètres du compte" }).click();
  await expect(page.getByText(user.email, { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Activer la double authentification" })).toBeVisible();
  await expect(page.getByText("Renforce la protection de ton compte")).toHaveCount(0);
  expect(observed.changes).toEqual([]);
  expect(observed.signIns).toBe(1);
});

test("013: going back from sign-in does not start setup on the original session", { tag: ["@STORY-013"] }, async ({ page }) => {
  const observed = await fixture(page, "replace");
  await page.goto("/login?return_to=%2Faccount%2Fsettings");
  await signIn(page);
  const start = page.getByRole("button", { name: /Me reconnecter pour changer/ });
  await start.click();
  await expect(page.locator('input[name="email"]')).toBeVisible();
  await page.goBack();
  await expect(start).toBeVisible();
  await expect(page.getByRole("button", { name: "Configurer la nouvelle application" })).toHaveCount(0);
  expect(observed.changes).toEqual(["request"]);
});

async function checkSelectable(page: Page, name: string, length: number) {
  const field = page.getByRole("textbox", { name, exact: true });
  await expect(field).toHaveJSProperty("readOnly", true);
  await field.focus();
  await field.press("ControlOrMeta+a");
  expect(await field.evaluate((element: HTMLTextAreaElement) =>
    element.selectionEnd - element.selectionStart)).toBe(length);
}

test("013: reauthenticate with the old app before confirming the new one", { tag: ["@STORY-013"] }, async ({ page }) => {
  const observed = await fixture(page, "replace");
  await page.goto("/login?return_to=%2Faccount%2Fsettings");
  await signIn(page);
  await expect(page.getByRole("button", { name: /Me reconnecter pour changer/ })).toBeVisible();
  await page.getByRole("button", { name: /Me reconnecter pour changer/ }).click();
  await signIn(page);
  expect(observed.changes).toEqual(["request"]);
  await page.locator('input[name="code"]').fill("012345");
  await page.getByRole("button", { name: "Vérifier le code" }).click();
  await page.getByRole("button", { name: "Configurer la nouvelle application" }).click();
  await expect(page.locator('input[name="new-app-code"]')).toBeVisible();
  await expect(page.getByText(/6 chiffres, 30 secondes, SHA-1/)).toBeVisible();
  await checkSelectable(page, "Clé de configuration", 32);
  await page.locator('input[name="new-app-code"]').fill("123456");
  await page.getByRole("button", { name: "Confirmer la nouvelle application" }).click();
  await expect(page.getByText(/Application remplacée/)).toBeVisible();
  await checkSelectable(page, "Nouveau code de secours", 43);
  await page.getByRole("button", { name: "J’ai enregistré mon code" }).click();
  expect(observed.changes).toEqual(["request", "begin", "confirm"]);
  await expect(page.getByRole("heading", { name: "Paramètres du compte" })).toBeVisible();
});

test("014: a lost app requires a backup and confirmation, then normal sign-in", { tag: ["@STORY-014"] }, async ({ page }) => {
  const observed = await fixture(page, "recover");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/login");
  await signIn(page);
  await page.getByRole("button", { name: /Je n’ai plus accès/ }).click();
  const input = page.locator('input[name="recovery-code"]');
  await expect(input).toBeVisible();
  await expect(page.getByText(/dernier code de secours/)).toBeVisible();
  await input.fill("unavailable");
  await page.getByRole("button", { name: "Vérifier le code de secours" }).click();
  await expect(page.getByRole("alert")).toContainText("non valide ou déjà utilisé");
  await expect(input).toHaveValue("");
  await input.fill(demoCode);
  await page.getByRole("button", { name: "Vérifier le code de secours" }).click();
  await page.locator('input[name="new-app-code"]').fill("543210");
  await page.getByRole("button", { name: "Confirmer la nouvelle application" }).click();
  await expect(page.getByText(/Toutes les sessions ont pris fin/)).toBeVisible();
  await expect(page.getByRole("img", { name: /QR code/ })).toHaveCount(0);
  await checkSelectable(page, "Nouveau code de secours", 43);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.getByRole("button", { name: "J’ai enregistré mon code" }).click();
  await expect(page.locator('input[name="email"]')).toBeVisible();
  expect(observed.accountReads).toBe(0);
  expect(observed.changes).toEqual(["recover", "recover", "confirm"]);
});
