import { expect, test, type Locator, type Page } from "./coverageFixture.ts";
import { profiles } from "./profiles";

// UI-only STORY-002 / STORY-007 surface proof. No IAM admission is asserted.
async function expectSignInSurface(page: Page) {
  const heading = page.getByRole("heading", { name: "Connexion", exact: true });
  await expect(heading).toHaveCount(1);
  await expect(heading).toBeVisible();
  const email = page.getByLabel("Adresse e-mail", { exact: true });
  const password = page.getByLabel("Mot de passe", { exact: true });
  await expect(email).toBeVisible();
  await expect(email).toBeEditable();
  await expect(password).toBeVisible();
  await expect(password).toBeEditable();
  await expect(password).toHaveAttribute("type", "password");
  const form = page.locator("form").filter({ has: email });
  await expect(form).toHaveCount(1);
  await expect(form.getByLabel("Mot de passe", { exact: true })).toBeVisible();
  const submit = form.getByRole("button", { name: "Se connecter", exact: true });
  await expect(submit).toBeVisible();
  expect(await submit.evaluate((element) => element instanceof HTMLButtonElement && element.type === "submit"),
    "The password action must have native form-submit semantics").toBe(true);
  const github = page.getByRole("button", { name: "Continuer avec GitHub", exact: true });
  await expect(github).toBeVisible();
  return { heading, email, password, form, submit, github };
}

async function tabTo(page: Page, target: Locator) {
  // Bounded traversal uses real keyboard input, never programmatic focus.
  for (let step = 0; step < 30; step += 1) {
    await page.keyboard.press("Tab");
    if (await target.evaluate((element) => element === document.activeElement)) break;
  }
  await expect(target, "The control must be reachable using Tab").toBeFocused();
}

test("UI-login-direct: direct visit and reload expose the labeled sign-in form", { tag: ["@STORY-002", "@STORY-002.01", "@STORY-007.03"] }, async ({ page }) => {
  const response = await page.goto("/login");
  expect(response?.status()).toBe(200);
  await expectSignInSurface(page);
  const reloaded = await page.reload();
  expect(reloaded?.status()).toBe(200);
  await expectSignInSurface(page);
});

test("UI-login-work: an organization link adds scoped professional choices", { tag: ["@STORY-025", "@STORY-002.01"] }, async ({ page }, testInfo) => {
  const entry = "A".repeat(43);
  const connection_id = "f1088db5-45c5-4bb4-97a5-dfe364cb09e6";
  let lookups = 0;
  await page.route("**/iam/api/browser/enterprise/connections", async (route) => {
    lookups += 1;
    expect(route.request().method()).toBe("POST");
    expect(route.request().postDataJSON()).toEqual({ entry });
    await route.fulfill({ json: { connections: [{ connection_id, label: "Annuaire Recherche" }] } });
  });
  await page.goto("/login");
  const work = page.getByRole("group", { name: "Compte professionnel" });
  await expect(work).toHaveCount(0);
  expect(lookups).toBe(0);

  await page.goto(`/login?entry=${entry}`);
  await expectSignInSurface(page);
  await expect(work.getByRole("button", { name: "Annuaire Recherche" })).toBeVisible();
  expect(lookups).toBe(1);
  const choice = work.getByRole("button", { name: "Annuaire Recherche" });
  for (const { id, accent, radius } of profiles) {
    await page.getByRole("combobox", { name: "Apparence", exact: true }).selectOption(id);
    await expect(choice).toHaveCSS("color", accent);
    await expect(choice).toHaveCSS("border-radius", radius);
    if (process.env.OODHIVE_UI_PREVIEW === "1") {
      for (const width of [1280, 390]) {
        await page.setViewportSize({ width, height: 900 });
        await page.screenshot({ path: testInfo.outputPath(`${id}-work-sign-in-${String(width)}.png`), fullPage: true });
      }
    }
  }
  expect(lookups).toBe(1);
});

