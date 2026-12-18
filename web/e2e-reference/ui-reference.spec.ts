import { expect, test, type Locator, type Page } from "@playwright/test";

const appearances = ["Carnet commun", "Forge ouverte", "Agora"] as const;
const themeColors = {
  "Carnet commun": { surface: "rgb(255, 253, 246)", action: "rgb(24, 88, 65)" },
  "Forge ouverte": { surface: "rgb(34, 44, 49)", action: "rgb(131, 235, 199)" },
  Agora: { surface: "rgb(255, 249, 252)", action: "rgb(139, 40, 100)" },
};
const browserFailures = new WeakMap<Page, string[]>();

async function expectDefaults(panel: Locator) {
  await expect(panel.getByRole("option", { name: "Vue 3D", exact: true })).toHaveJSProperty("selected", true);
  await expect(panel.getByRole("checkbox", { name: "Logiciels libres", exact: true })).not.toBeChecked();
  await expect(panel.getByRole("checkbox", { name: "Culture", exact: true })).not.toBeChecked();
}

test.beforeEach(async ({ page }) => {
  const failures: string[] = [];
  browserFailures.set(page, failures);
  page.on("pageerror", (error) => failures.push(error.message));
  page.on("console", (message) => {
    if (message.type() !== "error") return;
    // The existing Web shell has no favicon; the browser requests it independently of the page.
    if (message.location().url.endsWith("/favicon.ico") && message.text().includes("status of 404")) return;
    failures.push(message.text());
  });
  await page.goto("/ui-reference");
  await expect(page.getByRole("heading", { name: "Référentiel UI", exact: true })).toBeVisible();
});

test.afterEach(({ page }) => {
  expect(browserFailures.get(page), "No unexpected JavaScript or console failures throughout the journey").toEqual([]);
});

test("UI1: every appearance exposes comparable accessible controls", async ({ page }, testInfo) => {
  await expect(page.getByRole("region")).toHaveCount(appearances.length);
  if (process.env.OODHIVE_UI_PREVIEW === "1") {
    await page.getByRole("main").screenshot({ path: testInfo.outputPath("profiles-wide.png") });
  }
  for (const name of appearances) {
    const panel = page.getByRole("region", { name, exact: true });
    await expect(panel).toBeVisible();
    await expect(panel).toHaveCSS("background-color", themeColors[name].surface);
    await expect(panel.getByRole("heading", { name, exact: true })).toBeVisible();
    const display = panel.getByRole("combobox", { name: "Affichage", exact: true });
    await expect(display).toHaveJSProperty("tagName", "SELECT");
    await expect(display.getByRole("option")).toHaveText(["Vue 3D", "Vue 2D"]);
    await expect(display.getByRole("option", { name: "Vue 3D", exact: true })).toHaveJSProperty("selected", true);
    const apply = panel.getByRole("button", { name: "Appliquer", exact: true });
    await expect(apply).toBeEnabled();
    await expect(apply).toHaveCSS("background-color", themeColors[name].action);
    await expect(panel.getByRole("button", { name: "Réinitialiser", exact: true })).toBeEnabled();
    await expect(panel.getByRole("button", { name: "Indisponible", exact: true })).toBeDisabled();
    const themes = panel.getByText("Thèmes", { exact: true });
    const disclosure = panel.locator("summary");
    await expect(disclosure).toHaveAccessibleName("Thèmes");
    await expect(disclosure).toHaveAccessibleDescription("Tous");
    if (name === "Forge ouverte") {
      await expect(display).toHaveCSS("font-family", /Consolas/);
      await expect(disclosure).toHaveCSS("font-family", /Consolas/);
    }
    await expect(panel.getByRole("checkbox", { name: "Culture", exact: true })).not.toBeVisible();
    await themes.click();
    await expect(panel.getByRole("checkbox", { name: "Logiciels libres", exact: true })).toBeVisible();
    await panel.getByRole("checkbox", { name: "Culture", exact: true }).check();
    await themes.click();
    await expect(panel.getByRole("checkbox", { name: "Culture", exact: true })).not.toBeVisible();
    await expect(disclosure).toHaveAccessibleDescription("1 sélectionné");
  }
});

