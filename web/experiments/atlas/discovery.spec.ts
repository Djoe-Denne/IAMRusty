import { expect, test, type Page } from "@playwright/test";
import published from "./graph/layout.json" with { type: "json" };

const bordeaux = "oh-velo-quotidien-outil-03";
const galaxy = published.positions[bordeaux].community;
const root = "/?continu&fonds=graphe&essai=sillage";
const place = (id: string) => new RegExp(`#sillage/${id}$`);
const viewport = { width: 390, height: 844 };
const stage = (page: Page) => page.locator(".graph-stage");
const camera = (page: Page) => stage(page).locator("canvas");

test.use({ viewport, reducedMotion: "reduce" });

test("discovery: combining zoom and visits preserves the place and restores its previous framing", async ({ page }) => {
  await page.goto(`${root}&navigation=combinee#sillage/${galaxy}`);
  const heading = page.getByRole("heading", { level: 1 });
  const name = await heading.textContent();
  await page.getByRole("button", { name: "Rapprocher le point de vue" }).click();
  const zoom = await camera(page).getAttribute("data-zoom"), target = await camera(page).getAttribute("data-target");
  await expect(page).toHaveURL(place(galaxy));
  await expect(heading).toHaveText(name ?? "");
  const index = page.getByRole("button", { name: "Index", exact: true });
  await index.click();
  await page.getByRole("searchbox").fill("Cyclables Bordeaux Outil");
  await page.getByRole("button", { name: /Cyclables du quotidien · Bordeaux — Outil/ }).click();
  await expect(page).toHaveURL(place(bordeaux));
  await expect(camera(page)).toHaveAttribute("data-zoom", "32");
  await heading.press("Escape");
  await expect(page.getByRole("searchbox")).toHaveValue("Cyclables Bordeaux Outil");
  await page.getByRole("button", { name: "Vue spatiale" }).click();
  await expect(camera(page)).toHaveAttribute("data-zoom", zoom ?? "");
  await expect(camera(page)).toHaveAttribute("data-target", target ?? "");
});

test("discovery: guided mode leaves page scrolling native and retains system controls", async ({ page }) => {
  await page.goto(`${root}&navigation=guidee#sillage/${galaxy}`);
  await expect(camera(page)).toHaveAttribute("data-web", "a");
  await expect(stage(page)).toHaveAttribute("data-manual", "false");
  await expect(page.getByRole("button", { name: "Rapprocher le point de vue" })).toHaveCount(0);
  await page.getByRole("button", { name: "Voir les destinations nommées" }).press("Enter");
  await expect(page.getByRole("heading", { name: "Destinations à ce niveau" })).toBeFocused();
  const zoom = await camera(page).getAttribute("data-zoom");
  await stage(page).hover();
  const before = await page.evaluate(() => scrollY);
  await page.mouse.wheel(0, 330);
  await expect.poll(() => page.evaluate(() => scrollY)).toBeGreaterThan(before);
  await stage(page).press("+");
  await expect(camera(page)).toHaveAttribute("data-zoom", zoom ?? "");
  await stage(page).getByRole("button", { name: "Cyclables du quotidien · Bordeaux — Outil" }).press("Enter");
  await expect(page).toHaveURL(place(bordeaux));
  await stage(page).hover();
  const systemScroll = await page.evaluate(() => scrollY);
  await page.mouse.wheel(0, 330);
  await expect.poll(() => page.evaluate(() => scrollY)).toBeGreaterThan(systemScroll);
  await expect(camera(page)).toHaveAttribute("data-zoom", "32");
  await page.getByRole("button", { name: "Éloigner le point de vue" }).press("Enter");
  await expect(camera(page)).toHaveAttribute("data-zoom", "16");
  await expect(page).toHaveURL(place(bordeaux));
  await page.getByRole("button", { name: "Revenir à la galaxie" }).press("Enter");
  await expect(page).toHaveURL(place(galaxy));
  await expect(camera(page)).toHaveAttribute("data-zoom", zoom ?? "");
});

test("discovery: profile controls explain choices without filtering the global Index or moving Bordeaux", async ({ page }) => {
  await page.goto(`${root}&univers=mobilites#sillage/${bordeaux}`);
  await expect(camera(page)).toHaveAttribute("data-zoom", "32");
  const pose = await camera(page).getAttribute("data-target");
  const panel = page.getByRole("region", { name: "Préférences de Mon univers" });
  await expect(panel.getByText(/Mobilités : (étiquette|famille)/).first()).toBeVisible();
  await panel.getByRole("button", { name: "Enregistrer ce projet" }).click();
  await expect(panel.getByText("Projets enregistrés (1)")).toBeVisible();
  await page.getByRole("combobox", { name: "Mon univers", exact: true }).selectOption("cartographie");
  await expect(panel.getByText(/Cartographie : (étiquette|famille)/).first()).toBeVisible();
  await expect(camera(page)).toHaveAttribute("data-target", pose ?? "");
  await page.getByRole("combobox", { name: "Lecture de l’Index", exact: true }).selectOption("categories");
  const path = page.getByRole("navigation", { name: "Adresse par catégories" });
  await expect(path.getByText("Cyclables du quotidien", { exact: true })).toBeVisible();
  await expect(page).toHaveURL(place(bordeaux));
  await page.getByRole("searchbox").fill("Hydrophone Delta");
  await expect(page.getByRole("button", { name: /Hydrophone Delta/ }).first()).toBeVisible();
  await panel.getByRole("button", { name: "Revenir à la vue commune" }).click();
  await expect(panel).toHaveCount(0);
  await expect(page.getByRole("searchbox")).toHaveValue("Hydrophone Delta");
});

