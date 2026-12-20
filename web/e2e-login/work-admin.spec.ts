import { expect, test, type Page } from "./coverageFixture.ts";
import { calculateThumbprint } from "dpop";
import { makeContractWorkReceipt, verifyCompactDpopProof } from "../tooling/contract-twin/validator.ts";
import { profiles } from "./profiles";

// UI fixtures only. Hosted tests own IAM, gateway, directory and writer evidence.
test.use({ trace: "off", screenshot: "off" });

const user = { id: "61cf918a-419e-48dd-9b25-2c8321f06e90", username: "Camille", email: "camille@example.invalid", avatar_url: null };
const org = "7f078991-da14-4361-a6ee-aef89875b287";
const registration = "ba6366fb-2cf1-4bfc-94e3-7ae5caf21e1e";
const connection = "33e779e7-9fc6-4d02-84b5-ade278029d2f";
const firstConnection = "9bac8dff-eab3-4868-89e9-99c3ca8dff39";
const testId = "d14acf14-637b-45ab-9328-1b9f1fb24236";
const pagePath = `/work-connections/${org}`;
const base = `/hive/api/organizations/${org}/work-connections`;
const callback = "/work-connections/test/complete";
const entry = "w".repeat(43);

function object(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

// Owner review is opt-in. Never capture sign-in, provider navigation, or an issued reference.
async function review(page: Page, profile: string, screen: string) {
  if (process.env.WORK_ADMIN_REVIEW !== "1") return;
  const previous = page.viewportSize();
  for (const width of [360, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    await page.evaluate(async () => { await document.fonts.ready; });
    await expect(page.locator("main")).toHaveAttribute("data-appearance", profile);
    await expect(page.getByRole("button", { name: "Copier le lien de connexion" })).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({
      path: test.info().outputPath(`${profile}-${screen}-${String(width)}.png`), fullPage: true, animations: "disabled",
    });
  }
  if (previous) await page.setViewportSize(previous);
}

async function fixture(page: Page, active = false) {
  let key = "";
  let signerKey: CryptoKey | undefined;
  const targets = new Map<string, string>();
  const observed = {
    mutations: 0, finishes: 0, enabled: 0, denied: false, conflict: false, uncertain: false, removed: false, reads: 0,
    unavailable: false, withdrawalStatus: 200,
  };
  await page.route("**/iam/api/**", async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    const body: unknown = request.postData() ? request.postDataJSON() : {};
    if (!object(body)) throw new Error("Missing browser request");
    if (path.endsWith("/challenge") || path.endsWith("/session-challenge")) {
      if (body.operation === "password") {
        const jwk = body.public_jwk;
        if (!object(jwk) || typeof jwk.x !== "string" || typeof jwk.y !== "string") throw new Error("Missing signer");
        const publicKey = await crypto.subtle.importKey("jwk", { kty: "EC", crv: "P-256", x: jwk.x, y: jwk.y },
          { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
        signerKey = publicKey;
        key = await calculateThumbprint(publicKey);
      }
      const nonce = Buffer.from(crypto.getRandomValues(new Uint8Array(path.endsWith("session-challenge") ? 73 : 32))).toString("base64url");
      if (body.operation === "request") targets.set(nonce, `${String(body.method)} ${String(body.target)}`);
      if (body.operation === "enterprise_test_start") targets.set(nonce, "POST /iam/api/browser/enterprise/test/start");
      return route.fulfill({ json: { nonce, key_id: key, server_time: Math.floor(Date.now() / 1000), expires_in: 60 } });
    }
    if (path.endsWith("/password")) return route.fulfill({ json: { state: "authenticated", user, return_to: "/" } });
    if (path.endsWith("/account")) return route.fulfill({ json: { ...user, github_linked: false } });
    if (path.endsWith("/renew")) return route.fulfill({ status: 204 });
    if (path.endsWith("/enterprise/test/start")) {
      expect(body).toEqual({ test_id: testId });
      await proof(request.headers().dpop, request.url(), request.method());
      return route.fulfill({ json: { authorization_url: "https://directory.invalid/authorize" } });
    }
    return route.fulfill({ status: 403 });
  });
  async function proof(token: string | undefined, url: string, method: string) {
    const part = token?.split(".")[1];
    if (!part || !signerKey) throw new Error("Missing proof");
    const claims: unknown = JSON.parse(Buffer.from(part, "base64url").toString("utf8"));
    if (!object(claims) || typeof claims.nonce !== "string") throw new Error("Missing nonce");
    expect(targets.get(claims.nonce)).toBe(`${method} ${new URL(url).pathname}`);
    await verifyCompactDpopProof({
      proofHeader: token,
      expectedKey: signerKey,
      expectedNonce: claims.nonce,
      expectedMethod: method,
      expectedUrl: url,
    });
    targets.delete(claims.nonce);
  }
  let version = active ? 4 : 0;
  let status = "untested";
  let state = active ? "enabled" : "inactive";
  let saved: ReturnType<typeof makeContractWorkReceipt> | undefined;
  let reference: string | undefined;
  await page.route("**/hive/api/**", async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    await proof(request.headers().dpop, request.url(), request.method());
    expect(path.startsWith(base)).toBe(true);
    expect(request.headers().authorization).toBeUndefined();
    if (observed.denied) return route.fulfill({ status: 403 });
    const reply = (json: unknown, code = 200) => route.fulfill({
      status: code, headers: { "cache-control": "no-store", etag: `"${String(version)}"` }, json,
    });
    const policy = {
      registration_id: registration, connection_id: connection, label: "Annuaire", version,
      revision: 1, generation: observed.enabled, configuration_version: 1, state,
      active_revision: state === "enabled" ? 1 : null, test_status: status,
    };
    if (request.method() === "GET") {
      if (observed.unavailable) return route.fulfill({ status: 503 });
      const first = { ...policy, connection_id: firstConnection, registration_id: firstConnection, label: "Autre annuaire",
        active_revision: null, test_status: "untested", state: "inactive" };
      if (path === base) return reply(version ? { registrations: [], connections: observed.removed ? [first] : [first, policy] } : {
        registrations: [{ registration_id: registration, protocol: "ldap", default_version: 1, configuration_versions: [1] }],
        connections: [],
      });
      if (saved && path === `${base}/operations/${saved.operation_id}`) return reply(saved);
      observed.reads += 1;
      if (path === `${base}/${firstConnection}`) return reply({ ...first, configuration_versions: [1], history: [] });
      expect(path).toBe(`${base}/${connection}`);
      return reply({ ...policy, configuration_versions: [1], history: [{ ...policy, at: 1797225600 }] });
    }
    observed.mutations += 1;
    const operation = request.headers()["idempotency-key"];
    if (!operation || !/^[0-9a-f-]{36}$/.test(operation)) throw new Error("Missing idempotency key");
    const body: unknown = request.postDataJSON();
    if (path.startsWith(`${base}/references`)) {
      expect(request.headers()["if-match"]).toBeUndefined();
      if (path === `${base}/references`) {
        reference = operation;
        return reply({ reference_id: operation, status: "issued", entry }, 201);
      }
      expect(operation).toBe(reference);
      expect(path).toBe(`${base}/references/${operation}/revoke`);
      if (observed.withdrawalStatus !== 200) return route.fulfill({ status: observed.withdrawalStatus });
      return reply({ reference_id: operation, status: "revoked" });
    }
    expect(request.headers()["if-match"]).toBe(version ? `"${String(version)}"` : undefined);
    if (observed.conflict) return route.fulfill({ status: 409 });
    version += 1;
    const receipt = { operation_id: operation, connection_id: connection, version, generation: observed.enabled };
    if (path === base) {
      expect(body).toEqual({ registration_id: registration, label: "Annuaire" });
      return reply(makeContractWorkReceipt({ ...receipt, fact: "created" }), 201);
    }
    if (path === `${base}/${connection}/test`) {
      expect(body).toEqual({ revision: 1 });
      status = "pending";
      return reply(makeContractWorkReceipt({
        ...receipt, fact: "test_started", test_id: testId, expires_at: Math.floor(Date.now() / 1000) + 300,
      }), 202);
    }
    if (path === `${base}/${connection}/tests/${testId}/finish`) {
      observed.finishes += 1;
      status = "verified";
      return reply({ status });
    }
    if (path.endsWith("/enable")) {
      expect(status).toBe("verified");
      observed.enabled += 1;
      status = "untested";
      state = "enabled";
      saved = makeContractWorkReceipt({ ...receipt, generation: observed.enabled, fact: "enabled" });
      return observed.uncertain ? route.fulfill({ status: 503 }) : reply(saved);
    }
    expect(path).toBe(`${base}/${connection}/suspend`);
    status = "untested";
    state = "suspended";
    return reply(makeContractWorkReceipt({ ...receipt, fact: "suspended" }));
  });
  await page.goto("/login");
  await page.locator('input[name="email"]').fill(user.email);
  await page.locator('input[name="password"]').fill("synthetic-demo-only");
  await page.getByRole("button", { name: "Se connecter", exact: true }).click();
  await page.waitForURL(/\/$/);
  const location = new URL(callback, page.url()).href;
  await page.route("https://directory.invalid/authorize", route =>
    route.fulfill({ status: 303, headers: { location } }));
  return observed;
}

for (const profile of profiles) {
  test(`024.02: ${profile.name} — Test, receipt recovery, sharing and suspension`, { tag: ["@STORY-024.02"] }, async ({ page }) => {
    const observed = await fixture(page);
    await page.evaluate(id => { localStorage.setItem("oodhive.appearance", id); }, profile.id);
    await page.setViewportSize({ width: 360, height: 800 });
    await page.goto("/work-connections");
    await page.getByLabel("Identifiant de l’organisation").fill("organisation");
    await expect(page.getByText(/Format invalide/)).toBeVisible();
    await expect(page.getByRole("button", { name: "Ouvrir l’organisation" })).toBeDisabled();
    await review(page, profile.id, "invalid-organization");
    await page.getByLabel("Identifiant de l’organisation").fill(org);
    await review(page, profile.id, "organization");
    await page.getByLabel("Identifiant de l’organisation").press("Enter");
    await page.getByLabel("Nom affiché").fill("Annuaire");
    await review(page, profile.id, "create");
    const button = (name: string) => page.getByRole("button", { name, exact: true });
    await page.getByLabel("Nom affiché").press("Enter");
    const heading = page.getByRole("heading", { name: "Annuaire", exact: true });
    await expect(heading).toBeFocused();
    await expect(button("Activer la révision 1")).toBeDisabled();
    const selector = page.getByRole("combobox", { name: "Connexion", exact: true });
    await expect(page.getByText("Brouillon créé.")).toBeVisible();
    await selector.selectOption(firstConnection);
    await expect(page.getByRole("heading", { name: "Autre annuaire" })).toBeFocused();
    await expect(page.getByText("Brouillon créé.")).toHaveCount(0);
    await selector.selectOption(connection);
    await expect(heading).toBeFocused();
    await expect(page.locator("main")).toHaveAttribute("data-appearance", profile.id);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await review(page, profile.id, "draft");
    await page.keyboard.press("Tab");
    await expect(button("Tester la connexion")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(callback);
    await expect(button("Terminer le test")).toBeFocused();
    const reviewed = page.locator("main p").filter({ hasText: /^Connexion\s*:/ });
    await expect(reviewed).toHaveText(`Connexion : ${connection}`);
    await expect(reviewed).toBeVisible();
    await expect(page.locator("main")).not.toContainText(firstConnection);
    await review(page, profile.id, "return");
    expect(observed.finishes).toBe(0);
    await page.keyboard.press("Enter");
    await expect(page.getByText(/Test réussi/)).toBeVisible();
    await review(page, profile.id, "verified");
    await expect(page.getByRole("link", { name: "Retour à l’organisation" })).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(heading).toBeFocused();
    await expect(page.getByRole("combobox", { name: "Connexion", exact: true })).toHaveValue(connection);
    await expect(button("Activer la révision 1")).toBeEnabled();
    await review(page, profile.id, "ready-to-activate");
    await page.setViewportSize({ width: 1280, height: 900 });
    observed.uncertain = true;
    await button("Activer la révision 1").press("Enter");
    await expect(button("Vérifier le reçu")).toBeFocused();
    await expect(page.getByText(/Activation non confirmée/)).toBeVisible();
    await expect(page.getByText(/Réessayez plus tard|Ne relancez pas/)).toHaveCount(0);
    await review(page, profile.id, "recover");
    await page.keyboard.press("Enter");
    await expect(heading).toBeFocused();
    await expect(page.getByText("Révision active : 1")).toBeVisible();
    expect(observed.enabled).toBe(1);
    await page.getByText("Modifier le brouillon", { exact: true }).click();
    await page.getByText("Historique des versions", { exact: true }).click();
    await expect(page.getByText(/test facultatif/i)).toHaveCount(2);
    await expect(page.getByText(/à effectuer/)).toHaveCount(0);
    await expect(button("Activer la révision 1")).toHaveCount(0);
    await review(page, profile.id, "active");
    await button("Créer une référence de 10 minutes").click();
    await expect(button("Copier le lien de connexion")).toBeVisible();
    expect(await page.evaluate(secret => [document.body.innerText, location.href, JSON.stringify(sessionStorage),
      JSON.stringify(localStorage)].some(value => value.includes(secret)), entry)).toBe(false);
    await button("Révoquer la référence").press("Enter");
    await expect(button("Annuler")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(button("Révoquer la référence")).toBeFocused();
    await page.keyboard.press("Enter");
    await button("Confirmer le retrait").press("Enter");
    await expect(page.getByText("Référence révoquée.")).toBeVisible();
    await button("Suspendre la connexion").click();
    await expect(page.getByText("Suspendue", { exact: true })).toBeVisible();
    await expect(page.getByText("Nouveau test obligatoire avant de réactiver la connexion.", { exact: true })).toBeVisible();
    await expect(button("Activer la révision 1")).toBeDisabled();
    const before = observed.mutations;
    await button("Révoquer la connexion").press("Enter");
    await expect(button("Annuler")).toBeFocused();
    await review(page, profile.id, "suspended");
    await page.keyboard.press("Enter");
    await expect(button("Révoquer la connexion")).toBeFocused();
    expect(observed.mutations).toBe(before);
    const reads = observed.reads;
    observed.removed = true;
    await page.reload();
    await expect(page.getByText(/ne figure plus dans cette organisation/)).toBeVisible();
    await expect(heading).toHaveCount(0);
    await expect(page.getByRole("combobox", { name: "Connexion", exact: true })).toHaveValue("");
    expect(observed.reads).toBe(reads);
    await review(page, profile.id, "removed");
  });
}

test("024.02: stale writes and denied scope do not become success or trigger retries", { tag: ["@STORY-024.02"] }, async ({ page }) => {
  const observed = await fixture(page);
  observed.conflict = true;
  await page.goto(pagePath);
  await page.getByLabel("Nom affiché").fill("Annuaire");
  await page.getByRole("button", { name: "Créer le brouillon" }).click();
  await expect(page.getByText(/Version ou état incompatible/)).toBeVisible();
  observed.denied = true;
  await page.getByRole("button", { name: "Actualiser" }).click();
  await expect(page.getByText(/Administration refusée/)).toBeVisible();
  await expect(page.getByLabel("Nom affiché")).toHaveCount(0);
  expect(observed.mutations).toBe(1);
});

test("a failed refresh clears the prior connection success", { tag: ["@STORY-024.02"] }, async ({ page }) => {
  const observed = await fixture(page);
  await page.goto(pagePath);
  await page.getByLabel("Nom affiché").fill("Annuaire");
  await page.getByLabel("Nom affiché").press("Enter");
  await expect(page.getByText("Brouillon créé.")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Annuaire", exact: true })).toBeFocused();
  observed.unavailable = true;
  await page.getByRole("button", { name: "Actualiser" }).click();
  await expect(page.getByText(/Service indisponible/)).toBeVisible();
  await expect(page.getByText("Brouillon créé.")).toHaveCount(0);
});

test("an issued entry expires while recovery has unmounted the sharing controls", { tag: ["@STORY-024.02"] }, async ({ page }) => {
  await page.clock.install();
  const observed = await fixture(page, true);
  await page.goto(pagePath);
  const button = (name: string) => page.getByRole("button", { name, exact: true });
  await button("Créer une référence de 10 minutes").click();
  await expect(button("Copier le lien de connexion")).toBeVisible();
  observed.withdrawalStatus = 503;
  await button("Révoquer la référence").click();
  await button("Confirmer le retrait").click();
  await expect(button("Confirmer avec le même identifiant")).toBeVisible();
  await expect(button("Copier le lien de connexion")).toHaveCount(0);
  await page.clock.fastForward(601_000);
  observed.withdrawalStatus = 400;
  await button("Confirmer avec le même identifiant").click();
  await expect(page.getByText(/Informations refusées/)).toBeVisible();
  await expect(button("Créer une référence de 10 minutes")).toBeVisible();
  await expect(button("Copier le lien de connexion")).toHaveCount(0);
});

test("unmatched Test callback replaces the URL without selecting a target from the query", { tag: ["@STORY-024.02"] }, async ({ page }) => {
  await page.route("**/iam/api/**", route => route.fulfill({ status: 403 }));
  await page.goto(`${callback}?return_to=https://example.invalid/`);
  await expect(page).toHaveURL("/account/settings");
});