for (const appearance of appearances) {
  test(`UI2: ${appearance} supports keyboard edits, apply and isolated reset`, async ({ page }) => {
    for (const name of appearances) {
      await page.getByRole("region", { name, exact: true }).getByText("Thèmes", { exact: true }).click();
    }
    const panel = page.getByRole("region", { name: appearance, exact: true });
    const display = panel.getByRole("combobox", { name: "Affichage", exact: true });
    await display.focus();
    await display.press("ArrowDown");
    await display.press("Tab");
    await expect(display.getByRole("option", { name: "Vue 2D", exact: true })).toHaveJSProperty("selected", true);
    const freeSoftware = panel.getByRole("checkbox", { name: "Logiciels libres", exact: true });
    await freeSoftware.focus();
    await freeSoftware.press("Space");
    await expect(freeSoftware).toBeChecked();
    await expect(freeSoftware).toBeFocused();
    await panel.getByRole("button", { name: "Appliquer", exact: true }).click();
    await expect(panel.getByRole("status")).toHaveText("Filtres appliqués.");
    await expect(freeSoftware).toBeChecked();
    await display.selectOption({ label: "Vue 3D" });
    await expect(panel.getByRole("status")).toBeEmpty();
    await panel.getByRole("button", { name: "Appliquer", exact: true }).click();
    await expect(panel.getByRole("status")).toHaveText("Filtres appliqués.");
    await freeSoftware.uncheck();
    await expect(panel.getByRole("status")).toBeEmpty();
    await freeSoftware.check();
    for (const name of appearances.filter((name) => name !== appearance)) {
      await expectDefaults(page.getByRole("region", { name, exact: true }));
    }
    // A changed sibling makes accidental global reset observable.
    const siblingName = appearances[appearance === appearances[0] ? 1 : 0];
    const sibling = page.getByRole("region", { name: siblingName, exact: true });
    await sibling.getByRole("combobox", { name: "Affichage", exact: true }).selectOption({ label: "Vue 2D" });
    await sibling.getByRole("checkbox", { name: "Culture", exact: true }).check();
    await panel.getByRole("button", { name: "Réinitialiser", exact: true }).click();
    await expectDefaults(panel);
    await expect(sibling.getByRole("option", { name: "Vue 2D", exact: true })).toHaveJSProperty("selected", true);
    await expect(sibling.getByRole("checkbox", { name: "Culture", exact: true })).toBeChecked();
  });
}

test("UI3: all panels reflow at 390 CSS pixels without horizontal overflow", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 390, height: 844 });
  if (process.env.OODHIVE_UI_PREVIEW === "1") {
    await page.getByRole("main").screenshot({ path: testInfo.outputPath("profiles-narrow.png") });
  }
  for (const name of appearances) {
    await page.getByRole("region", { name, exact: true }).getByText("Thèmes", { exact: true }).click();
  }
  let previousBottom = 0;
  for (const name of appearances) {
    const panel = page.getByRole("region", { name, exact: true });
    await expect(panel).toBeVisible();
    const bounds = await panel.boundingBox();
    expect(bounds, `${name} has rendered layout bounds`).not.toBeNull();
    if (!bounds) throw new Error(`${name} has no layout bounds`);
    expect(bounds.x, `${name} stays within the left viewport edge`).toBeGreaterThanOrEqual(0);
    expect(bounds.x + bounds.width, `${name} stays within the right viewport edge`).toBeLessThanOrEqual(390);
    const documentTop = bounds.y + await page.evaluate(() => window.scrollY);
    expect(documentTop, `${name} stacks below its predecessor`).toBeGreaterThanOrEqual(previousBottom);
    previousBottom = documentTop + bounds.height;
    await expect(panel.getByRole("button", { name: "Appliquer", exact: true })).toBeVisible();
    await panel.getByRole("checkbox", { name: "Culture", exact: true }).check();
    await expect(panel.getByRole("checkbox", { name: "Culture", exact: true })).toBeChecked();
  }
  const dimensions = await page.evaluate(() => ({
    content: document.documentElement.scrollWidth,
    viewport: document.documentElement.clientWidth,
  }));
  expect(dimensions.content, "The page does not require horizontal scrolling").toBeLessThanOrEqual(dimensions.viewport);
});
