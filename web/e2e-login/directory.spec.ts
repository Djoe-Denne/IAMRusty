import { expect, test, type Page } from "./coverageFixture.ts";
import { profiles } from "./profiles";

test.use({ trace: "off", screenshot: "off" });

const twin = "http://127.0.0.1:15186";
const org = "7f078991-da14-4361-a6ee-aef89875b287";
const profileId = "8dfe9c39-c05a-4f4f-8221-411c6845fc35";
const population = "379091c7-f765-416a-bee6-dd05b37fd17b";
const person = "8c374f9b-cd77-4fdf-a020-113684b31ab8";
const project = "00fbda13-b49e-40f5-9447-db2fdff6517f";

async function review(page: Page, profile: string, screen: string) {
  const previous = page.viewportSize();
  for (const width of [360, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    await page.evaluate(async () => { await document.fonts.ready; });
    await expect(page.locator("main")).toHaveAttribute("data-appearance", profile);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    if (process.env.WORK_ADMIN_REVIEW === "1") {
      await page.screenshot({
        path: test.info().outputPath(`${profile}-${screen}-${String(width)}.png`), fullPage: true, animations: "disabled",
      });
    }
  }
  if (previous) await page.setViewportSize(previous);
}

for (const profile of profiles) {
  test(`Annuaire : ${profile.name} — sélection, règles et reprise`, {
    tag: ["@STORY-029", "@STORY-030", "@STORY-031"],
  }, async ({ page, request }) => {
    expect((await request.post(`${twin}/__twin/reset`)).ok()).toBe(true);
    await page.goto("/login");
    await page.evaluate(id => { localStorage.setItem("oodhive.appearance", id); }, profile.id);
    await page.getByLabel("Adresse e-mail", { exact: true }).fill("camille@example.invalid");
    await page.getByLabel("Mot de passe", { exact: true }).fill("Synthetic-Twin-Password-42!");
    const button = (name: string) => page.getByRole("button", { name, exact: true });
    await button("Se connecter").click();
    await expect(page).not.toHaveURL(/\/login(?:\?|$)/);
    await page.goto(`/work-connections/${org}`);
    await expect(page.getByLabel("Nom affiché")).toBeVisible();
    await review(page, profile.id, "connections");
    await button("Annuaire et accès").click();
    await expect(button("Activer la synchronisation")).toBeDisabled();
    await page.getByLabel("Profil de la source", { exact: true }).fill(profileId);
    await page.getByLabel("Population", { exact: true }).fill(population);
    await expect(button("Activer la synchronisation")).toBeDisabled();
    await page.getByLabel("Je confirme cette source pour cette population").check();
    await review(page, profile.id, "enrollment");
    await button("Activer la synchronisation").click();
    await expect(page.getByText("Synchronisation incomplète", { exact: true })).toBeVisible();
    await expect(page.getByText("Aucune règle active.", { exact: true })).toBeVisible();
    await review(page, profile.id, "incomplete");
    await button("Synchroniser").click();
    await expect(page.getByText("Synchronisation terminée", { exact: true })).toBeVisible();
    await page.getByLabel("Groupe", { exact: true }).selectOption({ label: "Recherche" });
    await page.getByLabel("Périmètre", { exact: true }).selectOption("project");
    await page.getByLabel("Identifiant du projet", { exact: true }).fill(project);
    await button("Prévisualiser la règle").click();
    await expect(page.getByText("Aucune règle active.", { exact: true })).toBeVisible();
    await expect(page.getByText(project, { exact: false }).first()).toBeVisible();
    await expect(button("Confirmer la règle")).toBeFocused();
    await review(page, profile.id, "rule-preview");
    await page.keyboard.press("Enter");
    await expect(button("Retirer la règle de Recherche")).toBeVisible();
    await review(page, profile.id, "active");
    await button("Retirer la règle de Recherche").click();
    await button("Confirmer le retrait").click();
    await expect(page.getByText("Aucune règle active.", { exact: true })).toBeVisible();
    await page.getByLabel("Émetteur du compte", { exact: true }).fill("https://platform.example/iam");
    await page.getByLabel("Identifiant du compte", { exact: true }).fill(person);
    await button("Vérifier le retrait").click();
    await expect(page.getByText("Retrait effectif", { exact: true })).toBeVisible();
    await button("Examiner le rétablissement").click();
    await expect(button("Confirmer le rétablissement")).toBeVisible();
    await review(page, profile.id, "recovery");
    await button("Confirmer le rétablissement").click();
    await expect(page.getByText(/Décision appliquée à la révision/)).toBeVisible();
    await button("Synchroniser").click();
    await button("Examiner l’import vide").click();
    await expect(page.getByText(/Cet import vide retirera l’accès de 24 personnes/)).toBeVisible();
    await review(page, profile.id, "empty");
    await button("Annuler").click();
    await expect(button("Confirmer l’import vide")).toHaveCount(0);
    await button("Examiner l’import vide").click();
    await button("Confirmer l’import vide").click();
    await expect(page.getByText(/Décision appliquée à la révision 10/)).toBeVisible();
    await expect(page.getByLabel("Groupe", { exact: true })).toHaveCount(0);
    await page.goto("/work-connections/633fe003-73c5-494a-adab-4004fa3fae3c");
    await button("Annuaire et accès").click();
    await expect(page.getByText(/Administration refusée pour cette organisation/)).toBeVisible();
    await expect(page.getByText(/Décision appliquée/)).toHaveCount(0);
    await review(page, profile.id, "denied");
    const state = await request.get(`${twin}/__twin/state`);
    expect(await state.json()).toMatchObject({ violations: [] });
  });
}
