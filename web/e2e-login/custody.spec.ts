import { expect, test, type Page } from "./coverageFixture.ts";
import { profiles } from "./profiles";

test.use({ trace: "off", screenshot: "off" });

const twin = "http://127.0.0.1:15186";
const reference = "177cd54d-f7ac-41dd-90cc-bfd0bba24254";
const other = "7e357ee4-0916-470b-a38b-98b7fc44b4d2";

async function signIn(page: Page, profile: string) {
  await page.addInitScript(id => { localStorage.setItem("oodhive.appearance", id); }, profile);
  await page.goto("/login?return_to=%2Faccount%2Fsettings");
  await page.getByLabel("Adresse e-mail", { exact: true }).fill("camille@example.invalid");
  await page.getByLabel("Mot de passe", { exact: true }).fill("Synthetic-Twin-Password-42!");
  await page.getByRole("button", { name: "Se connecter", exact: true }).click();
  await expect(page.getByRole("link", { name: "Organisations et chiffrement" })).toBeVisible();
}

async function review(page: Page, profile: string, step: string) {
  for (const width of [360, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    await page.evaluate(async () => { await document.fonts.ready; });
    await expect(page.locator("main")).toHaveAttribute("data-appearance", profile);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    if (process.env.CUSTODY_REVIEW === "1") {
      await page.screenshot({
        path: test.info().outputPath(`${profile}-${step}-${String(width)}.png`), fullPage: true, animations: "disabled",
      });
    }
  }
}

async function partialLoss(page: Page, profile: string) {
  const organization = new URL(page.url()).pathname.split("/").at(-1);
  const at = "2026-12-19T13:00:00Z";
  const snapshot = "42d3c9b5-ca7b-460c-9e48-a7e93de6fecb";
  const button = (name: string) => page.getByRole("button", { name, exact: true });
  const operations: unknown[] = [];
  // The provider and writer are simulated. The browser uses its normal binding.
  await page.route("**/hive/api/organizations/*/protection", async route => {
    if (route.request().method() === "POST") operations.push(route.request().postDataJSON());
    const recordsMoved = operations.length >= 1;
    const copiesMoved = operations.length >= 2;
    const operation = copiesMoved ? "rewrap_backup" : recordsMoved ? "advance" : "rotate";
    await route.fulfill({ status: 200, headers: { "cache-control": "no-store" }, json: {
      organization, mode: "dedicated", phase: "ready", generation: 7 + operations.length, reference, version: 3,
      verified_at: at, last_outcome: "passed",
      dependencies: [
        { version: 1, live: 0, historical: 1, backups: 1, destroyed: true },
        { version: 2, live: recordsMoved ? 0 : 2, historical: 0, backups: copiesMoved ? 0 : 3, destroyed: false },
        { version: 3, live: recordsMoved ? 2 : 0, historical: 0, backups: copiesMoved ? 5 : 2, destroyed: false },
      ],
      snapshots: [
        { id: snapshot, records: 3, created_at: at, verified_at: null, remaining: copiesMoved ? 0 : 3, lost: 1 },
        { id: other, records: 1, created_at: "2026-12-18T10:00:00Z", verified_at: at, remaining: 0, lost: 0 },
      ],
      history: [{ at, operation, outcome: "passed", reference, version: 3 }],
    } });
  }, { times: 3 });
  await button("Actualiser").click();
  await expect(page.getByText(/Restauration complète impossible/)).toBeVisible();
  await expect(button("Créer une sauvegarde")).toBeDisabled();
  await expect(button("Vérifier la restauration")).toHaveCount(1);
  await expect(button("Poursuivre la rotation de cette sauvegarde")).toHaveCount(1);
  await review(page, profile, "partial-loss");
  await button("Poursuivre la rotation").press("Enter");
  await expect(button("Poursuivre la rotation")).toHaveCount(0);
  await button("Poursuivre la rotation de cette sauvegarde").press("Enter");
  await expect(button("Poursuivre la rotation de cette sauvegarde")).toHaveCount(0);
  await expect(page.getByText(/Restauration complète impossible/)).toBeVisible();
  await expect(page.getByText(/Version détruite\. Ces données/)).toBeVisible();
  expect(operations).toEqual([{ action: "advance", generation: 7 }, { action: "rewrap_backup", snapshot, generation: 8 }]);
  await review(page, profile, "survivors-protected");
}

for (const profile of profiles) {
  test(`Protection : ${profile.name} — création, retrait et rétablissement`, {
    tag: ["@STORY-032", "@STORY-033", "@STORY-034", "@STORY-035"],
  }, async ({ page, request }) => {
    expect((await request.post(`${twin}/__twin/reset`)).ok()).toBe(true);
    const button = (name: string) => page.getByRole("button", { name, exact: true });
    await signIn(page, profile.id);
    const organizations = page.getByRole("link", { name: "Organisations et chiffrement" });
    await expect(organizations).toBeVisible();
    await review(page, profile.id, "account");
    await organizations.click();
    await expect(page.getByRole("heading", { name: "Créer une organisation" })).toBeVisible();
    await page.getByLabel("Nom public", { exact: true }).fill("Atelier des lucioles");
    await page.getByLabel("Identifiant public", { exact: true }).fill("atelier-lucioles");
    await expect(button("Vérifier mes choix")).toBeDisabled();
    await expect(page.getByRole("radio", { checked: true })).toHaveCount(0);
    await page.getByRole("radio", { name: /Clé partagée/ }).check();
    await expect(button("Vérifier mes choix")).toBeEnabled();
    await page.getByRole("radio", { name: /Clé dédiée/ }).check();
    await page.getByRole("radio", { name: /Clé de mon entreprise/ }).check();
    await review(page, profile.id, "choices");
    await button("Vérifier mes choix").click();
    await expect(page.getByText(/perte définitive de la clé/i)).toBeVisible();
    await review(page, profile.id, "confirmation");
    await button("Créer l’organisation").press("Enter");
    await expect(page.getByRole("heading", { name: "Configuration à terminer" })).toBeVisible();
    await expect(page.getByText("Clé de mon entreprise", { exact: true })).toBeVisible();
    await expect(button("Vérifier la clé")).toBeDisabled();
    await review(page, profile.id, "setup");
    await page.getByLabel("Référence de clé", { exact: true }).fill("invalid");
    await expect(button("Vérifier la clé")).toBeDisabled();
    await page.getByLabel("Référence de clé", { exact: true }).fill(other);
    await button("Vérifier la clé").click();
    await expect(page.getByText(/Référence non approuvée/).first()).toBeVisible();
    await review(page, profile.id, "refused");
    await page.getByLabel("Référence de clé", { exact: true }).fill(reference);
    await button("Vérifier la clé").click();
    await expect(page.getByRole("heading", { name: "Protection active" })).toBeVisible();
    await expect(page.getByText(reference, { exact: true }).first()).toBeVisible();
    await review(page, profile.id, "ready");
    await page.getByLabel("Nouvelle version", { exact: true }).fill("1");
    await expect(button("Vérifier et activer")).toBeDisabled();
    await button("Créer une sauvegarde").click();
    await button("Vérifier la restauration").click();
    await expect(page.getByText(/Restauration vérifiée/).first()).toBeVisible();
    await page.getByLabel("Nouvelle version", { exact: true }).fill("2");
    await button("Vérifier et activer").click();
    await expect(button("Poursuivre la rotation")).toBeVisible();
    await review(page, profile.id, "rotation");
    await button("Poursuivre la rotation").click();
    await expect(button("Poursuivre la rotation")).toHaveCount(0);
    await expect(page.getByText(/Des sauvegardes dépendent encore/)).toBeVisible();
    await button("Poursuivre la rotation de cette sauvegarde").click();
    await expect(page.getByText("Restauration à vérifier")).toBeVisible();
    await expect(button("Poursuivre la rotation de cette sauvegarde")).toHaveCount(0);
    await button("Vérifier la restauration").click();
    await expect(page.getByText(/Restauration vérifiée/).first()).toBeVisible();
    await button("Retirer l’accès").click();
    await expect(button("Confirmer le retrait")).toBeFocused();
    await review(page, profile.id, "withdraw-confirm");
    await button("Annuler").click();
    await expect(page.getByRole("heading", { name: "Protection active" })).toBeVisible();
    await button("Retirer l’accès").click();
    await page.keyboard.press("Enter");
    await expect(page.getByRole("heading", { name: "Accès retiré" })).toBeVisible();
    await expect(button("Créer une sauvegarde")).toHaveCount(0);
    await review(page, profile.id, "withdrawn");
    await button("Vérifier et rétablir").click();
    await expect(page.getByRole("heading", { name: "Protection active" })).toBeVisible();
    await expect(page.getByText("Rétablissement", { exact: true })).toBeVisible();
    await review(page, profile.id, "restored");
    const org = new URL(page.url()).pathname.split("/").at(-1);
    if (!org) throw new Error("Missing organization");
    await page.getByRole("link", { name: "Autre organisation" }).click();
    await page.getByText("Administrer une organisation existante").click();
    await page.getByLabel("Identifiant de l’organisation").fill("invalid");
    await expect(button("Consulter la protection")).toBeDisabled();
    await page.getByLabel("Identifiant de l’organisation").fill(org);
    await review(page, profile.id, "existing");
    await button("Consulter la protection").click();
    await expect(page.getByText("Rétablissement", { exact: true })).toBeVisible();
    await page.route(`**/organizations/${org}/protection`, async route => {
      await route.fulfill({ status: 409 });
    }, { times: 1 });
    await button("Vérifier la clé").click();
    await expect(page.getByText(/L’état a changé/)).toBeVisible();
    await expect(button("Retirer l’accès")).toHaveCount(0);
    await review(page, profile.id, "conflict");
    await button("Actualiser").click();
    await expect(page.getByRole("heading", { name: "Protection active" })).toBeVisible();
    await page.evaluate(() => {
      window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }));
    });
    await expect(page.getByText(reference, { exact: true })).toHaveCount(0);
    await page.evaluate(() => {
      window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }));
    });
    await expect(page.getByRole("heading", { name: "Protection active" })).toBeVisible();
    await page.goto(`/organizations/${other}`);
    await expect(page.getByText(/Administration refusée/)).toBeVisible();
    await expect(page.getByText(reference, { exact: true })).toHaveCount(0);
    await review(page, profile.id, "denied");
    const state = await request.get(`${twin}/__twin/state`);
    expect(await state.json()).toMatchObject({ violations: [] });
  });

  test(`Protection : ${profile.name} — clés de plateforme, réponse perdue et indisponibilité`, {
    tag: ["@STORY-032", "@STORY-033", "@STORY-034", "@STORY-035"],
  }, async ({ page, request }) => {
    expect((await request.post(`${twin}/__twin/reset`)).ok()).toBe(true);
    const button = (name: string) => page.getByRole("button", { name, exact: true });
    await page.goto("/organizations");
    await expect(page.getByText(/Session indisponible/)).toBeVisible();
    await signIn(page, profile.id);
    await page.getByRole("link", { name: "Organisations et chiffrement" }).click();
    const attempts: string[] = [];
    await page.route("**/hive/api/organizations", async route => {
      const body = route.request().postData();
      if (!body) throw new Error("Missing creation intent");
      attempts.push(body);
      if (attempts.length === 1) {
        expect((await route.fetch()).status()).toBe(200);
        await route.abort("failed");
      } else await route.continue();
    });
    for (const [mode, label] of [["shared", "Clé partagée"], ["dedicated", "Clé dédiée"]] as const) {
      await page.getByLabel("Nom public", { exact: true }).fill("  ");
      await page.getByLabel("Identifiant public", { exact: true }).fill("a/b");
      await page.getByRole("radio", { name: new RegExp(label) }).check();
      await expect(button("Vérifier mes choix")).toBeDisabled();
      await page.getByLabel("Nom public", { exact: true }).fill("Atelier");
      await page.getByLabel("Identifiant public", { exact: true }).fill(`atelier-${mode}`);
      await button("Vérifier mes choix").click();
      await button("Modifier mes choix").click();
      await expect(page.getByRole("radio", { name: new RegExp(label) })).toBeChecked();
      await button("Vérifier mes choix").click();
      await button("Créer l’organisation").click();
      if (mode === "shared") {
        await expect(page.getByText(/Création non confirmée/)).toBeVisible();
        await review(page, profile.id, "retry");
        await button("Créer l’organisation").click();
      }
      await expect(page.getByText(label, { exact: true })).toBeVisible();
      await expect(page.getByLabel("Référence de clé")).toHaveCount(0);
      await button("Vérifier la clé").click();
      await expect(page.getByRole("heading", { name: "Protection active" })).toBeVisible();
      await review(page, profile.id, mode);
      if (mode === "shared") await page.getByRole("link", { name: "Autre organisation" }).click();
    }
    expect(attempts).toHaveLength(3);
    expect(attempts[1]).toBe(attempts[0]);
    expect(attempts[2]).not.toBe(attempts[0]);
    await partialLoss(page, profile.id);
    for (const [phase, outcome, heading] of [
      ["unavailable", "provider_unavailable", "Clé indisponible"],
      ["lost", "version_destroyed", "Version de clé détruite"],
    ] as const) {
      // These states simulate an operator-side outage and a permanently destroyed key.
      const org = new URL(page.url()).pathname.split("/").at(-1);
      await page.route("**/hive/api/organizations/*/protection", async route => {
        await route.fulfill({ status: 200, headers: { "cache-control": "no-store" }, json: {
          organization: org, mode: "dedicated", phase, generation: 3, reference, version: 1,
          verified_at: "2026-12-19T13:00:00Z", last_outcome: outcome, snapshots: [],
          dependencies: [{ version: 1, live: 3, historical: 1, backups: 0, destroyed: phase === "lost" }],
          history: [{ at: "2026-12-20T01:00:00Z", operation: "read", outcome, reference, version: 1 }],
        } });
      }, { times: 1 });
      await button("Actualiser").click();
      await expect(page.getByRole("heading", { name: heading })).toBeVisible();
      await expect(button("Vérifier et rétablir")).toHaveCount(phase === "unavailable" ? 1 : 0);
      await expect(button("Créer une sauvegarde")).toHaveCount(0);
      await review(page, profile.id, phase);
    }
    await page.goto("/organizations/invalide");
    await expect(page.getByText("Identifiant d’organisation invalide.")).toBeVisible();
    expect(await (await request.get(`${twin}/__twin/state`)).json()).toMatchObject({ violations: [] });
  });
}
