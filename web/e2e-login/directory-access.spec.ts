import { expect, type Page } from "./coverageFixture.ts";
import { button, openSettings, test } from "./twinFixture";

test.use({ trace: "off", screenshot: "off" });

const organization = "7f078991-da14-4361-a6ee-aef89875b287";
const ldap = { profile: "8dfe9c39-c05a-4f4f-8221-411c6845fc35", population: "379091c7-f765-416a-bee6-dd05b37fd17b" };
const ad = { profile: "405505b7-dc9b-49fb-9cb6-afc9730045a8", population: "aa24e329-5a6b-47bd-8ce7-76a8c94fb986" };
const scim = { profile: "f142f438-d0d1-432b-84d4-0dd2265fd229", population: "ab9db609-f004-49b2-9282-331647fc3e97" };

async function openDirectory(page: Page, profile: string) {
  await openSettings(page, profile);
  await page.getByRole("link", { name: "Administrer les connexions professionnelles" }).click();
  await page.getByRole("textbox", { name: /Identifiant de l’organisation/ }).fill(organization);
  await button(page, "Ouvrir l’organisation").click();
  await button(page, "Annuaire et accès").click();
}

async function enroll(page: Page, source = ldap) {
  await page.getByLabel("Profil de la source", { exact: true }).fill(source.profile);
  await page.getByLabel("Population", { exact: true }).fill(source.population);
  await page.getByLabel("Je confirme cette source pour cette population").check();
  await button(page, "Activer la synchronisation").click();
}

test("Directory enrollment: resume the same pending selection with fresh consent", {
  tag: ["@STORY-029", "@STORY-029.02"],
}, async ({ page, seedTwin }) => {
  await seedTwin({ interruptDirectory: "enroll" });
  await openDirectory(page, "carnet");
  await enroll(page);
  await expect(page.getByText("Service indisponible. Réessayez plus tard.")).toBeVisible();
  await expect(page.getByText("Source enregistrée.")).toHaveCount(0);
  await button(page, "Actualiser l’annuaire").click();
  const source = page.getByLabel("Profil de la source", { exact: true });
  const population = page.getByLabel("Population", { exact: true });
  await expect(source).toBeDisabled();
  await expect(source).toHaveValue(ldap.profile);
  await expect(population).toBeDisabled();
  await expect(population).toHaveValue(ldap.population);
  const resume = button(page, "Reprendre l’activation");
  await expect(resume).toBeDisabled();
  await page.getByLabel("Je confirme cette source pour cette population").check();
  await resume.press("Enter");
  await expect(page.getByText("Source enregistrée.")).toBeVisible();
  await expect(page.getByText(/Aucune absence n’est déduite/)).toBeVisible();
  await expect(page.getByText(/2 personnes sans liaison confirmée/)).toBeVisible();
  await expect(resume).toHaveCount(0);
});

test("Active Directory: an interrupted import leaves the last publication visible until a complete retry", {
  tag: ["@STORY-029", "@STORY-029.02"],
}, async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 900 });
  await openDirectory(page, "agora");
  await enroll(page, ad);
  const previous = page.getByText("Active Directory · Révision 7", { exact: true });
  await expect(previous).toBeVisible();
  await expect(page.getByText(/Aucune absence n’est déduite/)).toBeVisible();
  await button(page, "Actualiser l’annuaire").click();
  await expect(previous).toBeVisible();
  await expect(page.getByText("Synchronisation incomplète", { exact: true })).toBeVisible();
  await button(page, "Synchroniser").press("Enter");
  await expect(page.getByText("Active Directory · Révision 8", { exact: true })).toBeVisible();
  await expect(previous).toHaveCount(0);
  await expect(page.getByText(/Aucune absence n’est déduite/)).toHaveCount(0);
  await expect(page.getByText("Synchronisation terminée", { exact: true })).toBeVisible();
  await page.getByText("Identifiants de la source", { exact: true }).click();
  await expect(page.getByText(`Profil : ${ad.profile}`)).toBeVisible();
  await expect(page.getByText(`Population : ${ad.population}`)).toBeVisible();
  await expect(page.getByText("Aucune règle active.")).toBeVisible();
});

