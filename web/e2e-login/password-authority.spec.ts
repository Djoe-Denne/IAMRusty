import { expect, type Page } from "./coverageFixture.ts";
import { button, email, openSettings, password, submitPassword, test } from "./twinFixture";

test.use({ trace: "off", screenshot: "off" });

const signIn = "/login?return_to=%2Faccount%2Fsettings";
const rejected = "L’adresse e-mail ou le mot de passe est incorrect. Réessayez.";
const unavailable = "La connexion est momentanément indisponible. Réessayez dans quelques instants.";

async function expectNoSession(page: Page) {
  await expect(page).toHaveURL(/\/login\?/);
  await expect(page.getByRole("link", { name: "Organisations et chiffrement" })).toHaveCount(0);
  const cookies = await page.context().cookies();
  expect(cookies.some(cookie => cookie.name === "oodhive_twin_session")).toBe(false);
}

test("Password authority: an outage preserves the address, clears the password and requires an explicit retry", {
  tag: ["@STORY-022", "@STORY-022.02", "@STORY-022.06"],
}, async ({ page, seedTwin }) => {
  await page.setViewportSize({ width: 360, height: 900 });
  await seedTwin({ passwordAvailable: false });
  const responses: number[] = [];
  page.on("response", response => {
    if (new URL(response.url()).pathname === "/iam/api/browser/password") responses.push(response.status());
  });
  await page.goto(signIn);
  await submitPassword(page);
  await expect(page.getByRole("alert")).toContainText(unavailable);
  await expect(page.getByRole("alert")).not.toContainText(rejected);
  await expectNoSession(page);
  await expect(page.getByLabel("Adresse e-mail", { exact: true })).toHaveValue(email);
  const field = page.getByLabel("Mot de passe", { exact: true });
  await expect(field).toBeFocused();
  await expect(field).toHaveValue("");
  await seedTwin({ passwordAvailable: true });
  expect(responses).toEqual([503]);
  await field.fill(password);
  await field.press("Enter");
  await expect(page.getByRole("link", { name: "Organisations et chiffrement" })).toBeVisible();
  await expect(page).toHaveURL(/\/account\/settings$/);
  expect(responses).toEqual([503, 200]);
});

test("Password sign-in: the same refusal for unknown accounts and mismatches, then MFA before account access", {
  tag: ["@STORY-022", "@STORY-022.02", "@STORY-022.04", "@STORY-004"],
}, async ({ page, seedTwin }) => {
  await seedTwin({ account: { id: "61cf918a-419e-48dd-9b25-2c8321f06e90", email, mfaRequired: true, totpCode: "123456" } });
  await page.goto(signIn);
  for (const address of ["unknown@example.invalid", email]) {
    const reply = page.waitForResponse("**/iam/api/browser/password");
    await submitPassword(page, address, "Incorrect-Fixture-42!");
    expect((await reply).status()).toBe(401);
    await expect(page.getByRole("alert")).toContainText(rejected);
    await expectNoSession(page);
  }
  await submitPassword(page);
  const code = page.getByLabel("Code de vérification", { exact: true });
  await expect(code).toBeFocused();
  await expectNoSession(page);
  await code.fill("000000");
  await button(page, "Vérifier le code").click();
  await expect(page.getByRole("alert")).toContainText("La vérification n’a pas abouti.");
  await expect(code).toHaveValue("");
  await expectNoSession(page);
  await code.fill("123456");
  await code.press("Enter");
  await expect(page.getByRole("link", { name: "Organisations et chiffrement" })).toBeVisible();
  await expect(page).toHaveURL(/\/account\/settings$/);
});

test("Password change: unavailable verification cannot confirm a change or end the existing session", {
  tag: ["@STORY-022", "@STORY-022.02", "@STORY-022.06", "@STORY-003"],
}, async ({ page, seedTwin }) => {
  await openSettings(page, "agora");
  await seedTwin({ passwordAvailable: false });
  await button(page, "Changer le mot de passe").click();
  const current = page.getByLabel("Mot de passe actuel", { exact: true });
  const next = page.getByLabel("Nouveau mot de passe", { exact: true });
  const replacement = "Replacement-Twin-Password-86!";
  const save = async () => {
    await current.fill(password);
    await next.fill(replacement);
    const response = page.waitForResponse("**/iam/api/auth/password/reset-authenticated");
    await button(page, "Enregistrer le mot de passe").click();
    return (await response).status();
  };
  expect(await save()).toBe(503);
  await expect(page.getByText("La modification n’a pas pu être confirmée.")).toBeVisible();
  await expect(current).toHaveValue("");
  await expect(next).toHaveValue("");
  await expect(page.getByText("Le mot de passe a été modifié.")).toHaveCount(0);
  await page.reload();
  await button(page, "Changer le mot de passe").click();
  await seedTwin({ passwordAvailable: true });
  expect(await save()).toBe(200);
  await expect(page.getByText("Le mot de passe a été modifié.")).toBeVisible();
  await page.reload();
  await page.getByRole("button", { name: /se déconnecter/i }).click();
  await expect(page.getByRole("button", { name: /se déconnecter/i })).toHaveCount(0);
  await page.goto(signIn);
  await submitPassword(page);
  await expect(page.getByRole("alert")).toContainText(rejected);
  await expectNoSession(page);
  await submitPassword(page, email, replacement);
  await expect(page.getByRole("link", { name: "Organisations et chiffrement" })).toBeVisible();
});