test("discovery: only documented ribbons offer evidence, independent of the material seed", async ({ page }) => {
  await page.goto(`${root}&toile=b#sillage`);
  await expect(camera(page)).toHaveAttribute("data-web", "b");
  await expect(page.getByText(/ne prouve aucun lien/)).toBeVisible();
  await expect(page.getByRole("region", { name: "Passages documentés" })).toHaveCount(0);
  await page.getByRole("combobox", { name: "Toile", exact: true }).selectOption("c");
  await expect(camera(page)).toHaveAttribute("data-web", "c");
  const badge = stage(page).getByRole("button", { name: /^Passage 1 :/ });
  await badge.click();
  const evidence = page.getByRole("heading", { name: /^Liens à l’appui/ });
  await expect(evidence).toBeFocused();
  const details = page.locator("[data-passage]");
  await expect(details.getByRole("link")).toHaveCount(78);
  const ids = await stage(page).locator("[data-web-passage]").evaluateAll(nodes => nodes.map(n => n.getAttribute("data-web-passage")));
  await page.getByRole("button", { name: /Varier le grain/ }).click();
  expect(await stage(page).locator("[data-web-passage]").evaluateAll(nodes => nodes.map(n => n.getAttribute("data-web-passage")))).toEqual(ids);
  await expect(details.getByRole("link")).toHaveCount(78);
});

test("discovery: a mixed galaxy names its composition and gives no passage to its unsupported neighbour", async ({ page }) => {
  await page.goto(`${root}&toile=c#sillage/${galaxy}`);
  const composition = page.getByRole("region", { name: "Composition de la région" });
  await expect(composition).toContainText("Ville et mobilités · 21 projets");
  await expect(composition).toContainText("Climat et territoires · 5 projets");
  const unsupported = "amas-oh-mares-etude-03";
  const passages = () => stage(page).locator("[data-web-passage]").evaluateAll(nodes =>
    nodes.map(n => n.getAttribute("data-web-passage")));
  for (const ranking of ["coverage", "count", "weight", "projects"]) {
    await page.getByRole("combobox", { name: "Classer les passages", exact: true }).selectOption(ranking);
    const identifiers = await passages();
    expect(identifiers.length).toBeGreaterThan(0);
    expect(identifiers.some(id => id?.includes(unsupported))).toBe(false);
  }
});

test("discovery without WebGL: a documented passage and the global category Index stay readable", async ({ page }) => {
  await page.goto(`${root}&toile=c&lecture=categories#sillage`);
  const graph = page.locator("main.graph-atlas");
  await expect(graph).toHaveAttribute("data-mode", "index");
  const passage = page.getByRole("region", { name: "Passages documentés" });
  await passage.getByRole("button", { name: /^1\./ }).press("Enter");
  await expect(passage.getByRole("heading", { name: /^Liens à l’appui/ })).toBeVisible();
  await page.getByRole("searchbox").fill("Bordeaux Cyclables Outil");
  await page.getByRole("button", { name: /Cyclables du quotidien · Bordeaux — Outil/ }).press("Enter");
  await expect(page).toHaveURL(place(bordeaux));
  await expect(graph).toHaveAttribute("data-mode", "index");
  await expect(page.getByRole("region", { name: "Pistes à examiner" })).toContainText("Cartographie du répit");
});

test("discovery: a ribbon program compile failure opens the usable Index", async ({ page }) => {
  await page.addInitScript(() => {
    const source = Reflect.get<WebGL2RenderingContext, "shaderSource">(WebGL2RenderingContext.prototype, "shaderSource");
    WebGL2RenderingContext.prototype.shaderSource = function (shader, text) {
      source.call(this, shader, text.includes("flat in vec3 shape;") ? "intentionally invalid ribbon shader" : text);
    };
  });
  await page.goto(`${root}&toile=b#sillage`);
  await expect(camera(page)).toHaveAttribute("data-web", "b");
  await page.getByRole("combobox", { name: "Toile", exact: true }).selectOption("c");
  await expect(page.getByRole("button", { name: "Index textuel" })).toBeVisible();
  await page.getByRole("searchbox").fill("Bordeaux Cyclables Outil");
  await page.getByRole("button", { name: /Cyclables du quotidien · Bordeaux — Outil/ }).click();
  await expect(page).toHaveURL(place(bordeaux));
});