test("UI-login-keyboard: the public sign-in link opens the form with Enter", { tag: ["@STORY-002", "@STORY-002.01", "@STORY-007.03"] }, async ({ page }) => {
  await page.goto("/");
  await expect(page).toHaveTitle("oodhive");
  await expect(page.getByRole("heading", { name: "oodhive is coming" })).toBeVisible();
  const link = page.getByRole("link", { name: "Se connecter", exact: true });
  await expect(link).toBeVisible();
  await tabTo(page, link);
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(new URL("/login", page.url()).href);
  const { email, password } = await expectSignInSurface(page);
  await tabTo(page, email);
  await page.keyboard.type("keyboard@example.invalid");
  await expect(email).toHaveValue("keyboard@example.invalid");
  await tabTo(page, password);
});

test("UI-login-narrow: the form and actions reflow at 390 CSS pixels", { tag: ["@STORY-002", "@STORY-002.01", "@STORY-007.03"] }, async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/login");
  const { heading, email, password, form, submit, github } = await expectSignInSurface(page);
  for (const control of [heading, email, password, form, submit, github]) {
    const box = await control.boundingBox();
    expect(box, "Each sign-in surface element must have visible geometry").not.toBeNull();
    if (box === null) throw new Error("Missing sign-in surface geometry");
    expect(box.x, "Sign-in content must not extend past the left viewport edge").toBeGreaterThanOrEqual(0);
    expect(box.x + box.width, "Sign-in content must fit the 390 px viewport").toBeLessThanOrEqual(390);
  }
  const dimensions = await page.evaluate(() => ({
    viewport: document.documentElement.clientWidth,
    content: Math.max(document.documentElement.scrollWidth, document.body.scrollWidth),
  }));
  expect(dimensions.content, "The sign-in page must not require horizontal scrolling")
    .toBeLessThanOrEqual(dimensions.viewport);
  await tabTo(page, email);
  await tabTo(page, password);
  await tabTo(page, submit);
  await tabTo(page, github);
});

test("UI-login-appearances: one selection styles the page and its controls", { tag: ["@STORY-002", "@STORY-002.01", "@STORY-007.03"] }, async ({ page }) => {
  await page.addInitScript(() => {
    if (!localStorage.getItem("oodhive.appearance")) localStorage.setItem("oodhive.appearance", "origine");
  });
  await page.goto("/login");
  const { submit, github } = await expectSignInSurface(page);
  const appearance = page.getByRole("combobox", { name: "Apparence", exact: true });
  const main = page.getByRole("main");
  await expect(appearance.getByRole("option")).toHaveText(profiles.map(({ name }) => name));
  await expect(appearance).toHaveValue("carnet");
  await expect(main).toHaveAttribute("data-appearance", "carnet");
  for (const version of profiles) {
    await appearance.selectOption(version.id);
    await expect(main).toHaveAttribute("data-appearance", version.id);
    await expect(main).toHaveCSS("background-color", version.background);
    await expect(submit).toHaveCSS("background-color", version.accent);
    await expect(submit).toHaveCSS("border-radius", version.radius);
    await expect(github).toHaveCSS("color", version.accent);
    await expect(github).toHaveCSS("border-radius", version.radius);
    await expect(page.locator("body")).toHaveCSS("background-color", version.background);
  }

  await page.reload();
  await expect(appearance).toHaveValue("agora");
  await expect(main).toHaveCSS("background-color", "rgb(247, 239, 250)");

  await page.getByRole("link", { name: /Retour à l’accueil/ }).click();
  await expect(page.getByRole("heading", { name: "oodhive is coming" })).toBeVisible();
  await expect(page.locator("body")).toHaveCSS("background-color", "rgb(247, 239, 250)");
  await expect(page.getByRole("link", { name: "Se connecter", exact: true }))
    .toHaveCSS("color", "rgb(139, 40, 100)");
});