test("SCIM: review organization and project grants independently and remove only the chosen rule", {
  tag: ["@STORY-029", "@STORY-029.03", "@STORY-030", "@STORY-030.01"],
}, async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 900 });
  await openDirectory(page, "forge");
  await enroll(page, scim);
  await expect(page.getByText(/SCIM 2.0 · Révision/)).toBeVisible();
  await expect(button(page, "Synchroniser")).toHaveCount(0);
  await expect(page.getByText("Aucune règle active.")).toBeVisible();
  const group = page.getByLabel("Groupe", { exact: true });
  const preview = button(page, "Prévisualiser la règle");
  const confirm = button(page, "Confirmer la règle");
  await group.selectOption({ label: "Administrateurs" });
  await page.getByLabel("Droit", { exact: true }).selectOption("write");
  await preview.click();
  await expect(page.getByText("Administrateurs · Écriture · Organisation")).toBeVisible();
  await button(page, "Annuler").click();
  await expect(page.getByText("Aucune règle active.")).toBeVisible();
  await group.selectOption({ label: "Administrateurs" });
  await preview.click();
  await expect(page.getByText("Administrateurs · Lecture · Organisation")).toBeVisible();
  await confirm.press("Enter");
  await expect(button(page, "Retirer la règle de Administrateurs")).toBeVisible();

  const project = "00fbda13-b49e-40f5-9447-db2fdff6517f";
  await group.selectOption({ label: "Recherche" });
  await page.getByLabel("Périmètre").selectOption("project");
  await page.getByLabel("Droit", { exact: true }).selectOption("write");
  await expect(preview).toBeDisabled();
  await page.getByLabel("Identifiant du projet", { exact: true }).fill(project);
  await preview.click();
  const projectRule = page.getByText(`Recherche · Écriture · Projet ${project}`);
  await expect(projectRule).toBeVisible();
  await confirm.click();
  await expect(button(page, "Retirer la règle de Recherche")).toBeVisible();
  await button(page, "Retirer la règle de Administrateurs").click();
  await expect(page.getByText("Les autres règles et les droits directs restent en vigueur.")).toBeVisible();
  await button(page, "Confirmer le retrait").click();
  await expect(page.getByText("Règle retirée.")).toBeVisible();
  await button(page, "Actualiser l’annuaire").click();
  await expect(button(page, "Retirer la règle de Administrateurs")).toHaveCount(0);
  await expect(projectRule).toBeVisible();
  await expect(button(page, "Retirer la règle de Recherche")).toHaveCount(1);
});

test("Departure: an unlinked issuer and an outage cannot confirm withdrawal; recheck after recovery", {
  tag: ["@STORY-031", "@STORY-031.01"],
}, async ({ page, seedTwin }) => {
  await openDirectory(page, "agora");
  await enroll(page);
  const check = async (issuer = "https://platform.example/iam") => {
    await page.getByLabel("Émetteur du compte", { exact: true }).fill(issuer);
    await page.getByLabel("Identifiant du compte", { exact: true }).fill("8c374f9b-cd77-4fdf-a020-113684b31ab8");
    await button(page, "Vérifier le retrait").click();
  };
  const review = button(page, "Examiner le rétablissement");
  await check("https://other.example.invalid/iam");
  await expect(page.getByText("Compte sans liaison confirmée")).toBeVisible();
  await expect(review).toHaveCount(0);
  await button(page, "Fermer").click();
  await seedTwin({ interruptDirectory: "check_withdrawal" });
  await check();
  await expect(page.getByText("Service indisponible. Réessayez plus tard.")).toBeVisible();
  await expect(page.getByText("Retrait effectif")).toHaveCount(0);
  await expect(review).toHaveCount(0);
  await button(page, "Actualiser l’annuaire").click();
  await check();
  await expect(page.getByText("Retrait effectif")).toBeVisible();
  await review.click();
  await expect(page.getByText(/Seuls ses droits actuels pourront s’appliquer/)).toBeVisible();
  await button(page, "Confirmer le rétablissement").click();
  await expect(page.getByText(/Décision appliquée à la révision/)).toBeVisible();
  await check();
  await expect(page.getByText("Aucun retrait confirmé")).toBeVisible();
  await expect(review).toHaveCount(0);
});
