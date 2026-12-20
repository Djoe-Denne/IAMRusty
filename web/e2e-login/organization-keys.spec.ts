import { expect, type Page } from "./coverageFixture.ts";
import { button, openSettings, test } from "./twinFixture";

test.use({ trace: "off", screenshot: "off" });

const approved = "177cd54d-f7ac-41dd-90cc-bfd0bba24254";
const wrong = "7e357ee4-0916-470b-a38b-98b7fc44b4d2";

async function createCompany(page: Page, profile: string) {
  await openSettings(page, profile);
  await page.getByRole("link", { name: "Organisations et chiffrement" }).click();
  await page.getByLabel("Nom public", { exact: true }).fill("Atelier Nord");
  await page.getByLabel("Identifiant public", { exact: true }).fill("atelier-nord");
  await page.getByRole("radio", { name: /Clé de mon entreprise/ }).check();
  await button(page, "Vérifier mes choix").click();
  await button(page, "Créer l’organisation").click();
  await expect(page.getByRole("heading", { name: "Configuration à terminer" })).toBeVisible();
  await expect(button(page, "Créer une sauvegarde")).toHaveCount(0);
  await page.getByLabel("Référence de clé", { exact: true }).fill(approved);
  await button(page, "Vérifier la clé").click();
  await expect(page.getByRole("heading", { name: "Protection active" })).toBeVisible();
}

async function selectVersion(page: Page, version: string) {
  await page.getByLabel("Nouvelle version", { exact: true }).fill(version);
  await button(page, "Vérifier et activer").click();
}

test("Company KMS: a refused replacement and an unpublished version preserve the verified binding", {
  tag: ["@STORY-032.02", "@STORY-033", "@STORY-033.01", "@STORY-034"],
}, async ({ page }) => {
  await createCompany(page, "carnet");
  const reference = page.getByLabel("Référence de clé", { exact: true });
  await reference.fill(wrong);
  await button(page, "Vérifier la clé").click();
  await expect(page.getByRole("status").filter({ hasText: "Référence non approuvée" })).toBeVisible();
  await expect(reference).toHaveValue(approved);
  await expect(page.getByText("Référence enregistrée · version 1")).toBeVisible();
  await expect(page.getByText(wrong)).toHaveCount(0);
  await selectVersion(page, "3");
  await expect(page.getByRole("status").filter({ hasText: "État ou version incompatible" })).toBeVisible();
  await page.reload();
  await expect(reference).toHaveValue(approved);
  await expect(page.getByRole("heading", { name: "Version 1 · nouvelles écritures" })).toBeVisible();
  await expect(button(page, "Poursuivre la rotation")).toHaveCount(0);
  await expect(page.getByRole("listitem").filter({ hasText: "Référence non approuvée" })).toHaveCount(1);
});

test("Key rotation: resume across reloads, move each snapshot separately and recheck both restores", {
  tag: ["@STORY-034", "@STORY-034.01"],
}, async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 900 });
  await createCompany(page, "forge");
  const check = button(page, "Vérifier la restauration");
  const verified = page.getByText(/^Restauration vérifiée le/);
  for (const count of [1, 2]) {
    await button(page, "Créer une sauvegarde").click();
    await expect(check).toHaveCount(count);
    await check.first().click();
    await expect(verified).toHaveCount(count);
  }
  await selectVersion(page, "2");
  await expect(page.getByText("Référence enregistrée · version 2")).toBeVisible();
  await page.reload();
  await expect(page.getByText(/Contenus actuels : 1 · Historique : 0 · Copies et manifestes : 4/)).toBeVisible();
  await button(page, "Poursuivre la rotation").click();
  const move = button(page, "Poursuivre la rotation de cette sauvegarde");
  await expect(page.getByRole("heading", { name: "Version 2 · nouvelles écritures" })).toBeVisible();
  await expect(move).toHaveCount(2);
  await move.last().click();
  await expect(move).toHaveCount(1);
  await expect(verified).toHaveCount(1);
  await page.reload();
  await expect(page.getByText(/Des sauvegardes dépendent encore/)).toBeVisible();
  await expect(page.getByText(/Contenus actuels : 0 · Historique : 0 · Copies et manifestes : 2/)).toBeVisible();
  await move.click();
  await expect(page.getByText("Restauration à vérifier")).toHaveCount(2);
  await expect(page.getByRole("heading", { name: "Version 1", exact: true })).toHaveCount(0);
  await expect(page.getByText(/Contenus actuels : 1 · Historique : 0 · Copies et manifestes : 4/)).toBeVisible();
  await check.first().click();
  await expect(verified).toHaveCount(1);
  await check.last().click();
  await expect(verified).toHaveCount(2);
  await expect(move).toHaveCount(0);
});

test("Withdrawal: a stale tab cannot create a backup and must reread the protection state", {
  tag: ["@STORY-035", "@STORY-035.01"],
}, async ({ page, context }) => {
  await createCompany(page, "agora");
  const other = await context.newPage();
  await other.goto(page.url());
  await expect(button(other, "Créer une sauvegarde")).toBeEnabled();
  await button(page, "Retirer l’accès").click();
  await button(page, "Confirmer le retrait").click();
  await expect(page.getByRole("heading", { name: "Accès retiré" })).toBeVisible();
  const stale = other.waitForResponse(response =>
    response.request().method() === "POST" && response.url().endsWith("/protection"));
  await button(other, "Créer une sauvegarde").click();
  expect((await stale).status()).toBe(409);
  await expect(other.getByRole("alert")).toContainText("L’état a changé");
  await expect(button(other, "Créer une sauvegarde")).toHaveCount(0);
  await button(other, "Actualiser").click();
  await expect(other.getByRole("heading", { name: "Accès retiré" })).toBeVisible();
  await expect(button(other, "Vérifier et activer")).toHaveCount(0);
  await expect(button(other, "Vérifier la restauration")).toHaveCount(0);
  await button(other, "Vérifier et rétablir").click();
  await expect(other.getByRole("heading", { name: "Protection active" })).toBeVisible();
  await other.close();
  await button(page, "Actualiser").click();
  await expect(button(page, "Créer une sauvegarde")).toBeEnabled();
  await expect(page.getByText("Rétablissement", { exact: true })).toBeVisible();
  await expect(page.getByText(/Sauvegardes : 0 sur 32/)).toBeVisible();
});
