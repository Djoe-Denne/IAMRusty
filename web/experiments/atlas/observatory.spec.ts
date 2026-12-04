import { expect, test } from "@playwright/test";
import { pathToFileURL } from "node:url";
import { resolve } from "node:path";

const route = "/?continu&fonds=graphe&essai=observatoire&navigation=guidee#sillage/amas-oh-contenants-etude-03";
const region = "Seconde trame · Stocks de chantier";

function cameraTarget(raw: string | null) {
  const coordinates: unknown = JSON.parse(raw ?? "null");
  if (!Array.isArray(coordinates) || coordinates.length !== 3 ||
    !coordinates.every((value: unknown) => typeof value === "number")) {
    throw new Error("Missing camera target coordinates");
  }
  return coordinates;
}

test("observatory: a passage has evidence and can open its destination", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(route);
  await expect(page.getByRole("heading", { name: region })).toBeVisible();
  await expect(page.locator("canvas")).toHaveAttribute("data-web", "c");
  await expect(page.getByRole("region", { name: "Projets dans cette galaxie" })).toBeVisible();
  await expect(page.locator("[data-web-passage]")).toHaveCount(0);
  await page.screenshot({ path: "dist/observatoire.jpg", type: "jpeg", quality: 90 });
  await page.getByRole("button", { name: "Passages 3" }).click();
  await page.getByRole("button", { name: /Frigos solidaires 32 rapprochements/ }).click();
  await expect(page.getByRole("heading", { name: "Projets rapprochés" })).toBeVisible();
  await page.getByRole("button", { name: /Explorer cette région/ }).click();
  await expect(page.getByRole("heading", { name: "Service sans gaspillage · Frigos solidaires" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("heading", { name: region })).toBeVisible();
  expect(errors).toEqual([]);
});

test("observatory: the portable file opens the same graph with no HTTP requests", async ({ page }) => {
  const requests: string[] = [];
  page.on("request", request => {
    if (/^https?:/.test(request.url())) requests.push(request.url());
  });
  await page.goto(pathToFileURL(resolve("dist/atlas.html")).href);
  await expect(page.getByRole("heading", { name: region })).toBeVisible();
  await expect(page.locator("canvas")).toHaveAttribute("data-web", "c");
  expect(requests).toEqual([]);
});

test("observatory: orbital perspective and depth encoding are independent of zoom and galaxy light", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(route);
  const canvas = page.locator("canvas");
  await expect(canvas).toHaveAttribute("data-web", "c");
  await page.getByRole("link", { name: /Groupement d’amas : Économie circulaire/ }).click();
  await expect(canvas).toHaveAttribute("data-zoom", "2");
  await page.getByRole("button", { name: "Relief 3D" }).click();
  const camera = await canvas.getAttribute("data-camera");
  expect(camera).toBe("[-0.43,0.45,3.2]");
  await page.getByRole("button", { name: "Tourner la carte à gauche" }).click();
  await expect(canvas).toHaveAttribute("data-camera", "[-0.13,0.45,3.2]");
  const centre = cameraTarget(await canvas.getAttribute("data-target"));
  await page.getByRole("combobox", { name: "Profondeur", exact: true }).selectOption("participants");
  await expect(canvas).toHaveAttribute("data-depth", "participants");
  await expect(canvas).toHaveAttribute("data-camera", "[-0.13,0.45,3.2]");
  await expect(canvas).toHaveAttribute("data-zoom", "2");
  const shifted = cameraTarget(await canvas.getAttribute("data-target"));
  expect(shifted.slice(0, 2)).toEqual(centre.slice(0, 2));
  expect(shifted[2]).not.toBe(centre[2]);
  await page.getByRole("combobox", { name: "Éclat des galaxies" }).selectOption("etoiles");
  await expect(canvas).toHaveAttribute("data-galaxy-light", "etoiles");
  await expect(canvas).toHaveAttribute("data-target", JSON.stringify(shifted));
  await page.getByRole("button", { name: "De face : sujets" }).click();
  await expect(canvas).toHaveAttribute("data-camera", "[0,0,0]");
});

test("observatory: compare both cloud renderers and catalogue sizes with the same camera", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", message => { if (message.type() === "error") errors.push(message.text()); });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?continu&fonds=graphe&essai=observatoire&navigation=combinee&profondeur=participants#sillage");
  const canvas = page.locator("canvas");
  const clouds = page.getByRole("combobox", { name: "Nuages" });
  await expect(canvas).toHaveAttribute("data-clouds", "noyaux");
  const camera = await canvas.getAttribute("data-camera");
  await clouds.selectOption("continus");
  await expect(canvas).toHaveAttribute("data-clouds", "continus");
  await expect(canvas).toHaveAttribute("data-camera", camera ?? "");
  await page.screenshot({ path: "dist/nuages-500.jpg", type: "jpeg", quality: 90 });
  await page.getByRole("link", { name: "2 000 projets simulés" }).click();
  await expect(page.getByText("2 000 projets · Simulation", { exact: true })).toBeVisible();
  await expect(canvas).toHaveAttribute("data-camera", camera ?? "");
  await expect(canvas).toHaveAttribute("data-clouds", "continus");
  await expect(page.getByRole("button", { name: "Passages 3" })).toBeVisible();
  await page.screenshot({ path: "dist/nuages-2000.jpg", type: "jpeg", quality: 90 });
  await page.goto(route.replace("#", "&charge=2000&nuages=continus#"));
  await expect(page.getByRole("heading", { name: region })).toBeVisible();
  await expect(page.getByText("160 projets", { exact: true })).toBeVisible();
  await expect(canvas).toHaveAttribute("data-clouds", "continus");
  expect(errors).toEqual([]);
});

