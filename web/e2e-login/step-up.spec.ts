import { expect } from "./coverageFixture.ts";
import { profiles } from "./profiles.ts";
import { button, email, openSettings, password, submitPassword, test } from "./twinFixture.ts";

test.use({ trace: "off", screenshot: "off" });

const TOTP_ACCOUNT_ID = "61cf918a-419e-48dd-9b25-2c8321f06e90";
const TOTP_CODE = "123456";

test("Step-up TOTP: 403 step_up_required opens modal, preserves form on cancel/error, and replays mutation on valid code", {
  tag: ["@STORY-039", "@STORY-039.01"],
}, async ({ page, seedTwin }) => {
  await seedTwin({
    account: { id: TOTP_ACCOUNT_ID, email, mfaRequired: true, totpCode: TOTP_CODE },
  });
  await page.addInitScript(() => { localStorage.setItem("oodhive.appearance", "carnet"); });
  await page.goto("/login?return_to=%2Faccount%2Fsettings");
  await submitPassword(page);
  const loginCode = page.getByLabel("Code de vérification", { exact: true });
  await expect(loginCode).toBeFocused();
  await loginCode.fill(TOTP_CODE);
  await loginCode.press("Enter");
  await expect(page.getByRole("link", { name: "Organisations et chiffrement" })).toBeVisible();

  // Expire step-up freshness on the active session so high-blast-radius mutations return 403 step_up_required.
  await seedTwin({ requireStepUp: true });

  const passwordStatuses: number[] = [];
  const stepUpStatuses: number[] = [];
  page.on("response", response => {
    const pathname = new URL(response.url()).pathname;
    if (pathname === "/iam/api/auth/password/reset-authenticated") passwordStatuses.push(response.status());
    if (pathname === "/iam/api/browser/step-up") stepUpStatuses.push(response.status());
  });

  await button(page, "Changer le mot de passe").click();
  const current = page.getByLabel("Mot de passe actuel", { exact: true });
  const next = page.getByLabel("Nouveau mot de passe", { exact: true });
  const replacement = "StepUp-Replayed-Password-99!";
  await current.fill(password);
  await next.fill(replacement);

  // First submit hits 403 step_up_required -> StepUpModal opens inline without unmounting the form.
  await button(page, "Enregistrer le mot de passe").click();
  const modal = page.getByTestId("step-up-modal");
  await expect(modal).toBeVisible();
  await expect(page.getByText("Modifier l’adresse e-mail principale ou le mot de passe")).toBeVisible();

  // Cancelling keeps both typed fields intact and shows an explicit notice.
  await button(page, "Annuler").last().click();
  await expect(modal).toHaveCount(0);
  await expect(page.getByText("Vérification annulée. Tes champs ont été conservés.")).toBeVisible();
  await expect(current).toHaveValue(password);
  await expect(next).toHaveValue(replacement);

  // Submit again -> wrong TOTP code shows inline error without closing the modal.
  await button(page, "Enregistrer le mot de passe").click();
  await expect(modal).toBeVisible();
  const totpInput = page.getByLabel("Code à 6 chiffres", { exact: true });
  await totpInput.fill("000000");
  await button(page, "Confirmer et continuer").click();
  await expect(page.getByRole("alert")).toContainText("Code d’authentification invalide. Réessaie.");
  await expect(modal).toBeVisible();

  // Valid TOTP code completes /iam/api/browser/step-up and transparently replays the password change.
  await totpInput.fill(TOTP_CODE);
  await button(page, "Confirmer et continuer").click();
  await expect(modal).toHaveCount(0);
  await expect(page.getByText("Le mot de passe a été modifié.")).toBeVisible();

  expect(passwordStatuses).toEqual([403, 403, 200]);
  expect(stepUpStatuses).toEqual([400, 200]);
});

for (const profile of profiles) {
  test(`Step-up password fallback replays mutation cleanly in ${profile.name}`, {
    tag: ["@STORY-039", "@STORY-039.01"],
  }, async ({ page, seedTwin }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openSettings(page, profile.id);
    await seedTwin({ requireStepUp: true });

    await button(page, "Changer le mot de passe").click();
    await page.getByLabel("Mot de passe actuel", { exact: true }).fill(password);
    await page.getByLabel("Nouveau mot de passe", { exact: true }).fill("StepUp-Password-Fallback-77!");
    await button(page, "Enregistrer le mot de passe").click();

    const modal = page.getByTestId("step-up-modal");
    await expect(modal).toBeVisible();
    for (const viewport of [
      { label: "narrow", width: 390, height: 844 },
      { label: "wide", width: 1280, height: 900 },
    ]) {
      await page.setViewportSize({ width: viewport.width, height: viewport.height });
      await page.evaluate(async () => { await document.fonts.ready; });
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
      const reviewDir = process.env.STEP_UP_REVIEW_DIR;
      if (reviewDir) {
        await page.screenshot({
          path: `${reviewDir}/step-up-${profile.id}-${viewport.label}.png`,
          animations: "disabled",
        });
      }
    }
    await button(page, "Mot de passe").click();
    await page.getByLabel("Adresse e-mail", { exact: true }).fill(email);
    await page.getByLabel("Mot de passe actuel", { exact: true }).last().fill(password);
    await button(page, "Confirmer et continuer").click();

    await expect(modal).toHaveCount(0);
    await expect(page.getByText("Le mot de passe a été modifié.")).toBeVisible();
  });
}