test("observatory: the finer mesh has six groups and eighteen categories for the same projects", async ({ page }) => {
  const root = "/?continu&fonds=graphe&essai=observatoire&charge=2000&nuages=continus&profondeur=participants";
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(root + "#sillage");
  const destinations = page.getByRole("region", { name: "Régions à explorer" }).getByRole("button");
  await expect(destinations).toHaveCount(3);
  await page.getByRole("link", { name: "6 groupements", exact: true }).click();
  await expect(destinations).toHaveCount(6);
  await expect(page.getByText("2 000 projets · Simulation · 6 groupements · 18 catégories")).toBeVisible();
  await expect(page.locator("canvas")).toHaveAttribute("data-clouds", "continus");
  await page.screenshot({ path: "dist/maillage-fin.jpg", type: "jpeg", quality: 90 });
  await page.getByText("Options de la carte", { exact: true }).click();
  await page.getByRole("combobox", { name: "Lecture de l’Index" }).selectOption("categories");
  const categories = page.getByRole("region", { name: "Explorer par catégories" });
  await expect(categories.getByRole("button")).toHaveCount(18);
  await categories.getByRole("button", { name: /Mobilités actives/ }).click();
  await expect(categories.getByRole("button", { name: /Cyclables du quotidien/ })).toBeVisible();

  await page.goto(root + "#sillage/amas-oh-contenants-etude-03");
  const canvas = page.locator("canvas");
  await expect(canvas).toHaveAttribute("data-clouds", "continus");
  const before = cameraTarget(await canvas.getAttribute("data-target"));
  await expect(page.getByText("160 projets", { exact: true })).toBeVisible();
  await page.getByRole("link", { name: "6 groupements", exact: true }).click();
  await expect(page.getByRole("heading", { name: region })).toBeVisible();
  await expect(page.getByText("160 projets", { exact: true })).toBeVisible();
  await expect(canvas).toHaveAttribute("data-clouds", "continus");
  const after = cameraTarget(await canvas.getAttribute("data-target"));
  expect(after.slice(0, 2)).toEqual(before.slice(0, 2));
});

test("observatory: the open atlas fills the viewport and keeps navigation on demand", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", message => { if (message.type() === "error") errors.push(message.text()); });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?continu&fonds=graphe&essai=observatoire&interface=ouverte&charge=2000&maillage=fin&profondeur=participants#sillage");
  const canvas = page.locator("canvas");
  const explore = page.getByRole("button", { name: "Explorer", exact: true });
  const search = page.getByRole("button", { name: "Rechercher", exact: true });
  await expect(canvas).toHaveAttribute("data-detail", "fin");
  expect(await canvas.boundingBox()).toEqual({ x: 0, y: 0, width: 1280, height: 800 });
  await expect(page.getByRole("region", { name: "Régions à explorer" })).toHaveCount(0);
  await page.screenshot({ path: "dist/atlas-ouvert.jpg", type: "jpeg", quality: 92 });
  await explore.click();
  await expect(page.getByRole("region", { name: "Régions à explorer" }).getByRole("button")).toHaveCount(6);
  await page.keyboard.press("Escape");
  await expect(explore).toBeFocused();
  await search.click();
  const query = page.getByRole("searchbox", { name: "Rechercher un projet" });
  await expect(query).toBeFocused();
  await query.fill("Cyclables du quotidien Bordeaux");
  await expect(page.getByRole("button", { name: /Bordeaux — Outil Mobilités actives/ })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(search).toBeFocused();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: "Réglages de la carte" }).click();
  const settings = page.getByRole("region", { name: "Réglages", exact: true });
  await expect(settings.getByRole("combobox", { name: "Nuages" })).toHaveValue("continus");
  const rect = await settings.boundingBox();
  expect(rect && rect.x + rect.width).toBeLessThanOrEqual(390);
  await page.getByRole("button", { name: "Fermer le panneau" }).click();
  await expect(settings).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("observatory without WebGL: destinations remain in the Index and passages remain readable", async ({ page }) => {
  await page.goto(route);
  await expect(page.getByRole("searchbox", { name: "Rechercher un projet" })).toBeVisible();
  await page.getByRole("button", { name: "Passages 3" }).click();
  await page.getByRole("button", { name: /Frigos solidaires 32 rapprochements/ }).click();
  await expect(page.getByRole("heading", { name: "Projets rapprochés" })).toBeVisible();
});
